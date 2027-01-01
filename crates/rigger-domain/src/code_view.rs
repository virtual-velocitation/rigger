//! The code-side interfaces: a stamped view of the tree's facts ([`CodeView`]), the source the
//! tree is read from ([`TreeSource`]), the extraction and grouping passes a store is given
//! ([`Extract`], [`Group`]), the lines a reader reads a doc span from ([`SourceLines`]), the
//! filter a reader applies ([`ViewFilter`]) and the in-memory view ([`FactsView`]). A store holds
//! no language knowledge: extraction and grouping are passed in.

use crate::code_facts::{FileFacts, Half, MentionKind, ModuleDecl, Scope, Stamp, Tip};
use crate::contextgraph::{Edge, Node};
use crate::resolve::ProofCall;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::ops::{Bound, Range};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A file in a view, without its facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileRef<'a> {
    pub path: &'a str,
    pub lang: &'a str,
    pub half: Half,
    pub scope: Scope,
    /// Whether the file holds design or workflow facts: concepts, links, nodes or relations.
    pub intent: bool,
    /// Whether the file declares a module held in another file.
    pub modules: bool,
}

/// A definition in a view, with the file it sits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefRef<'a> {
    pub file: FileRef<'a>,
    /// The definition's index in its file's `defs`.
    pub index: u32,
    pub local: &'a str,
    pub leaf: &'a str,
    pub kind: &'a str,
    pub line: u32,
    pub end_line: u32,
    pub parent: Option<u32>,
    pub test: bool,
}

/// A name-reference in a view, with the file it sits in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionRef<'a> {
    pub file: FileRef<'a>,
    pub enclosing: Option<u32>,
    pub name: &'a str,
    pub leaf: &'a str,
    pub kind: MentionKind,
    pub line: u32,
    pub test: bool,
}

/// One computed cluster: a community of code entities, or a concept realized by documents and
/// the code they govern.
#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    /// `community/<resolution>/<n>` or `concept/<resolution>/<n>`.
    pub id: String,
    pub label: String,
    /// The grain the pass ran at.
    pub resolution: f64,
    /// The pass's content hash.
    pub hash: String,
    /// The member node ids.
    pub members: Vec<String>,
}

/// The groupings of a view, computed over the production view at the default grain.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Groupings {
    pub communities: Vec<Cluster>,
    pub concepts: Vec<Cluster>,
}

/// The hidden paths a tree's facts still cover: the workflow definition rigger reads.
pub const ALWAYS_IN_SCOPE: &[&str] = &[".rigger/workflow.yml"];

/// Whether the file at `path` (relative to the tree root, `/`-separated) is one a tree's facts
/// cover: no component of it is hidden (a dot-name), or it is one of [`ALWAYS_IN_SCOPE`]. Every
/// tree source's [`TreeSource::list`] is read through this, so a repository and a plain directory
/// holding the same tree yield the same files. A directory's [`TreeSource::text_files`] reads
/// through it, and a checkout's only the paths its index does not hold.
pub fn in_scope(path: &str) -> bool {
    !path.split('/').any(|part| part.starts_with('.')) || ALWAYS_IN_SCOPE.contains(&path)
}

/// One tree entry: a file and its content id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub blob: String,
}

/// How a worktree differs from a tree, path by path as git's status names each.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeDiff {
    /// Paths the tree holds whose content the worktree changed.
    pub modified: Vec<String>,
    /// Paths the tree holds that the worktree deleted.
    pub deleted: Vec<String>,
    /// Paths the worktree holds that the tree does not.
    pub untracked: Vec<String>,
}

impl WorktreeDiff {
    /// The files that differ, less those outside the tree's scope ([`in_scope`]): rigger's own
    /// state holds no fact, so it never counts as a difference.
    pub fn files_in_scope(&self) -> BTreeSet<&str> {
        (self.masked()).chain(self.read_from_worktree()).collect()
    }

    /// The tree's files in scope whose facts no longer describe the worktree: the modified and
    /// the deleted.
    pub fn masked(&self) -> impl Iterator<Item = &str> {
        Self::scoped(self.modified.iter().chain(&self.deleted))
    }

    /// The files in scope whose facts are read from the worktree's bytes: the modified and the
    /// untracked.
    pub fn read_from_worktree(&self) -> impl Iterator<Item = &str> {
        Self::scoped(self.modified.iter().chain(&self.untracked))
    }

    fn scoped<'d>(paths: impl Iterator<Item = &'d String>) -> impl Iterator<Item = &'d str> {
        paths.map(String::as_str).filter(|f| in_scope(f))
    }
}

/// What the view a head serves describes of the reader's worktree (6.1, 13): the ONE withholding
/// rule every reader of a view applies (invariant 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compared {
    /// The view describes the worktree: the tree's facts with this many of the worktree's
    /// differing files ([`WorktreeDiff::files_in_scope`]) taken over them; none when the worktree
    /// matches the tree.
    Overlaid(usize),
    /// The worktree cannot be compared with the tree (its stamp commit is not in the worktree's
    /// object store, or its index or a differing file cannot be read), or no view was read: the
    /// answers describe the tree alone, so every code fact is withheld.
    Uncomparable,
}

impl Compared {
    /// What the view of a tree overlaid with a worktree's differing files describes, given how
    /// the worktree differs from the tree (`diff`), or why it cannot be compared.
    pub fn of(diff: Result<&WorktreeDiff, &str>) -> Compared {
        match diff {
            Ok(diff) => Compared::Overlaid(diff.files_in_scope().len()),
            Err(_) => Compared::Uncomparable,
        }
    }

    /// Whether a reader withholds every code fact of the view.
    pub fn withholds_code(self) -> bool {
        self == Compared::Uncomparable
    }
}

/// The code view of the head a reader in a worktree reads, and what it describes of that
/// worktree.
pub struct Head {
    /// The head's facts with the worktree's differing files overlaid ([`Compared::Overlaid`]),
    /// or the head's alone when the worktree cannot be compared.
    pub view: Box<dyn CodeView>,
    /// What the view describes of the worktree.
    pub compared: Compared,
    /// Why the view is behind the tree it was opened for, when it is.
    pub behind: Option<String>,
    /// The worktree the view is compared with: the one it describes.
    pub worktree: PathBuf,
    /// The extractor the store was opened with, the one a doc read takes a span's text from
    /// ([`Extract::doc_text`]); none for a head no extractor read.
    pub extract: Option<Arc<dyn Extract>>,
}

/// Opens the code view of the head for a reader (7.3). The composition root implements it. A
/// reader that lives across merges opens once per read, so each answer describes the store as it
/// stands then.
pub trait OpenCodeView: Send + Sync {
    /// The view of the head as it stands now, compared with `worktree`, or why it cannot be read.
    fn head(&self, worktree: &Path) -> Result<Head, String>;
}

/// One tree's facts, stamped with the tree they describe.
pub trait CodeView: Send + Sync {
    fn stamp(&self) -> &Stamp;
    /// Every file, in path order.
    fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_>;
    /// The facts of the file at `path`; borrowed when the view holds them in memory, built when
    /// it reads them from bytes.
    fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>>;
    /// The facts of the file at `path` as far as a read of its design and workflow facts needs:
    /// its path, half, scope, concepts, links, nodes and relations are the file's, and its
    /// definitions, mentions and modules may be left out. By default the whole facts; a view that
    /// reads facts from bytes decodes these alone.
    fn intent_facts(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
        self.file(path)
    }
    /// The modules the file at `path` declares. By default read off the file's whole facts; a
    /// view that reads facts from bytes decodes these alone.
    fn modules(&self, path: &str) -> Option<Cow<'_, [ModuleDecl]>> {
        Some(match self.file(path)? {
            Cow::Borrowed(facts) => Cow::Borrowed(&facts.modules[..]),
            Cow::Owned(facts) => Cow::Owned(facts.modules),
        })
    }
    /// Every definition whose leaf is `leaf`, in path then source order.
    fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_>;
    /// Every mention whose leaf is `leaf`, in path then source order.
    fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_>;
    fn groupings(&self) -> &Groupings;
    /// Every distinct leaf a definition carries, in order: the names a reader resolves a term
    /// against before it reads the definitions of each through [`Self::defs_named`]. By default
    /// read off every file's facts; a view that indexes its definitions by leaf lists its index.
    fn def_leaves(&self) -> Vec<String> {
        let mut leaves = std::collections::BTreeSet::new();
        for f in self.files() {
            if let Some(facts) = self.file(f.path) {
                leaves.extend(facts.defs.iter().map(|d| d.leaf.clone()));
            }
        }
        leaves.into_iter().collect()
    }

    /// What the store settled for this view at advance, when the view holds it: a reader then
    /// reads its rows instead of computing them ([`crate::resolve::Resolver`] computes them for a
    /// view that does not).
    fn settled(&self) -> Option<&dyn Settled> {
        None
    }
    /// The files the view takes from a worktree over the tree its stamp names, in path order,
    /// each with the content id of the bytes it read there, or none for a file the worktree
    /// deleted: with the stamp, what names the facts the view answers. None by default, for a
    /// view of the stamped tree alone.
    fn overlaid(&self) -> Vec<(String, Option<String>)> {
        Vec::new()
    }
    /// The view of the stamped tree alone, which [`Self::groupings`] are of, where this one takes files
    /// from a worktree over it. None by default, for a view that is that one.
    fn stamped(&self) -> Option<&dyn CodeView> {
        None
    }
}

/// The proof calls a [`Settled`] read selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proofs<'a> {
    /// Every proof call.
    All,
    /// The calls proving the definition with this id.
    Of(&'a str),
    /// The calls in the file at this path.
    In(&'a str),
}

/// What a store computes from the tree alone when it advances, so a read takes rows rather than
/// computing them: each one is what [`crate::resolve::Resolver`] computes over the same view.
pub trait Settled: Sync {
    /// Every test file, by its Test scope or the test-module closure, in path order.
    fn test_files(&self) -> Vec<&str>;
    /// The proof calls `of` selects, in proof order ([`crate::resolve::Resolver::proof_calls`]).
    fn proofs(&self, of: Proofs<'_>) -> Vec<ProofCall>;
    /// The code half settled whole, when the store settled it: what
    /// [`crate::composed::Indexed::resolved`] reads under [`SETTLED_FILTER`], the view's groupings
    /// joined on. None by default, so a reader resolves the half from the facts; a view answering
    /// other facts or other groupings than the store settled offers none.
    fn half(&self) -> Option<&dyn SettledHalf> {
        None
    }
}

/// The filter a store settles the code half under ([`SettledHalf`]) and the one alone a read
/// takes the settled half under: the default, test code hidden.
pub const SETTLED_FILTER: ViewFilter = ViewFilter {
    tests: Tests::Exclude,
};

/// The code half a store settles whole, under [`SETTLED_FILTER`] with the view's groupings
/// joined on: each read is what [`crate::composed::Indexed::resolved`] answers through
/// [`crate::contextgraph::Neighbors`].
pub trait SettledHalf: Sync {
    /// The node `id`.
    fn node(&self, id: &str) -> Option<Node>;
    /// The edges from `id`, in edge order.
    fn out(&self, id: &str) -> Vec<Edge>;
    /// The edges from `id` to an id of `within`, in edge order: read at those ends
    /// ([`places_to`]), so the rest of `id`'s edges are never handed out.
    fn out_within(&self, id: &str, within: &BTreeSet<String>) -> Vec<Edge>;
    /// The edges into `id`, in edge order.
    fn incoming(&self, id: &str) -> Vec<Edge>;
    /// The named code entities of the file `file`.
    fn members(&self, file: &str) -> Vec<Node>;
    /// The nodes `leaf` binds.
    fn leaf_nodes(&self, leaf: &str) -> Vec<Node>;
}

/// The first place of `rows` whose `key` is not less than `want`, the keys ascending; the end of
/// `rows` when every key is less.
pub fn lower_bound<'s>(rows: Range<usize>, want: &str, key: impl Fn(usize) -> &'s str) -> usize {
    let (mut lo, mut hi) = (rows.start, rows.end);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if key(mid) < want {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The places of `run`, one id's edges ordered by the end `to` gives, that lead to an id of
/// `within`, in order. The run and the ids are stepped through together, each skipping to the
/// other's next, so a long run asked for few ids, or a short one for many, reads few ends.
pub fn places_to<'s>(
    run: Range<usize>,
    within: &BTreeSet<String>,
    to: impl Fn(usize) -> &'s str,
) -> Vec<usize> {
    let (mut at, mut found) = (run.start, Vec::new());
    while at < run.end {
        let end = to(at);
        match (within.range::<str, _>((Bound::Included(end), Bound::Unbounded))).next() {
            None => break,
            Some(id) if id == end => {
                found.push(at);
                at += 1;
            }
            Some(id) => at = lower_bound(at..run.end, id, &to),
        }
    }
    found
}

/// Where a tree is read from: a git repository, or a directory with no git.
pub trait TreeSource {
    /// The checked-out commit and its tree.
    fn head(&self) -> Result<Tip, String>;
    /// Whether the checkout is still at `tip`'s branch and commit, when the source can tell
    /// without the work [`Self::head`] does; false when it cannot tell, which sends the caller to
    /// [`Self::head`].
    fn still_at(&self, _tip: &Tip) -> bool {
        false
    }
    /// Every file of `tree`.
    fn list(&self, tree: &str) -> Result<Vec<Entry>, String>;
    /// How `worktree` differs from `tree`.
    fn changed_against_worktree(&self, tree: &str, worktree: &Path)
        -> Result<WorktreeDiff, String>;
    /// Hands each of `paths` (as [`Self::changed_against_worktree`] names them) to `sink` as
    /// (path, bytes), read from `worktree` as this source reads a file into a tree: the bytes a
    /// commit of the worktree's content would hold there. A path it cannot read is an error.
    fn read_worktree(
        &self,
        worktree: &Path,
        paths: &[&str],
        sink: &mut dyn FnMut(&str, &[u8]),
    ) -> Result<(), String>;
    /// Hands each of `blobs` to `sink` as (blob id, bytes).
    fn read_blobs(&self, blobs: &[String], sink: &mut dyn FnMut(&str, &[u8]))
        -> Result<(), String>;
    /// The files of `worktree` a text scan reads, `/`-separated, named from the top of
    /// `worktree`'s checkout (its git top level, else the directory itself), byte-wise
    /// path-sorted, each once.
    fn text_files(&self, worktree: &Path) -> Result<Vec<String>, String>;
}

/// Reads one file's facts from its path and bytes, and the text of a doc span those facts hold.
pub trait Extract: Send + Sync {
    /// Changes whenever any extraction output can change; a snapshot of another fingerprint is
    /// not trusted.
    fn fingerprint(&self) -> u64;
    /// The facts of the file `entry` names, read from `bytes`; `path` and `blob` come from `entry`.
    fn extract(&self, entry: &Entry, bytes: &[u8]) -> FileFacts;
    /// The text of a doc span's `raw` lines in a file read as `lang`, which the facts never
    /// store: by default the lines trimmed ([`trimmed_lines`]); an extractor that knows a
    /// language's doc comments gives their text alone.
    fn doc_text(&self, _lang: &str, raw: &str) -> String {
        trimmed_lines(raw)
    }
}

/// The lines of the files a reader's worktree holds, which a doc span is read from: the facts keep
/// a doc comment's span and never its text.
pub trait SourceLines: Send + Sync {
    /// The 1-based, inclusive lines `span` names of the file at `path`, as [`str::lines`] splits
    /// them, joined by `\n`; none when the file cannot be opened, or the span starts at line 0,
    /// ends before it starts or reaches past the file's last line.
    fn lines(&self, path: &str, span: (u32, u32)) -> Option<String>;
}

/// `raw` split into lines as [`str::lines`] splits it, on `\n` with a trailing `\r` dropped and a
/// final line ending adding no line, each line trimmed and joined by `\n`: the doc text of a
/// language with no doc rule ([`Extract::doc_text`]).
pub fn trimmed_lines(raw: &str) -> String {
    raw.lines().map(str::trim).collect::<Vec<_>>().join("\n")
}

/// Computes a view's groupings.
pub trait Group {
    /// Changes whenever the groupings computed for a view can change; a snapshot grouped under
    /// another generation is not trusted.
    fn generation(&self) -> u64;
    fn group(&self, view: &dyn CodeView) -> Groupings;
}

/// Advances one project's code store to the head its operator checkout has checked out. The
/// conductor calls it right after it lands a merge, so the cost of describing the new tip falls on
/// the merge rather than on the next reader. The project is bound where the interface is built.
pub trait AdvanceCodeStore: Send + Sync {
    /// Advances the store to the head, waiting for a writer in flight; an error says why the
    /// store still describes an older tip.
    fn advance_to_head(&self) -> Result<(), String>;
}

/// Whether test code is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tests {
    #[default]
    Exclude,
    Include,
    Only,
}

impl Tests {
    /// Whether code that is test code (`test`) or product code is shown under this setting.
    pub fn admits(self, test: bool) -> bool {
        match self {
            Tests::Exclude => !test,
            Tests::Include => true,
            Tests::Only => test,
        }
    }
}

/// The one parser of the `tests` setting every reader takes (the dash's `tests=`, the MCP tools'
/// `tests`, the CLI's `--tests`): `exclude`, `include` or `only`.
impl std::str::FromStr for Tests {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "exclude" => Ok(Tests::Exclude),
            "include" => Ok(Tests::Include),
            "only" => Ok(Tests::Only),
            other => Err(format!(
                "`tests` is one of exclude, include or only, not {other:?}"
            )),
        }
    }
}

/// The one line every reader prints when the tests filter hid `n` test hits from its answer, or
/// none when it hid nothing.
pub fn tests_hidden_line(n: usize) -> Option<String> {
    let noun = match n {
        0 => return None,
        1 => "hit",
        _ => "hits",
    };
    Some(format!(
        "{n} test {noun} not shown; the tests filter (include or only) shows them"
    ))
}

/// What a reader asks of a view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewFilter {
    pub tests: Tests,
}

/// A [`CodeView`] over facts held in memory.
pub struct FactsView {
    stamp: Stamp,
    files: Vec<FileFacts>,
    /// Leaf to (file index, def index), in path then source order.
    defs: HashMap<String, Vec<(u32, u32)>>,
    /// Leaf to (file index, mention index), in path then source order.
    mentions: HashMap<String, Vec<(u32, u32)>>,
    groupings: Groupings,
}

impl FactsView {
    /// A view of `files` (paths unique), with no groupings.
    pub fn new(stamp: Stamp, mut files: Vec<FileFacts>) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut defs: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
        let mut mentions: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
        for (f, file) in files.iter().enumerate() {
            for (d, def) in file.defs.iter().enumerate() {
                defs.entry(def.leaf.clone())
                    .or_default()
                    .push((f as u32, d as u32));
            }
            for (m, mention) in file.mentions.iter().enumerate() {
                mentions
                    .entry(mention.leaf.clone())
                    .or_default()
                    .push((f as u32, m as u32));
            }
        }
        Self {
            stamp,
            files,
            defs,
            mentions,
            groupings: Groupings::default(),
        }
    }

    /// This view with `groupings` as the groupings it holds.
    pub fn with_groupings(mut self, groupings: Groupings) -> Self {
        self.groupings = groupings;
        self
    }

    fn file_ref(file: &FileFacts) -> FileRef<'_> {
        FileRef {
            path: &file.path,
            lang: &file.lang,
            half: file.half,
            scope: file.scope,
            intent: file.holds_intent(),
            modules: !file.modules.is_empty(),
        }
    }
}

impl CodeView for FactsView {
    fn stamp(&self) -> &Stamp {
        &self.stamp
    }

    fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_> {
        Box::new(self.files.iter().map(Self::file_ref))
    }

    fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
        let at = self
            .files
            .binary_search_by(|f| f.path.as_str().cmp(path))
            .ok()?;
        Some(Cow::Borrowed(&self.files[at]))
    }

    fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_> {
        let rows = self.defs.get(leaf).map_or(&[][..], Vec::as_slice);
        Box::new(rows.iter().map(|&(f, d)| {
            let file = &self.files[f as usize];
            let def = &file.defs[d as usize];
            DefRef {
                file: Self::file_ref(file),
                index: d,
                local: &def.local,
                leaf: &def.leaf,
                kind: &def.kind,
                line: def.line,
                end_line: def.end_line,
                parent: def.parent,
                test: def.test,
            }
        }))
    }

    fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_> {
        let rows = self.mentions.get(leaf).map_or(&[][..], Vec::as_slice);
        Box::new(rows.iter().map(|&(f, m)| {
            let file = &self.files[f as usize];
            let mention = &file.mentions[m as usize];
            MentionRef {
                file: Self::file_ref(file),
                enclosing: mention.enclosing,
                name: &mention.name,
                leaf: &mention.leaf,
                kind: mention.kind.clone(),
                line: mention.line,
                test: mention.test,
            }
        }))
    }

    fn groupings(&self) -> &Groupings {
        &self.groupings
    }

    fn def_leaves(&self) -> Vec<String> {
        let mut leaves: Vec<String> = self.defs.keys().cloned().collect();
        leaves.sort_unstable();
        leaves
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_facts::{Def, Mention};

    #[test]
    fn tests_hidden_line_counts_the_hidden_hits_and_names_the_filter_that_shows_them() {
        for (n, line) in [
            (0, None),
            (
                1,
                Some("1 test hit not shown; the tests filter (include or only) shows them"),
            ),
            (
                2,
                Some("2 test hits not shown; the tests filter (include or only) shows them"),
            ),
        ] {
            assert_eq!(tests_hidden_line(n).as_deref(), line, "{n} hidden");
        }
    }

    /// The first key not less than the one asked for, from inside the rows given: before the
    /// first, on one, between two, on the first of equal ones and past the last.
    #[test]
    fn lower_bound_is_the_first_place_not_less() {
        let keys = ["a", "c", "c", "e", "g"];
        // (the rows, the key asked for, the place)
        for (rows, want, at) in [
            (0..5, "", 0),
            (0..5, "a", 0),
            (0..5, "b", 1),
            (0..5, "c", 1),
            (0..5, "d", 3),
            (0..5, "g", 4),
            (0..5, "h", 5),
            (2..4, "a", 2),
            (2..4, "g", 4),
            (3..3, "a", 3),
        ] {
            assert_eq!(
                lower_bound(rows.clone(), want, |i| keys[i]),
                at,
                "{want:?} in {rows:?}"
            );
        }
    }

    /// The edges to the ids asked for, every one of several to one id, inside the run alone; and
    /// one id asked of a run of 1024 reads a search's worth of its ends, as does a run of one
    /// asked for 1024 ids.
    #[test]
    fn places_to_reads_the_run_at_the_ids_asked_for() {
        let ends = ["a", "b", "b", "d", "f", "f"];
        // (the run, the ids asked for, the places)
        let cases: [(Range<usize>, &[&str], &[usize]); 9] = [
            (0..6, &[], &[]),
            (0..6, &["a"], &[0]),
            (0..6, &["b"], &[1, 2]),
            (0..6, &["f"], &[4, 5]),
            (0..6, &["0", "c", "g"], &[]),
            (0..6, &["a", "b", "c", "f"], &[0, 1, 2, 4, 5]),
            (
                0..6,
                &["a", "b", "c", "d", "e", "f", "g"],
                &[0, 1, 2, 3, 4, 5],
            ),
            (2..5, &["a", "b", "f"], &[2, 4]),
            (3..3, &["d"], &[]),
        ];
        let set = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>();
        for (run, within, want) in cases {
            let got = places_to(run.clone(), &set(within), |i| ends[i]);
            assert_eq!(got, want, "{within:?} in {run:?}");
        }
        let ids: Vec<String> = (0..1024).map(|n| format!("{n:04}")).collect();
        // (the run, the ids asked for, the places, the ends read)
        let one = BTreeSet::from(["0700".to_string()]);
        let every: BTreeSet<String> = ids.iter().cloned().collect();
        for (run, within, want, most) in [(0..1024, &one, 700, 16), (700..701, &every, 700, 1)] {
            let read = std::cell::Cell::new(0);
            let got = places_to(run.clone(), within, |i| {
                read.set(read.get() + 1);
                &ids[i]
            });
            assert_eq!(got, [want], "{run:?}");
            assert!(read.get() <= most, "{run:?} read {} ends", read.get());
        }
    }

    #[test]
    fn in_scope_skips_hidden_paths_but_the_workflow_definition() {
        let workflow = format!(
            "{}/{}",
            crate::config::RIGGER_DIR,
            crate::config::WORKFLOW_FILE
        );
        assert_eq!(ALWAYS_IN_SCOPE, [workflow.as_str()]);
        for (path, scoped) in [
            ("src/a.rs", true),
            ("README.md", true),
            (".gitignore", false),
            (".github/workflows/ci.yml", false),
            ("src/.cache/x.rs", false),
            (".rigger/workflow.yml", true),
            (".rigger/store/CURRENT", false),
            ("docs/.rigger/workflow.yml", false),
            ("a.b/c.rs", true),
        ] {
            assert_eq!(in_scope(path), scoped, "{path}");
        }
    }

    /// An extractor with no doc rule gives a span's raw lines trimmed, whatever the language: split
    /// on `\n` with a trailing `\r` dropped, a final line ending adding no line, a blank line kept
    /// and every marker kept.
    #[test]
    fn an_extractor_with_no_doc_rule_gives_the_lines_trimmed() {
        use crate::test_support::NoDocRule;
        // (the language, the span's raw lines, the doc text)
        for (lang, raw, text) in [
            (
                "rust",
                "  /// a\r\n\t#[doc(hidden)]  \r\n\r\n/// b\r",
                "/// a\n#[doc(hidden)]\n\n/// b",
            ),
            ("zig", "one\n", "one"),
            ("", "", ""),
        ] {
            assert_eq!(NoDocRule.doc_text(lang, raw), text, "{lang}: {raw:?}");
        }
    }

    fn def(local: &str, leaf: &str, test: bool) -> Def {
        Def {
            local: local.into(),
            leaf: leaf.into(),
            kind: "fn".into(),
            line: 1,
            end_line: 2,
            parent: None,
            test,
            doc: None,
        }
    }

    fn mention(name: &str, leaf: &str, line: u32, test: bool) -> Mention {
        Mention {
            enclosing: None,
            name: name.into(),
            leaf: leaf.into(),
            kind: MentionKind::Call,
            line,
            test,
        }
    }

    fn file(path: &str, scope: Scope, defs: Vec<Def>, mentions: Vec<Mention>) -> FileFacts {
        FileFacts {
            path: path.into(),
            lang: "rust".into(),
            scope,
            defs,
            mentions,
            ..Default::default()
        }
    }

    /// Each row: the leaf asked for, the definitions it finds as `path::local`, and the mentions
    /// it finds as `path:line:name`, both in path then source order.
    #[test]
    fn facts_view_finds_defs_and_mentions_by_leaf() {
        // Fed out of path order, so the view's own ordering is under test.
        let stamp = Stamp {
            tip: Tip {
                head: "main".into(),
                commit: None,
                tree: "t".into(),
            },
            fingerprint: 0,
            seq: 1,
        };
        let view = FactsView::new(
            stamp,
            vec![
                file(
                    "tests/t.rs",
                    Scope::Test,
                    vec![def("check", "check", true)],
                    vec![mention("bar", "bar", 5, true)],
                ),
                file(
                    "src/b.rs",
                    Scope::Product,
                    vec![def("bar", "bar", false), def("Foo::bar", "bar", false)],
                    vec![mention("Foo::bar", "bar", 9, false)],
                ),
                file(
                    "src/a.rs",
                    Scope::Product,
                    vec![def("inner", "inner", false)],
                    vec![
                        mention("bar", "bar", 3, false),
                        mention("inner", "inner", 4, false),
                    ],
                ),
            ],
        );
        let cases: &[(&str, &[&str], &[&str])] = &[
            (
                "bar",
                &["src/b.rs::bar", "src/b.rs::Foo::bar"],
                &["src/a.rs:3:bar", "src/b.rs:9:Foo::bar", "tests/t.rs:5:bar"],
            ),
            ("inner", &["src/a.rs::inner"], &["src/a.rs:4:inner"]),
            ("check", &["tests/t.rs::check"], &[]),
            ("absent", &[], &[]),
        ];
        for (leaf, defs, mentions) in cases {
            let found_defs: Vec<String> = view
                .defs_named(leaf)
                .map(|d| format!("{}::{}", d.file.path, d.local))
                .collect();
            let found_mentions: Vec<String> = view
                .mentions_named(leaf)
                .map(|m| format!("{}:{}:{}", m.file.path, m.line, m.name))
                .collect();
            assert_eq!(&found_defs, defs, "defs named {leaf}");
            assert_eq!(&found_mentions, mentions, "mentions named {leaf}");
        }
    }

    fn diff(modified: &[&str], deleted: &[&str], untracked: &[&str]) -> WorktreeDiff {
        let owned = |paths: &[&str]| paths.iter().map(|f| f.to_string()).collect();
        WorktreeDiff {
            modified: owned(modified),
            deleted: owned(deleted),
            untracked: owned(untracked),
        }
    }

    /// Each row: how a worktree differs, the files whose tree facts it masks and the files whose
    /// facts are read from the worktree.
    #[test]
    fn a_diff_masks_the_modified_and_deleted_and_reads_the_modified_and_untracked() {
        let cases = [
            ("agreeing", diff(&[], &[], &[]), vec![], vec![]),
            (
                "one of each",
                diff(&["src/m.rs"], &["src/d.rs"], &["src/u.rs"]),
                vec!["src/m.rs", "src/d.rs"],
                vec!["src/m.rs", "src/u.rs"],
            ),
            (
                "rigger's own state is out of scope",
                diff(&[".rigger/events.db"], &[".gitignore"], &[".rigger/x"]),
                vec![],
                vec![],
            ),
        ];
        for (name, diff, masked, read) in cases {
            assert_eq!(diff.masked().collect::<Vec<_>>(), masked, "{name}");
            assert_eq!(
                diff.read_from_worktree().collect::<Vec<_>>(),
                read,
                "{name}"
            );
        }
    }

    /// Each row: what a view describes of a worktree and whether a reader withholds its code.
    #[test]
    fn only_an_uncomparable_worktree_withholds_code() {
        for (compared, withholds) in [
            (Compared::Overlaid(0), false),
            (Compared::Overlaid(3), false),
            (Compared::Uncomparable, true),
        ] {
            assert_eq!(compared.withholds_code(), withholds, "{compared:?}");
        }
    }

    /// Each row: how a worktree differs and the files that count as differing.
    #[test]
    fn a_diff_counts_only_the_files_the_tree_covers() {
        let cases = [
            ("no difference", diff(&[], &[], &[]), vec![]),
            (
                "modified, deleted and untracked together",
                diff(&["src/b.rs"], &["src/c.rs"], &["src/a.rs"]),
                vec!["src/a.rs", "src/b.rs", "src/c.rs"],
            ),
            (
                "a file in two lists counts once",
                diff(&["src/a.rs"], &[], &["src/a.rs"]),
                vec!["src/a.rs"],
            ),
            (
                "rigger's own state is out of scope",
                diff(
                    &[".rigger/events.db"],
                    &[],
                    &[".rigger/store/code/CURRENT", "README.md"],
                ),
                vec!["README.md"],
            ),
            (
                "the workflow definition is in scope",
                diff(&[".rigger/workflow.yml"], &[], &[]),
                vec![".rigger/workflow.yml"],
            ),
        ];
        for (name, diff, expected) in cases {
            let files: Vec<&str> = diff.files_in_scope().into_iter().collect();
            assert_eq!(files, expected, "{name}");
        }
    }

    /// Each row: a filter and the test setting it must carry.
    #[test]
    fn view_filter_defaults_to_excluding_tests() {
        let cases = [
            (
                "the filter the half settles under",
                SETTLED_FILTER,
                Tests::Exclude,
            ),
            (
                "the filter's default",
                ViewFilter::default(),
                Tests::Exclude,
            ),
            (
                "the default test setting",
                ViewFilter {
                    tests: Tests::default(),
                },
                Tests::Exclude,
            ),
            (
                "an explicit include",
                ViewFilter {
                    tests: Tests::Include,
                },
                Tests::Include,
            ),
            (
                "an explicit only",
                ViewFilter { tests: Tests::Only },
                Tests::Only,
            ),
        ];
        for (name, filter, expected) in cases {
            assert_eq!(filter.tests, expected, "{name}");
        }
    }

    /// Each row: a `tests` setting as a reader spells it and what it parses to.
    #[test]
    fn tests_setting_parses_one_way_for_every_reader() {
        let cases = [
            ("exclude", Ok(Tests::Exclude)),
            ("include", Ok(Tests::Include)),
            ("only", Ok(Tests::Only)),
            (
                "Include",
                Err("`tests` is one of exclude, include or only, not \"Include\"".to_string()),
            ),
            (
                "",
                Err("`tests` is one of exclude, include or only, not \"\"".to_string()),
            ),
        ];
        for (spelled, expected) in cases {
            assert_eq!(spelled.parse::<Tests>(), expected, "{spelled:?}");
        }
    }
}
