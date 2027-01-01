//! The worktree overlay (addendum section 13): the store's view of the head with the facts of
//! the caller's worktree taken over the files it differs in, so an answer describes the worktree
//! the caller stands in rather than the commit the store was advanced to.
//!
//! An [`Overlay`] decorates the head's view: the head's files the worktree modified or deleted
//! are masked, and the facts extracted from the worktree's bytes of each modified and untracked
//! file in scope take their place, merged by path. What the store settled at advance (the test
//! files and the proof calls) is settled again where a differing file reaches
//! ([`resettle`]), so the resolver reads the worktree's rows. The groupings stay the head's.
//! The facts extracted from a worktree file are kept in a [`Memo`] by content for the life of
//! the process, over a facts memo on disk under the store ([`crate::code::disk_memo`]) that a
//! one-shot reader shares: the one cache between opens, which is never stale because its key is
//! the content.

use crate::code::advance::{extract_parallel, fingerprint, open_compared, Store};
use crate::code::dir_source::content_id;
use crate::code::disk_memo::{DiskMemo, MemoCap};
use rigger_domain::code_facts::{FileFacts, ModuleDecl, Stamp};
use rigger_domain::code_view::{
    CodeView, Compared, DefRef, Entry, Extract, FactsView, FileRef, Group, Groupings, Head,
    MentionRef, Proofs, Settled, TreeSource, WorktreeDiff,
};
use rigger_domain::resolve::{resettle, ProofCall};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::SystemTime;

/// The head of the code store at `root` read for a reader in `worktree`: the view of the head
/// ([`open_compared`]), overlaid with the worktree's differing files when it differs. One
/// comparison and one read of the differing files serve the whole answer. A worktree that cannot
/// be compared, or a differing file that cannot be read, leaves the head's view alone and
/// [`Compared::Uncomparable`], so every code fact is withheld (fail closed). The head keeps
/// `extract`, the extractor the store was opened with.
pub fn open_head(
    root: &Path,
    source: &(dyn TreeSource + Sync),
    extract: Arc<dyn Extract>,
    group: &dyn Group,
    worktree: &Path,
    memo: &Memo,
) -> Result<Head, String> {
    let (opened, diff) = open_compared(root, source, &*extract, group, worktree)?;
    let behind = opened.behind.as_ref().map(ToString::to_string);
    let base: Box<dyn CodeView> = Box::new(opened.view);
    let compared = Compared::of(diff.as_ref().map_err(String::as_str));
    let (view, compared) = match diff {
        Ok(diff) if diff.files_in_scope().is_empty() => (base, compared),
        Ok(diff) => match read_changed(root, source, (&*extract, group), worktree, &diff, memo) {
            Ok(changed) => {
                let overlay = Overlay::new(base, &diff, changed);
                (Box::new(overlay) as Box<dyn CodeView>, compared)
            }
            Err(_) => (base, Compared::Uncomparable),
        },
        Err(_) => (base, compared),
    };
    Ok(Head {
        view,
        compared,
        behind,
        worktree: worktree.to_path_buf(),
        extract: Some(extract),
    })
}

/// The facts of each file `diff` reads from the worktree ([`WorktreeDiff::read_from_worktree`]):
/// its bytes read once through `source`, each file's facts taken from `memo` when it holds them
/// for those bytes, then from the facts memo on disk under the store at `root` when `memo` reads
/// one, and the rest extracted in parallel ([`extract_parallel`]) and kept in both, the memo on
/// disk reaped once a file is extracted ([`Store::reap_memo`]), whether or not its entry could be
/// written, since a write that fails part way can still leave bytes behind. A file that is not
/// read is an error; a memo on disk that cannot be read or written is not, since
/// extracting answers the same.
fn read_changed(
    root: &Path,
    source: &dyn TreeSource,
    (extract, group): (&dyn Extract, &dyn Group),
    worktree: &Path,
    diff: &WorktreeDiff,
    memo: &Memo,
) -> Result<Vec<FileFacts>, String> {
    let paths: Vec<&str> = diff.read_from_worktree().collect();
    let mut bytes: HashMap<String, Vec<u8>> = HashMap::with_capacity(paths.len());
    source.read_worktree(worktree, &paths, &mut |path, read| {
        bytes.insert(path.to_owned(), read.to_vec());
    })?;
    let held_under = extract.fingerprint();
    let store = Store::new(root);
    let disk = (memo.disk).map(|cap| {
        let dir = store.memo_dir();
        (DiskMemo::new(dir, fingerprint(extract, group)), cap)
    });
    let (mut facts, mut missed) = (Vec::with_capacity(paths.len()), Vec::new());
    for path in paths {
        let read = (bytes.get(path)).ok_or_else(|| format!("{path} was not read"))?;
        let entry = Entry {
            path: path.to_owned(),
            blob: content_id(read),
        };
        let on_disk = || {
            let held = disk.as_ref()?.0.get(path, read)?;
            memo.put(held_under, held.clone());
            Some(held)
        };
        match memo.get(held_under, &entry).or_else(on_disk) {
            Some(held) => facts.push(held),
            None => missed.push(entry),
        }
    }
    let bytes_of = |path: &str| bytes.get(path).map_or(&[][..], Vec::as_slice);
    let extracted = extract_parallel(extract, &missed, &|entry| bytes_of(&entry.path))?;
    for f in &extracted {
        memo.put(held_under, f.clone());
        if let Some((disk, _)) = &disk {
            // A write that fails is a miss on the next read, which extracts again.
            let _ = disk.put(bytes_of(&f.path), f);
        }
    }
    if let Some((_, cap)) = disk.filter(|_| !extracted.is_empty()) {
        store.reap_memo(cap, SystemTime::now());
    }
    facts.extend(extracted);
    Ok(facts)
}

/// The facts extracted from worktree files, by the extractor's fingerprint, the file's path and
/// its content id, kept for the life of the process and, when it reads one, in the facts memo on
/// disk under the store: an open reads a file read before for the same bytes without extracting
/// it again. It holds at most its bound of files' facts in the process, evicting the least
/// recently read beyond that.
pub struct Memo {
    bound: usize,
    held: Mutex<Held>,
    /// The cap of the facts memo on disk this memo reads and writes under the store; none when it
    /// keeps facts in the process alone.
    disk: Option<MemoCap>,
}

/// A memo's facts, each with the tick it was last read or kept at.
#[derive(Default)]
struct Held {
    tick: u64,
    facts: HashMap<(u64, String, String), (u64, FileFacts)>,
}

impl Memo {
    /// The process memo's bound: 256 files' facts. A worktree's differing files are what a reader
    /// re-reads, and a change set of more than 256 files takes the rest from the memo on disk, or
    /// extracts them again at each open in a memo with none; at tens of kilobytes of facts a file,
    /// the process memo stays within a few megabytes.
    pub const BOUND: usize = 256;

    /// An empty memo holding at most `bound` files' facts.
    pub fn new(bound: usize) -> Self {
        Self {
            bound,
            held: Mutex::new(Held::default()),
            disk: None,
        }
    }

    /// An empty memo holding at most `bound` files' facts in the process, over the facts memo on
    /// disk under the store, kept within `cap`.
    pub fn on_disk(bound: usize, cap: MemoCap) -> Self {
        Self {
            disk: Some(cap),
            ..Self::new(bound)
        }
    }

    /// The process's memo, of [`Self::BOUND`], over the facts memo on disk within
    /// [`MemoCap::STATED`].
    pub fn process() -> &'static Memo {
        static MEMO: LazyLock<Memo> = LazyLock::new(|| Memo::on_disk(Memo::BOUND, MemoCap::STATED));
        &MEMO
    }

    fn get(&self, fingerprint: u64, entry: &Entry) -> Option<FileFacts> {
        let mut held = self.held.lock().ok()?;
        held.tick += 1;
        let tick = held.tick;
        let key = (fingerprint, entry.path.clone(), entry.blob.clone());
        let (read, facts) = held.facts.get_mut(&key)?;
        *read = tick;
        Some(facts.clone())
    }

    fn put(&self, fingerprint: u64, facts: FileFacts) {
        let Ok(mut held) = self.held.lock() else {
            return;
        };
        held.tick += 1;
        let tick = held.tick;
        let key = (fingerprint, facts.path.clone(), facts.blob.clone());
        held.facts.insert(key, (tick, facts));
        while held.facts.len() > self.bound {
            let oldest = (held.facts.iter())
                .min_by_key(|(_, (read, _))| *read)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => held.facts.remove(&key),
                None => break,
            };
        }
    }
}

/// The head's view with a worktree's differing files overlaid: it answers what a view of a
/// commit of the worktree's content answers, but for the groupings, which stay the head's. It
/// holds settled rows when the head's view does, settled again where a differing file reaches.
pub struct Overlay {
    view: Merged,
    /// The test files and the proof calls, settled again on first read.
    settled: OnceLock<Resettled>,
}

/// The test files and the proof calls settled again, with the places among the calls of each
/// definition's and each file's, in proof order: a lookup reads its hits alone, as the snapshot's
/// sorted rows serve it.
struct Resettled {
    test_files: Vec<String>,
    calls: Vec<ProofCall>,
    of: HashMap<String, Vec<usize>>,
    in_file: HashMap<String, Vec<usize>>,
}

impl Resettled {
    fn new((test_files, calls): (Vec<String>, Vec<ProofCall>)) -> Self {
        let (mut of, mut in_file) = (HashMap::new(), HashMap::new());
        for (at, c) in calls.iter().enumerate() {
            let held: &mut Vec<usize> = of.entry(c.target.clone()).or_default();
            held.push(at);
            if let Some(file) = c.file() {
                let held: &mut Vec<usize> = in_file.entry(file.to_owned()).or_default();
                held.push(at);
            }
        }
        Self {
            test_files,
            calls,
            of,
            in_file,
        }
    }
}

impl Overlay {
    /// `base` with the files `diff` names differing overlaid by `changed`, the facts read from the
    /// worktree's bytes of each file it reads from the worktree.
    pub fn new(base: Box<dyn CodeView>, diff: &WorktreeDiff, changed: Vec<FileFacts>) -> Self {
        let hidden = diff
            .files_in_scope()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let changed = FactsView::new(base.stamp().clone(), changed);
        Self {
            view: Merged {
                base,
                changed,
                hidden,
            },
            settled: OnceLock::new(),
        }
    }

    fn resettled(&self) -> &Resettled {
        self.settled.get_or_init(|| {
            let differing = self.view.hidden.iter().map(String::as_str).collect();
            Resettled::new(resettle(&*self.view.base, &self.view, &differing))
        })
    }
}

impl CodeView for Overlay {
    fn stamp(&self) -> &Stamp {
        self.view.stamp()
    }
    fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_> {
        self.view.files()
    }
    fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
        self.view.file(path)
    }
    fn intent_facts(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
        self.view.intent_facts(path)
    }
    fn modules(&self, path: &str) -> Option<Cow<'_, [ModuleDecl]>> {
        self.view.modules(path)
    }
    fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_> {
        self.view.defs_named(leaf)
    }
    fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_> {
        self.view.mentions_named(leaf)
    }
    fn groupings(&self) -> &Groupings {
        self.view.groupings()
    }
    fn def_leaves(&self) -> Vec<String> {
        self.view.def_leaves()
    }
    fn settled(&self) -> Option<&dyn Settled> {
        self.view.base.settled().map(|_| self as &dyn Settled)
    }
    /// Every differing file, each with the content id of the worktree's bytes the overlay read,
    /// or none when the worktree deleted it.
    fn overlaid(&self) -> Vec<(String, Option<String>)> {
        (self.view.hidden.iter())
            .map(|path| {
                let blob = self.view.changed.file(path).map(|f| f.blob.clone());
                (path.clone(), blob)
            })
            .collect()
    }
    fn stamped(&self) -> Option<&dyn CodeView> {
        Some(&*self.view.base)
    }
}

impl Settled for Overlay {
    fn test_files(&self) -> Vec<&str> {
        self.resettled()
            .test_files
            .iter()
            .map(String::as_str)
            .collect()
    }

    fn proofs(&self, of: Proofs<'_>) -> Vec<ProofCall> {
        let settled = self.resettled();
        let at = match of {
            Proofs::All => {
                return settled
                    .calls
                    .iter()
                    .inspect(|_| read_proof_row())
                    .cloned()
                    .collect()
            }
            Proofs::Of(id) => settled.of.get(id),
            Proofs::In(path) => settled.in_file.get(path),
        };
        let at = at.map_or(&[][..], Vec::as_slice).iter();
        at.inspect(|_| read_proof_row())
            .map(|&at| settled.calls[at].clone())
            .collect()
    }
}

/// Counts one proof row an overlay's lookup read, so a test sees how many rows a lookup reads.
fn read_proof_row() {
    #[cfg(test)]
    tests::PROOF_ROWS_READ.with(|read| read.set(read.get() + 1));
}

/// The head's view `base` with the files at `hidden` masked and `changed`'s facts merged in by
/// path: the overlay's facts, with nothing settled.
struct Merged {
    base: Box<dyn CodeView>,
    changed: FactsView,
    /// The head's files whose facts no longer describe the worktree: every differing file.
    hidden: BTreeSet<String>,
}

impl Merged {
    /// Whether the file at `path` is read from the worktree's facts rather than the head's.
    fn hides(&self, path: &str) -> bool {
        self.hidden.contains(path)
    }

    /// The view the file at `path` is read from.
    fn holder(&self, path: &str) -> &dyn CodeView {
        match self.hides(path) {
            true => &self.changed,
            false => &*self.base,
        }
    }
}

/// `base` and `changed`, two sequences each in path order with no path in both, merged in path
/// order by `path`.
fn by_path<'a, T: 'a>(
    base: impl Iterator<Item = T> + 'a,
    changed: impl Iterator<Item = T> + 'a,
    path: fn(&T) -> &str,
) -> Box<dyn Iterator<Item = T> + 'a> {
    let (mut base, mut changed) = (base.peekable(), changed.peekable());
    Box::new(std::iter::from_fn(move || {
        match (base.peek(), changed.peek()) {
            (Some(b), Some(c)) if path(c) < path(b) => changed.next(),
            (Some(_), _) => base.next(),
            (None, _) => changed.next(),
        }
    }))
}

impl CodeView for Merged {
    fn stamp(&self) -> &Stamp {
        self.base.stamp()
    }
    fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_> {
        let base = self.base.files().filter(|f| !self.hides(f.path));
        by_path(base, self.changed.files(), |f| f.path)
    }
    fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
        self.holder(path).file(path)
    }
    fn intent_facts(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
        self.holder(path).intent_facts(path)
    }
    fn modules(&self, path: &str) -> Option<Cow<'_, [ModuleDecl]>> {
        self.holder(path).modules(path)
    }
    fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_> {
        let base = self
            .base
            .defs_named(leaf)
            .filter(|d| !self.hides(d.file.path));
        by_path(base, self.changed.defs_named(leaf), |d| d.file.path)
    }
    fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_> {
        let base = (self.base.mentions_named(leaf)).filter(|m| !self.hides(m.file.path));
        by_path(base, self.changed.mentions_named(leaf), |m| m.file.path)
    }
    fn groupings(&self) -> &Groupings {
        self.base.groupings()
    }
    /// The head's leaves and the worktree's, less each leaf only a masked file defined.
    fn def_leaves(&self) -> Vec<String> {
        let mut leaves: BTreeSet<String> = self.base.def_leaves().into_iter().collect();
        leaves.extend(self.changed.def_leaves());
        for path in &self.hidden {
            for d in self.base.file(path).iter().flat_map(|f| f.defs.iter()) {
                if self.defs_named(&d.leaf).next().is_none() {
                    leaves.remove(&d.leaf);
                }
            }
        }
        leaves.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::doubles::{CountingGroup, MemSource, ToyExtract};
    use crate::code::{encode, Snapshot, Store};
    use rigger_domain::code_view::{Tests, ViewFilter};
    use rigger_domain::composed::{Composed, Honesty, Indexed, WholeMemo};
    use rigger_domain::contextgraph::{ContextGraph, Graph};
    use std::sync::Arc;

    /// What a worktree changes: each path with its bytes, or none when it deleted the file.
    type Changes<'a> = &'a [(&'a str, Option<&'a str>)];

    thread_local! {
        /// The proof rows the overlays this thread read have read ([`read_proof_row`]).
        pub(super) static PROOF_ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A store advanced to a commit of `FILES` in `source`, read by a reader in the worktree `W`.
    struct Fixture {
        root: tempfile::TempDir,
        source: MemSource,
        extract: Arc<ToyExtract>,
        group: CountingGroup,
        commit: String,
    }

    impl Fixture {
        fn new(files: &[(&str, &str)]) -> Self {
            let (root, source) = (tempfile::tempdir().unwrap(), MemSource::default());
            let (extract, group) = (Arc::new(ToyExtract::new(1)), CountingGroup::default());
            let tip = source.commit("c1", files);
            (Store::new(root.path()).advance(&source, &*extract, &group, &tip)).unwrap();
            Self {
                root,
                source,
                extract,
                group,
                commit: tip.commit.unwrap(),
            }
        }

        /// The head read once the worktree holds `changes` ([`MemSource::worktree`]).
        fn head(&self, changes: Changes, memo: &Memo) -> Head {
            self.head_as(&self.extract, changes, memo)
        }

        /// The head the extractor `extract` reads once the worktree holds `changes`: another
        /// binary's read of the same store when `extract` is of another fingerprint.
        fn head_as(&self, extract: &Arc<ToyExtract>, changes: Changes, memo: &Memo) -> Head {
            self.source.worktree(changes);
            self.open_as(extract, memo).unwrap()
        }

        fn open(&self, memo: &Memo) -> Result<Head, String> {
            self.open_as(&self.extract, memo)
        }

        fn open_as(&self, extract: &Arc<ToyExtract>, memo: &Memo) -> Result<Head, String> {
            let (root, wt) = (self.root.path(), Path::new("W"));
            open_head(root, &self.source, extract.clone(), &self.group, wt, memo)
        }

        /// How many files reading the head extracts once the worktree holds `changes`.
        fn extracted(&self, changes: Changes, memo: &Memo) -> usize {
            let before = self.extract.calls();
            self.head(changes, memo);
            self.extract.calls() - before
        }

        /// The files in the store's facts memo on disk, sorted.
        fn entries(&self) -> Vec<std::path::PathBuf> {
            let dir = Store::new(self.root.path()).memo_dir();
            let listed = std::fs::read_dir(dir).into_iter().flatten().flatten();
            let mut entries: Vec<_> = listed.map(|e| e.path()).collect();
            entries.sort();
            entries
        }
    }

    /// The memo a one-shot read opens with: a new process's, over the facts memo on disk.
    fn one_shot() -> Memo {
        Memo::on_disk(Memo::BOUND, MemoCap::STATED)
    }

    /// What a store advanced to a commit of `FILES` with `changes` applied answers whole, less its
    /// groupings: the fresh extraction an overlaid answer of that worktree must equal.
    fn fresh(changes: Changes) -> String {
        let (_store, head) = committed(&applied(FILES, changes));
        ungrouped(&answer(&head).0)
    }

    /// The files of `base` with `changes` applied, by path: a path given text holds it, one given
    /// none is deleted.
    fn applied<'f>(base: &[(&'f str, &'f str)], changes: Changes<'f>) -> Vec<(&'f str, &'f str)> {
        let mut files: std::collections::BTreeMap<&str, &str> = base.iter().copied().collect();
        for &(path, text) in changes {
            match text {
                Some(text) => files.insert(path, text),
                None => files.remove(path),
            };
        }
        files.into_iter().collect()
    }

    /// What a store advanced to a commit of `files` answers, with the store it reads from.
    fn committed(files: &[(&str, &str)]) -> (tempfile::TempDir, Head) {
        let (root, source) = (tempfile::tempdir().unwrap(), MemSource::default());
        let tip = source.commit("c2", files);
        let store = Store::new(root.path());
        let group = CountingGroup::default();
        let snap = store.advance(&source, &ToyExtract::new(1), &group, &tip);
        (root, matched(snap.unwrap()))
    }

    /// The head a reader in the worktree `W` reads when `W` matches the snapshot `snap`.
    fn matched(snap: Snapshot) -> Head {
        Head {
            view: Box::new(snap),
            compared: Compared::Overlaid(0),
            behind: None,
            worktree: "W".into(),
            extract: None,
        }
    }

    /// The filter a read of `head` shows every test under, and the label of its worktree `W`.
    fn shown(head: &Head) -> (ViewFilter, Honesty) {
        let honesty = Honesty {
            worktree: "W".into(),
            compared: head.compared,
            behind: head.behind.clone(),
        };
        let filter = ViewFilter {
            tests: Tests::Include,
        };
        (filter, honesty)
    }

    /// The graph `head` answers whole with every test shown, and its label.
    fn answer(head: &Head) -> (Graph, String) {
        let (filter, honesty) = shown(head);
        let records = Indexed::default();
        let graph = Composed::new(&records, &*head.view, filter, honesty).unwrap();
        let whole = graph.whole().unwrap();
        (whole, graph.stamp_label().to_string())
    }

    /// What `head` answers read whole with every test shown, through `held` when one is given.
    fn whole_read(head: &Head, held: Option<&WholeMemo>) -> String {
        let (filter, honesty) = shown(head);
        let (records, resolution) = (
            Indexed::default(),
            rigger_domain::community::DEFAULT_RESOLUTION,
        );
        let open = match held {
            Some(held) => {
                Composed::whole_held_at(&records, &*head.view, filter, honesty, resolution, held)
            }
            None => Composed::whole_at(&records, &*head.view, filter, honesty, resolution),
        };
        let read = open.unwrap().into_whole().unwrap();
        format!("{:#?} {}", read.graph, read.label)
    }

    fn ids(graph: &Graph) -> Vec<&str> {
        graph.nodes.iter().map(|n| n.id.as_str()).collect()
    }

    /// The tier of the edge from `from` to `to`, when the graph holds one.
    fn tier<'g>(graph: &'g Graph, from: &str, to: &str) -> Option<&'g str> {
        let edge = graph.edges.iter().find(|e| e.from == from && e.to == to);
        edge.map(|e| e.tier.as_str())
    }

    /// `graph` less its groupings: the nodes and edges a grouping names.
    fn ungrouped(graph: &Graph) -> String {
        let mut graph = graph.clone();
        graph.nodes.retain(|n| !n.id.starts_with("community/"));
        graph.edges.retain(|e| !e.to.starts_with("community/"));
        format!("{graph:#?}")
    }

    const FILES: &[(&str, &str)] = &[
        ("src/a.rs", "def alpha\ncall beta\n"),
        ("src/b.rs", "def beta\n"),
        ("tests/t.rs", "def check\ncall alpha\n"),
    ];

    /// A whole read held across worktree changes answers the worktree as it stands: GIVEN one
    /// memo of whole reads, WHEN the head is read whole through it after each row's worktree
    /// changes in order, THEN each read answers what a read of that worktree through no memo
    /// answers.
    #[test]
    fn a_held_whole_read_answers_the_worktree_as_it_stands() {
        let fx = Fixture::new(FILES);
        let (memo, held) = (Memo::new(Memo::BOUND), WholeMemo::new(WholeMemo::BOUND));
        let (gamma, delta) = (
            "def alpha\ndef gamma\ncall beta\n",
            "def alpha\ndef delta\ncall beta\n",
        );
        // (worktree, its changes over the commit)
        let rows: [(&str, Changes); 6] = [
            ("the commit", &[]),
            ("a modified file", &[("src/a.rs", Some(gamma))]),
            ("the file modified again", &[("src/a.rs", Some(delta))]),
            ("the file read again", &[("src/a.rs", Some(delta))]),
            ("a deleted file", &[("src/b.rs", None)]),
            ("the commit again", &[]),
        ];
        for (worktree, changes) in rows {
            let head = fx.head(changes, &memo);
            assert_eq!(
                whole_read(&head, Some(&held)),
                whole_read(&head, None),
                "{worktree}"
            );
        }
    }

    /// An overlay answers the worktree: GIVEN a worktree that modified `src/a.rs`, WHEN the head
    /// is read for it, THEN the answer holds the worktree's definitions and calls of that file and
    /// not the commit's, the rest is the commit's, the whole is what a commit of the worktree's
    /// content answers but for the groupings, and the label says it describes the worktree with
    /// one file taken from it over the stamp, whose groupings it keeps.
    #[test]
    fn overlay_merges_changed_files_and_describes_the_worktree() {
        let fx = Fixture::new(FILES);
        let changed = "def alpha\ndef gamma\ncall beta\n";
        let head = fx.head(&[("src/a.rs", Some(changed))], &Memo::new(Memo::BOUND));
        assert_eq!(head.compared, Compared::Overlaid(1));
        let (graph, label) = answer(&head);
        let c1 = &fx.commit;
        assert_eq!(
            label,
            format!("describes W ({c1} + 1 file); groupings describe {c1}")
        );
        assert!(
            ids(&graph).contains(&"src/a.rs::gamma"),
            "{:?}",
            ids(&graph)
        );
        assert!(ids(&graph).contains(&"src/b.rs::beta"));
        assert_eq!(
            tier(&graph, "src/a.rs::gamma", "src/a.rs::%beta"),
            Some("inferred")
        );
        assert_eq!(tier(&graph, "src/a.rs::alpha", "src/a.rs::%beta"), None);
        let files: Vec<(&str, &str)> = (FILES.iter())
            .map(|&(p, text)| (p, if p == "src/a.rs" { changed } else { text }))
            .collect();
        let (_store, want) = committed(&files);
        assert_eq!(ungrouped(&graph), ungrouped(&answer(&want).0));
    }

    /// A deleted file is masked: GIVEN a worktree that deleted `src/b.rs`, WHEN the head is read
    /// for it, THEN no node of that file is answered, the call to `beta` resolves as one with no
    /// candidate, nothing is extracted, and the deletion counts as a file taken from the worktree.
    #[test]
    fn overlay_masks_deleted_files() {
        let fx = Fixture::new(FILES);
        let memo = Memo::new(Memo::BOUND);
        assert_eq!(fx.extracted(&[("src/b.rs", None)], &memo), 0);
        let head = fx.head(&[("src/b.rs", None)], &memo);
        assert_eq!(head.compared, Compared::Overlaid(1));
        let (graph, _) = answer(&head);
        let of_b = ids(&graph)
            .into_iter()
            .filter(|id| id.starts_with("src/b.rs"));
        assert_eq!(of_b.count(), 0, "{:?}", ids(&graph));
        let (call, beta) = ("src/a.rs::alpha", "src/a.rs::%beta");
        assert_eq!(tier(&graph, call, beta), Some("ambiguous"));
        assert!(!head.view.def_leaves().contains(&"beta".to_string()));
    }

    /// An untracked file is added: GIVEN a worktree holding `src/c.rs`, which the commit does not,
    /// WHEN the head is read for it, THEN that file's definitions and calls are answered and it
    /// alone is extracted.
    #[test]
    fn overlay_adds_untracked_files() {
        let fx = Fixture::new(FILES);
        let (memo, c) = (
            Memo::new(Memo::BOUND),
            ("src/c.rs", Some("def gamma\ncall alpha\n")),
        );
        assert_eq!(fx.extracted(&[c], &Memo::new(Memo::BOUND)), 1);
        let head = fx.head(&[c], &memo);
        assert_eq!(head.compared, Compared::Overlaid(1));
        let (graph, _) = answer(&head);
        assert!(
            ids(&graph).contains(&"src/c.rs::gamma"),
            "{:?}",
            ids(&graph)
        );
        assert_eq!(
            tier(&graph, "src/c.rs::gamma", "src/c.rs::%alpha"),
            Some("inferred")
        );
        assert_eq!(
            fx.extract.bytes_of("src/c.rs").as_deref(),
            Some(&b"def gamma\ncall alpha\n"[..])
        );
    }

    /// The memo keeps a worktree file's facts by its content: GIVEN a worktree file read once,
    /// WHEN the head is read again for the same bytes, THEN nothing is extracted; WHEN its bytes
    /// change, THEN it is extracted again; and a memo bound to one file evicts the other.
    #[test]
    fn overlay_memoises_by_content_hash() {
        let fx = Fixture::new(FILES);
        let a = ("src/a.rs", Some("def alpha\ndef gamma\n"));
        let c = ("src/c.rs", Some("def delta\n"));
        // (the memo's bound, the worktree's changes, the files the read extracts), in order.
        let cases: [(usize, Changes, usize); 7] = [
            (Memo::BOUND, &[a], 1),
            (Memo::BOUND, &[a], 0),
            (
                Memo::BOUND,
                &[("src/a.rs", Some("def alpha\n def inner\n"))],
                1,
            ),
            (Memo::BOUND, &[a, c], 1),
            (1, &[a], 1),
            (1, &[c], 1),
            (1, &[a], 1),
        ];
        let memos = [(Memo::BOUND, Memo::new(Memo::BOUND)), (1, Memo::new(1))];
        for (bound, changes, want) in cases {
            let memo = &memos.iter().find(|(b, _)| *b == bound).unwrap().1;
            assert_eq!(
                fx.extracted(changes, memo),
                want,
                "bound {bound}: {changes:?}"
            );
        }
    }

    /// The facts memo on disk serves a one-shot read and never answers content the worktree does
    /// not hold: GIVEN a worktree file edited back and forth, each read by a new process's memo,
    /// WHEN the head is read for each content, THEN a content read before is not extracted again,
    /// a content not read before is, the same bytes at another path are extracted for that path,
    /// and every answer is what a fresh extraction of the worktree answers.
    #[test]
    fn a_one_shot_read_extracts_each_content_once_and_answers_the_worktree() {
        let fx = Fixture::new(FILES);
        let (v1, v2, v3) = (
            "def alpha\ndef gamma\n",
            "def alpha\ncall beta\ndef delta\n",
            "def omega\n",
        );
        // (the worktree's changes, the files the read extracts), in order.
        let cases: [(Changes, usize); 7] = [
            (&[("src/a.rs", Some(v1))], 1),
            (&[("src/a.rs", Some(v2))], 1),
            (&[("src/a.rs", Some(v1))], 0),
            (&[("src/a.rs", Some(v2))], 0),
            (&[("src/a.rs", Some(v3))], 1),
            (&[("src/a.rs", Some(v1))], 0),
            (&[("src/a.rs", Some(v1)), ("src/c.rs", Some(v1))], 1),
        ];
        for (changes, want) in cases {
            let before = fx.extract.calls();
            let head = fx.head(changes, &one_shot());
            assert_eq!(
                fx.extract.calls() - before,
                want,
                "extracted for {changes:?}"
            );
            assert_eq!(head.compared, Compared::Overlaid(changes.len()));
            assert_eq!(ungrouped(&answer(&head).0), fresh(changes), "{changes:?}");
        }
    }

    /// An entry that does not read whole as the facts of the path and bytes asked for is absent
    /// and replaced: GIVEN an entry written by a read, then removed (a reaper racing the read),
    /// emptied, truncated, altered, or overwritten by another path's or another content's valid
    /// entry (a colliding name), WHEN a new process reads the head for the same content, THEN the
    /// file is extracted again, the answer is the fresh extraction's, and the entry is rewritten
    /// whole.
    #[test]
    fn a_damaged_entry_reads_as_absent_and_is_replaced() {
        let fx = Fixture::new(FILES);
        let (v1, v2) = ("def alpha\ndef gamma\n", "def alpha\ndef delta\n");
        let a: Changes = &[("src/a.rs", Some(v1))];
        let mut written = Vec::new();
        for changes in [&[("src/b.rs", Some(v1))][..], &[("src/a.rs", Some(v2))], a] {
            fx.head(changes, &one_shot());
            let entries = fx.entries();
            let new = entries
                .into_iter()
                .find(|e| !written.iter().any(|(w, _)| w == e));
            let new = new.unwrap_or_else(|| panic!("a read of {changes:?} writes an entry"));
            written.push((new.clone(), std::fs::read(&new).unwrap()));
        }
        let (entry, whole) = written[2].clone();
        let (of_b, of_v2) = (written[0].1.clone(), written[1].1.clone());
        let cut = |n: usize| Some(whole[..n].to_vec());
        let mut flipped = whole.clone();
        flipped[whole.len() / 2] ^= 0xff;
        // (the damage, the entry's bytes after it: none when it is removed)
        let cases: [(&str, Option<Vec<u8>>); 7] = [
            ("removed", None),
            ("emptied", Some(Vec::new())),
            ("truncated by one byte", cut(whole.len() - 1)),
            ("cut in half", cut(whole.len() / 2)),
            ("a byte flipped", Some(flipped)),
            ("another path's entry", Some(of_b)),
            ("another content's entry", Some(of_v2)),
        ];
        for (case, damaged) in cases {
            match damaged {
                Some(bytes) => std::fs::write(&entry, bytes).unwrap(),
                None => std::fs::remove_file(&entry).unwrap(),
            }
            let before = fx.extract.calls();
            let head = fx.head(a, &one_shot());
            assert_eq!(fx.extract.calls() - before, 1, "{case}: extracted");
            assert_eq!(ungrouped(&answer(&head).0), fresh(a), "{case}: answer");
            assert_eq!(
                std::fs::read(&entry).ok(),
                Some(whole.clone()),
                "{case}: entry"
            );
        }
    }

    /// A memo that cannot be written leaves the answer alone: GIVEN a store whose memo directory
    /// is a file, WHEN the head is read twice for a changed worktree, THEN each read extracts the
    /// file and answers what a fresh extraction answers.
    #[test]
    fn an_unwritable_memo_leaves_the_answer_alone() {
        let fx = Fixture::new(FILES);
        std::fs::write(Store::new(fx.root.path()).memo_dir(), b"a file").unwrap();
        let a: Changes = &[("src/a.rs", Some("def alpha\ndef gamma\n"))];
        for read in 0..2 {
            let before = fx.extract.calls();
            let head = fx.head(a, &one_shot());
            assert_eq!(fx.extract.calls() - before, 1, "read {read}");
            assert_eq!(head.compared, Compared::Overlaid(1), "read {read}");
            assert_eq!(ungrouped(&answer(&head).0), fresh(a), "read {read}");
        }
    }

    /// Two binaries sharing a store keep each other's memo: GIVEN a store read by extractors of
    /// two fingerprints, WHEN each reads the head of one changed worktree in turn, THEN each
    /// extracts the file on its first read alone, every read answers what a fresh extraction
    /// answers, and the memo holds one entry of each.
    #[test]
    fn two_fingerprints_alternating_reads_extract_once_each() {
        let fx = Fixture::new(FILES);
        let other = Arc::new(ToyExtract::new(2));
        fx.head_as(&other, &[], &one_shot());
        let a: Changes = &[("src/a.rs", Some("def alpha\ndef gamma\n"))];
        // (the reader, the files its read extracts), in order.
        let reads: [(&Arc<ToyExtract>, usize); 6] = [
            (&fx.extract, 1),
            (&other, 1),
            (&fx.extract, 0),
            (&other, 0),
            (&fx.extract, 0),
            (&other, 0),
        ];
        for (read, (extract, want)) in reads.into_iter().enumerate() {
            let before = extract.calls();
            let head = fx.head_as(extract, a, &one_shot());
            assert_eq!(extract.calls() - before, want, "read {read}: extracted");
            assert_eq!(head.compared, Compared::Overlaid(1), "read {read}");
            assert_eq!(ungrouped(&answer(&head).0), fresh(a), "read {read}");
        }
        assert_eq!(fx.entries().len(), 2, "{:?}", fx.entries());
    }

    /// A head carries the extractor the store opened it with: GIVEN a store, WHEN a reader opens
    /// its head from a worktree matching it and from one differing from it, THEN each head holds
    /// that very extractor, the one a doc read takes a span's text from.
    #[test]
    fn a_head_carries_the_extractor_the_store_opened_with() {
        let fx = Fixture::new(FILES);
        let opened: Arc<dyn Extract> = fx.extract.clone();
        let cases: [(&str, Changes); 2] = [
            ("a matching worktree", &[]),
            ("a differing worktree", &[("src/a.rs", Some("def alpha\n"))]),
        ];
        for (case, changes) in cases {
            let head = fx.head(changes, &one_shot());
            let held = head.extract.as_ref();
            assert!(
                held.is_some_and(|held| Arc::ptr_eq(held, &opened)),
                "{case}"
            );
        }
    }

    /// An open that extracts a file reaps the memo, whether or not its entry is written: GIVEN a
    /// memo holding an entry of a fingerprint the store keeps no snapshot of, and the read's own
    /// entry gone, or held off by a directory in its place, WHEN a one-shot read extracts the
    /// changed file, THEN it answers what a fresh extraction answers, the other entry is gone and
    /// only the read's own name stays.
    #[test]
    fn an_open_that_extracts_reaps_the_memo() {
        let a: Changes = &[("src/a.rs", Some("def alpha\ndef gamma\n"))];
        let cases = [
            ("the entry is written", false),
            ("the entry cannot be written", true),
        ];
        for (case, held_off) in cases {
            let fx = Fixture::new(FILES);
            fx.head(a, &one_shot());
            let own = fx.entries();
            assert_eq!(own.len(), 1, "{case}: {own:?}");
            std::fs::remove_file(&own[0]).unwrap();
            if held_off {
                std::fs::create_dir(&own[0]).unwrap();
                std::fs::write(own[0].join("held"), b"a file").unwrap();
            }
            let other = fingerprint(&*fx.extract, &fx.group) ^ 1;
            let dir = Store::new(fx.root.path()).memo_dir();
            std::fs::write(dir.join(format!("{other:016x}-other.facts")), b"an entry").unwrap();
            let before = fx.extract.calls();
            let head = fx.head(a, &one_shot());
            assert_eq!(fx.extract.calls() - before, 1, "{case}: extracted");
            assert_eq!(ungrouped(&answer(&head).0), fresh(a), "{case}");
            assert_eq!(fx.entries(), own, "{case}");
        }
    }

    /// A reaper racing reads fails closed to extraction: GIVEN a reaper emptying the memo over
    /// and over, WHEN one-shot reads of a file edited back and forth run beside it, THEN every
    /// read is overlaid and answers what a fresh extraction answers, and the reaper's last pass
    /// leaves the memo empty.
    #[test]
    fn a_reaper_racing_reads_fails_closed_to_extraction() {
        let fx = Fixture::new(FILES);
        let empty = MemoCap {
            bytes: 0,
            ..MemoCap::STATED
        };
        let reaper = Store::new(fx.root.path());
        let edits: [Changes; 2] = [
            &[("src/a.rs", Some("def alpha\ndef gamma\n"))],
            &[("src/a.rs", Some("def alpha\ncall beta\ndef delta\n"))],
        ];
        let wanted = edits.map(fresh);
        std::thread::scope(|scope| {
            let reads = scope.spawn(|| {
                for round in 0..200 {
                    let head = fx.head(edits[round % 2], &one_shot());
                    assert_eq!(head.compared, Compared::Overlaid(1), "round {round}");
                    let got = ungrouped(&answer(&head).0);
                    assert_eq!(got, wanted[round % 2], "round {round}");
                }
            });
            while !reads.is_finished() {
                reaper.reap_memo(empty, SystemTime::now());
            }
            reaper.reap_memo(empty, SystemTime::now());
            reads.join().unwrap();
        });
        assert_eq!(fx.entries(), Vec::<std::path::PathBuf>::new());
    }

    /// Resolution reads the overlaid view: GIVEN a commit whose `run` calls `helper`, which
    /// nothing defines, and a test that calls `run`, WHEN the worktree adds an untracked file that
    /// defines `helper`, THEN the call's tier moves from ambiguous to inferred and the test's
    /// proof of `run` holds; WHEN it also adds a second candidate `run`, THEN the untouched
    /// test's call proves nothing. Only the head of a worktree matching its commit offers the
    /// code half the store settled whole, and a neighbourhood read under the default filter, which
    /// reads that half when it is offered, answers the call's tier alike: an overlay's change to a
    /// file moves the edges of an id in a file it leaves alone.
    #[test]
    fn resolution_over_the_overlay_describes_the_worktree() {
        let files = [
            ("src/a.rs", "def run\ncall helper\n"),
            ("tests/t.rs", "def check\ncall run\n"),
        ];
        let fx = Fixture::new(&files);
        let memo = Memo::new(Memo::BOUND);
        let (helper, second) = (
            ("src/h.rs", Some("def helper\n")),
            ("src/r.rs", Some("def run\n")),
        );
        // (the worktree's changes, whether the head offers the settled code half, the tier of
        // the call to `helper`, the proof of `run`)
        let proved = Some(r#"["tests/t.rs:2"]"#);
        let cases: [(Changes, bool, &str, Option<&str>); 3] = [
            (&[], true, "ambiguous", proved),
            (&[helper], false, "inferred", proved),
            (&[helper, second], false, "inferred", None),
        ];
        let (run, call) = ("src/a.rs::run", "src/a.rs::%helper");
        for (changes, offers, want_tier, want_proof) in cases {
            let head = fx.head(changes, &memo);
            let offered = (head.view.settled()).is_some_and(|settled| settled.half().is_some());
            assert_eq!(
                offered, offers,
                "{changes:?}: the settled code half offered"
            );
            let (_, honesty) = shown(&head);
            let records = Indexed::default();
            let near = Composed::near(&records, &*head.view, ViewFilter::default(), honesty, None);
            let seen = near.unwrap().subgraph(&[run.to_string()], 1).unwrap();
            assert_eq!(tier(&seen, run, call), Some(want_tier), "{changes:?}: near");
            let (graph, _) = answer(&head);
            assert_eq!(tier(&graph, run, call), Some(want_tier), "{changes:?}");
            let node = graph.nodes.iter().find(|n| n.id == run).unwrap();
            let proof = node.attrs.get("proof_evidence").map(String::as_str);
            assert_eq!(proof, want_proof, "{changes:?}");
        }
    }

    /// The groupings stay the stamp's and the label says so: GIVEN a worktree that adds a
    /// definition, WHEN the head is read for it, THEN the community holds the commit's
    /// definitions alone and the label names the stamp as what the groupings describe; with
    /// nothing differing, the label names the stamp alone.
    #[test]
    fn groupings_under_the_overlay_are_labelled_with_the_stamp() {
        let fx = Fixture::new(FILES);
        let (memo, c1) = (Memo::new(Memo::BOUND), &fx.commit);
        let exact = fx.head(&[], &memo);
        assert_eq!(exact.compared, Compared::Overlaid(0));
        assert_eq!(answer(&exact).1, format!("describes {c1}"));
        let head = fx.head(&[("src/b.rs", Some("def beta\ndef zeta\n"))], &memo);
        let members = &head.view.groupings().communities[0].members;
        assert_eq!(members, &exact.view.groupings().communities[0].members);
        assert!(
            !members.iter().any(|m| m == "src/b.rs::zeta"),
            "{members:?}"
        );
        let want = format!("describes W ({c1} + 1 file); groupings describe {c1}");
        assert_eq!(answer(&head).1, want);
    }

    /// An overlay gives the view it lies over: GIVEN a worktree that modifies one file, deletes one and adds
    /// one, WHEN the head is read for it, THEN the stamped view holds the commit's files and not the
    /// worktree's, beside the same groupings; and a head of a worktree that matches its commit gives none,
    /// being that view itself.
    #[test]
    fn an_overlay_gives_the_view_of_the_stamped_commit() {
        let fx = Fixture::new(FILES);
        let memo = Memo::new(Memo::BOUND);
        assert!(fx.head(&[], &memo).view.stamped().is_none());
        let changes: Changes = &[
            ("src/a.rs", Some("def gamma\n")),
            ("src/b.rs", None),
            ("src/c.rs", Some("def delta\n")),
        ];
        let head = fx.head(changes, &memo);
        let stamped = head.view.stamped().expect("the worktree differs");
        let files = |view: &dyn CodeView| -> Vec<String> {
            view.files().map(|file| file.path.to_string()).collect()
        };
        assert_eq!(files(&*head.view), ["src/a.rs", "src/c.rs", "tests/t.rs"]);
        assert_eq!(files(stamped), ["src/a.rs", "src/b.rs", "tests/t.rs"]);
        assert_eq!(stamped.def_leaves(), ["alpha", "beta", "check"]);
        assert_eq!(stamped.groupings(), head.view.groupings());
    }

    /// A proof lookup over the overlay reads only its hits, as the snapshot's do: GIVEN an overlay
    /// that settled one test file's proofs again beside the head's, WHEN the proofs of one
    /// definition or in one file are read, THEN they are its calls in proof order, and the rows
    /// read are those calls alone.
    #[test]
    fn overlay_proof_lookups_read_only_their_hits() {
        let files = [
            ("src/a.rs", "def alpha\ndef beta\ndef gamma\n"),
            (
                "tests/t.rs",
                "def check\ncall alpha\ncall beta\ncall gamma\n",
            ),
            ("tests/u.rs", "def other\ncall beta\n"),
        ];
        let fx = Fixture::new(&files);
        let u = ("tests/u.rs", Some("def other\ncall beta\ncall gamma\n"));
        let head = fx.head(&[u], &Memo::new(Memo::BOUND));
        let settled = head.view.settled().expect("the overlay settles its proofs");
        assert_eq!(settled.proofs(Proofs::All).len(), 5);
        // (the lookup, the evidence of the calls it answers, in proof order)
        let cases: [(Proofs, &[&str]); 6] = [
            (Proofs::Of("src/a.rs::alpha"), &["tests/t.rs:2"]),
            (
                Proofs::Of("src/a.rs::beta"),
                &["tests/t.rs:3", "tests/u.rs:2"],
            ),
            (
                Proofs::Of("src/a.rs::gamma"),
                &["tests/t.rs:4", "tests/u.rs:3"],
            ),
            (Proofs::Of("src/a.rs::none"), &[]),
            (Proofs::In("tests/u.rs"), &["tests/u.rs:2", "tests/u.rs:3"]),
            (
                Proofs::In("tests/t.rs"),
                &["tests/t.rs:2", "tests/t.rs:3", "tests/t.rs:4"],
            ),
        ];
        for (of, want) in cases {
            let before = PROOF_ROWS_READ.with(std::cell::Cell::get);
            let got: Vec<String> = (settled.proofs(of).into_iter())
                .map(|c| c.evidence)
                .collect();
            let read = PROOF_ROWS_READ.with(std::cell::Cell::get) - before;
            assert_eq!(got, want, "{of:?}");
            assert_eq!(read, want.len(), "rows read for {of:?}");
        }
    }

    /// A QUALIFIED PROOF RESETTLES under the overlay: GIVEN a commit whose tests call `new`
    /// qualified by `Cursor`, `Store`, `Reader` or `AtomicU64`, WHEN the worktree adds a second
    /// `impl Cursor` holding `new`, adds a file holding only the type `AtomicU64`, or renames an
    /// `impl` mention over unchanged method ids, THEN each `new` is proved by exactly the test
    /// calls the proof rule credits it with, its qualifier narrowing each, those of a test file the
    /// worktree leaves alone included; the head's test files and proof calls are a fresh advance's
    /// of the worktree's content, its whole graph too; and the whole and near reads carry each
    /// `new` the worktree defines, with its proofs.
    #[test]
    fn a_qualified_proof_resettles_under_the_overlay() {
        let cursor = (
            "src/cursor.rs",
            "def cursor_impl impl\nuse impl Cursor\n def new\n",
        );
        let qualified = [
            cursor,
            (
                "src/store.rs",
                "def store_impl impl\nuse impl Store\n def new\n",
            ),
            ("tests/read.rs", "def reads\ncall Reader::new\n"),
            (
                "tests/seq.rs",
                "def steps\ncall Cursor::new\ncall Store::new\n",
            ),
        ];
        let atomic = [
            cursor,
            ("tests/count.rs", "def counts\ncall AtomicU64::new\n"),
        ];
        let (cursor_new, store_new, ext_new) = (
            "src/cursor.rs::cursor_impl::new",
            "src/store.rs::store_impl::new",
            "src/cursor_ext.rs::cursor_ext_impl::new",
        );
        let (steps, reads, counts) = (
            "tests/seq.rs::steps",
            "tests/read.rs::reads",
            "tests/count.rs::counts",
        );
        let both = [
            (cursor_new, "tests/seq.rs:2", steps),
            (store_new, "tests/seq.rs:3", steps),
        ];
        type Proved<'a> = &'a [(&'a str, &'a str, &'a str)];
        // (case, the commit's files, the worktree's changes, the proof calls at the commit and in
        // the worktree, each as (target, evidence, caller) in proof order)
        type Row<'a> = (
            &'a str,
            &'a [(&'a str, &'a str)],
            Changes<'a>,
            Proved<'a>,
            Proved<'a>,
        );
        let rows: [Row; 3] = [
            (
                "a second impl Cursor holding new",
                &qualified,
                &[(
                    "src/cursor_ext.rs",
                    Some("def cursor_ext_impl impl\nuse impl Cursor\n def new\n"),
                )],
                &both,
                &[(store_new, "tests/seq.rs:3", steps)],
            ),
            (
                "a file holding only the type AtomicU64",
                &atomic,
                &[("src/atomic.rs", Some("def AtomicU64 type\n"))],
                &[],
                &[(cursor_new, "tests/count.rs:2", counts)],
            ),
            (
                "an impl mention renamed over unchanged method ids",
                &qualified,
                &[(
                    "src/cursor.rs",
                    Some("def cursor_impl impl\nuse impl Reader\n def new\n"),
                )],
                &both,
                &[
                    (cursor_new, "tests/read.rs:2", reads),
                    (store_new, "tests/seq.rs:3", steps),
                ],
            ),
        ];
        // The proof attrs of the node `id` in `graph`, or none when the graph holds no such node.
        let attrs = |graph: &Graph, id: &str| -> Option<[Option<String>; 2]> {
            let node = graph.nodes.iter().find(|n| n.id == id)?;
            let attr = |key: &str| node.attrs.get(key).cloned();
            Some([attr("proven_by"), attr("proof_evidence")])
        };
        for (case, files, changes, at_commit, in_worktree) in rows {
            let (fx, memo) = (Fixture::new(files), Memo::new(Memo::BOUND));
            for (changes, want) in [(&[][..], at_commit), (changes, in_worktree)] {
                let case = format!("{case}, {changes:?}");
                let head = fx.head(changes, &memo);
                let settled = head.view.settled().expect("the head holds settled rows");
                let got: Vec<(String, String, Option<String>)> = (settled.proofs(Proofs::All))
                    .into_iter()
                    .map(|c| (c.target, c.evidence, c.caller))
                    .collect();
                let owned = |&(target, evidence, caller): &(&str, &str, &str)| {
                    (target.into(), evidence.into(), Some(caller.into()))
                };
                assert_eq!(got, want.iter().map(owned).collect::<Vec<_>>(), "{case}");
                let worktree = applied(files, changes);
                let (_store, fresh) = committed(&worktree);
                let rows_of = |settled: &dyn Settled| {
                    (settled.test_files().join(" "), settled.proofs(Proofs::All))
                };
                let full = fresh.view.settled().expect("a snapshot holds settled rows");
                assert_eq!(rows_of(settled), rows_of(full), "{case}: the settled rows");
                let whole = answer(&head).0;
                assert_eq!(ungrouped(&whole), ungrouped(&answer(&fresh).0), "{case}");
                let (filter, honesty) = shown(&head);
                let records = Indexed::default();
                let near = Composed::near(&records, &*head.view, filter, honesty, None).unwrap();
                for id in [cursor_new, store_new, ext_new] {
                    let held =
                        (worktree.iter()).any(|(path, _)| id.starts_with(&format!("{path}::")));
                    let evidence: Vec<String> = (want.iter())
                        .filter(|(target, ..)| *target == id)
                        .map(|(_, evidence, _)| format!("{evidence:?}"))
                        .collect();
                    let proof = (!evidence.is_empty()).then(|| {
                        [
                            evidence.len().to_string(),
                            format!("[{}]", evidence.join(",")),
                        ]
                    });
                    let want = held.then(|| proof.map_or([None, None], |p| p.map(Some)));
                    assert_eq!(attrs(&whole, id), want, "{case}: {id} read whole");
                    let seen = near.subgraph(&[id.to_string()], 0).unwrap();
                    assert_eq!(attrs(&seen, id), want, "{case}: {id} read near");
                }
            }
        }
    }

    /// A worktree whose differing file cannot be read, or that cannot be compared at all, is
    /// uncomparable: GIVEN either, WHEN the head is read for it, THEN no file is overlaid, every
    /// code fact is withheld, and the label says the worktree cannot be compared.
    #[test]
    fn an_unreadable_differing_file_leaves_the_worktree_uncomparable() {
        let fx = Fixture::new(FILES);
        let memo = Memo::new(Memo::BOUND);
        let uncompared = Fixture::new(FILES);
        fx.source.unreadable("src/a.rs");
        fx.source.worktree(&[("src/a.rs", Some("def other\n"))]);
        for (fx, case) in [(&fx, "unreadable"), (&uncompared, "no worktree")] {
            let head = fx.open(&memo).unwrap();
            assert_eq!(head.compared, Compared::Uncomparable, "{case}");
            let (graph, label) = answer(&head);
            let want = format!("describes {}; W cannot be compared; ", fx.commit);
            assert!(label.starts_with(&want), "{case}: {label}");
            let code = ids(&graph).into_iter().filter(|id| id.starts_with("src/"));
            assert_eq!(code.count(), 0, "{case}: {:?}", ids(&graph));
        }
    }

    /// A MODULE ROOT IS DECIDED AT READ through the store: GIVEN facts whose module declarations
    /// place a module apart as a root (`as_root`) and as a child (`as_child`), with a code file at
    /// the first path of both lists where they differ, WHEN they are encoded to a snapshot and the
    /// head over it is read whole and near with every test shown, THEN the CONTAINS edges into each
    /// file come from exactly the declarations that reach it: those of a root (`src/bin/tool.rs`,
    /// `src/lib.rs`, and `src/p/y.rs`, which `src/lib.rs` loads by `#[path]`) read `as_root`, and
    /// those of a file a plain declaration reaches (`src/code/mod.rs`, `src/a.rs`) read `as_child`;
    /// and the snapshot settled as test files exactly the files its test-only declarations reach.
    #[test]
    fn a_module_root_is_decided_at_read_through_the_store() {
        use crate::code::snapshot::tests::{proving_file, stamp};
        use rigger_domain::code_facts::Scope;
        use rigger_domain::contextgraph::REL_CONTAINS;
        // A module declaration: its name, test mark, `as_root` and `as_child` lists, and whether
        // it carries a `#[path]` attribute.
        type Decl<'a> = (&'a str, bool, &'a [&'a str], &'a [&'a str], bool);
        // A code file at `path` declaring each of `decls` by a definition of its name.
        let declaring = |path: &str, decls: &[Decl]| {
            let names: Vec<&str> = decls.iter().map(|d| d.0).collect();
            let list = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect();
            FileFacts {
                modules: (decls.iter().enumerate())
                    .map(
                        |(def, &(name, test, as_root, as_child, path_attr))| ModuleDecl {
                            name: name.into(),
                            def: def as u32,
                            test,
                            as_root: list(as_root),
                            as_child: list(as_child),
                            path_attr,
                        },
                    )
                    .collect(),
                ..proving_file(path, Scope::Product, &names, &[], &[])
            }
        };
        let declarations = [
            declaring(
                "src/bin/tool.rs",
                &[
                    (
                        "x",
                        false,
                        &["src/bin/x.rs", "src/bin/x/mod.rs"],
                        &["src/bin/tool/x.rs", "src/bin/tool/x/mod.rs"],
                        false,
                    ),
                    (
                        "tests",
                        true,
                        &["src/bin/tests.rs", "src/bin/tests/mod.rs"],
                        &["src/bin/tool/tests.rs", "src/bin/tool/tests/mod.rs"],
                        false,
                    ),
                ],
            ),
            declaring(
                "src/lib.rs",
                &[
                    ("y", false, &["src/p/y.rs"], &["src/p/y.rs"], true),
                    (
                        "code",
                        false,
                        &["src/code.rs", "src/code/mod.rs"],
                        &["src/code.rs", "src/code/mod.rs"],
                        false,
                    ),
                    (
                        "a",
                        false,
                        &["src/a.rs", "src/a/mod.rs"],
                        &["src/a.rs", "src/a/mod.rs"],
                        false,
                    ),
                ],
            ),
            declaring(
                "src/p/y.rs",
                &[(
                    "z",
                    false,
                    &["src/p/z.rs", "src/p/z/mod.rs"],
                    &["src/p/y/z.rs", "src/p/y/z/mod.rs"],
                    false,
                )],
            ),
            declaring(
                "src/code/mod.rs",
                &[(
                    "advance",
                    false,
                    &["src/code/advance.rs", "src/code/advance/mod.rs"],
                    &["src/code/advance.rs", "src/code/advance/mod.rs"],
                    false,
                )],
            ),
            declaring(
                "src/a.rs",
                &[
                    (
                        "b",
                        false,
                        &["src/b.rs", "src/b/mod.rs"],
                        &["src/a/b.rs", "src/a/b/mod.rs"],
                        false,
                    ),
                    (
                        "tests",
                        true,
                        &["src/tests.rs", "src/tests/mod.rs"],
                        &["src/a/tests.rs", "src/a/tests/mod.rs"],
                        false,
                    ),
                ],
            ),
        ];
        // (the case, a file, the definitions whose CONTAINS edges reach it); a file no row of
        // `declarations` holds is a code file that declares nothing.
        let cases: [(&str, &str, &[&str]); 14] = [
            (
                "a root's declaration reaches its `as_root` file",
                "src/bin/x.rs",
                &["src/bin/tool.rs::x"],
            ),
            (
                "a root's declaration reaches no file at its `as_child` path",
                "src/bin/tool/x.rs",
                &[],
            ),
            (
                "a root's test-only declaration reaches its `as_root` file",
                "src/bin/tests.rs",
                &["src/bin/tool.rs::tests"],
            ),
            (
                "a root's test-only declaration reaches no file at its `as_child` path",
                "src/bin/tool/tests.rs",
                &[],
            ),
            (
                "the library root's `#[path]` declaration reaches its file",
                "src/p/y.rs",
                &["src/lib.rs::y"],
            ),
            (
                "a file the library root loads by `#[path]` declares as a root",
                "src/p/z.rs",
                &["src/p/y.rs::z"],
            ),
            (
                "a file the library root loads by `#[path]` reaches no file at its `as_child` path",
                "src/p/y/z.rs",
                &[],
            ),
            (
                "the library root reaches a `mod.rs` file plain",
                "src/code/mod.rs",
                &["src/lib.rs::code"],
            ),
            (
                "a reached `mod.rs` file declares",
                "src/code/advance.rs",
                &["src/code/mod.rs::advance"],
            ),
            (
                "the library root reaches a file plain",
                "src/a.rs",
                &["src/lib.rs::a"],
            ),
            (
                "a file reached plain declares as a child",
                "src/a/b.rs",
                &["src/a.rs::b"],
            ),
            (
                "a file reached plain reaches no file at its `as_root` path",
                "src/b.rs",
                &[],
            ),
            (
                "a child's test-only declaration reaches its `as_child` file",
                "src/a/tests.rs",
                &["src/a.rs::tests"],
            ),
            (
                "a child's test-only declaration reaches no file at its `as_root` path",
                "src/tests.rs",
                &[],
            ),
        ];
        let leaves = (cases.iter())
            .filter(|(_, file, _)| declarations.iter().all(|d| d.path != *file))
            .map(|(_, file, _)| declaring(file, &[]));
        let files = declarations.iter().cloned().chain(leaves).collect();
        let view = FactsView::new(stamp(None, 1), files);
        let bytes = encode(&view, &Groupings::default()).expect("encodes");
        let head = matched(Snapshot::decode(bytes).expect("decodes"));
        let settled = head.view.settled().expect("a snapshot settles");
        assert_eq!(
            settled.test_files(),
            ["src/a/tests.rs", "src/bin/tests.rs"],
            "the test files a test-only declaration reaches"
        );
        let whole = answer(&head).0;
        let (filter, honesty) = shown(&head);
        let records = Indexed::default();
        let near = Composed::near(&records, &*head.view, filter, honesty, None).unwrap();
        // The definitions whose CONTAINS edges in `graph` reach `file`, sorted.
        let into = |graph: &Graph, file: &str| {
            let mut from: Vec<String> = (graph.edges.iter())
                .filter(|e| e.to == file && e.rel.as_str() == REL_CONTAINS)
                .map(|e| e.from.clone())
                .collect();
            from.sort();
            from
        };
        for (case, file, want) in cases {
            let seen = near.subgraph(&[file.to_string()], 1).unwrap();
            for (read, graph) in [("whole", &whole), ("near", &seen)] {
                assert_eq!(into(graph, file), want, "{case}: {file} read {read}");
            }
        }
    }
}
