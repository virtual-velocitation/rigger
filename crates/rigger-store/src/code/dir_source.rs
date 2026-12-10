//! [`DirTreeSource`]: the tree of a directory with no git. A file's content id is the FNV-1a hash
//! of its bytes, and the tree id is the hash over the sorted (path, content id) pairs, so the same
//! content always names the same tree.

use crate::walk::{tree_path, walk_scoped};
use rigger_domain::code_facts::Tip;
use rigger_domain::code_view::{Entry, TreeSource, WorktreeDiff};
use rigger_domain::playbooks::fnv1a_64;
use std::collections::{BTreeSet, HashMap};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The head a directory source names: a directory has no ref.
pub const DIRECTORY_HEAD: &str = "directory";

/// The content id of `bytes`.
pub fn content_id(bytes: &[u8]) -> String {
    format!("{:016x}", fnv1a_64(bytes))
}

/// The tree id of `entries`, which must be sorted by path.
pub fn tree_id(entries: &[Entry]) -> String {
    let mut listing = Vec::new();
    for e in entries {
        listing.extend_from_slice(e.path.as_bytes());
        listing.push(0);
        listing.extend_from_slice(e.blob.as_bytes());
        listing.push(b'\n');
    }
    content_id(&listing)
}

/// What one walk of a directory found.
struct Walked {
    /// Every file a tree's facts cover, path-sorted, with its content id.
    entries: Vec<Entry>,
    /// The in-scope files the walk could not read (a permissions race, a file removed
    /// mid-walk), path-sorted: no tree's listing holds them, since they have no bytes to hash.
    unreadable: Vec<String>,
}

/// The paths of the files the one scoped walk visits under `root` (the domain's scope rule and the
/// committed `.gitignore` applied, symlinks skipped), `/`-separated and byte-wise path-sorted.
fn listed(root: &Path) -> Vec<String> {
    let mut paths = Vec::new();
    let _ = walk_scoped(root, None, &mut |file| {
        paths.extend(tree_path(root, file));
        ControlFlow::Continue(())
    });
    paths.sort();
    paths
}

/// Every file under `root` a tree's facts cover: the [`listed`] files, read for their content ids.
/// A file that cannot be read is kept apart from the entries.
fn walk(root: &Path) -> Walked {
    let mut walked = Walked {
        entries: Vec::new(),
        unreadable: Vec::new(),
    };
    for path in listed(root) {
        match std::fs::read(root.join(&path)) {
            Ok(bytes) => walked.entries.push(Entry {
                path,
                blob: content_id(&bytes),
            }),
            Err(_) => walked.unreadable.push(path),
        }
    }
    walked
}

/// The tree of a directory with no git. A tree id names a listing this source has seen, since a
/// directory keeps no history: `head` lists the directory and holds that listing in place of the
/// one before, and the other operations that take a tree answer for the tree it holds and refuse
/// any other. The source holds one listing however long it lives.
pub struct DirTreeSource {
    root: PathBuf,
    /// The last head's tree id to its listing: one entry at most.
    listings: Mutex<HashMap<String, Vec<Entry>>>,
}

impl DirTreeSource {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            listings: Mutex::new(HashMap::new()),
        }
    }

    fn remembered(&self, tree: &str) -> Result<Vec<Entry>, String> {
        let listings = self.listings.lock().map_err(|e| e.to_string())?;
        listings
            .get(tree)
            .cloned()
            .ok_or_else(|| format!("tree {tree} is not a listing of {}", self.root.display()))
    }
}

impl TreeSource for DirTreeSource {
    fn head(&self) -> Result<Tip, String> {
        let entries = walk(&self.root).entries;
        let tree = tree_id(&entries);
        *self.listings.lock().map_err(|e| e.to_string())? =
            HashMap::from([(tree.clone(), entries)]);
        Ok(Tip {
            head: DIRECTORY_HEAD.into(),
            commit: None,
            tree,
        })
    }

    fn list(&self, tree: &str) -> Result<Vec<Entry>, String> {
        self.remembered(tree)
    }

    /// The [`listed`] files of `worktree`, the directory asked about, whatever this source's
    /// root: the files a walk of it visits, which a listing of it never fails to give.
    fn text_files(&self, worktree: &Path) -> Result<Vec<String>, String> {
        Ok(listed(worktree))
    }

    fn changed_against_worktree(
        &self,
        tree: &str,
        worktree: &Path,
    ) -> Result<WorktreeDiff, String> {
        let held: HashMap<String, String> = self
            .remembered(tree)?
            .into_iter()
            .map(|e| (e.path, e.blob))
            .collect();
        let now = walk(worktree);
        let blobs: HashMap<&str, &str> = now
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.blob.as_str()))
            .collect();
        let unreadable: BTreeSet<&str> = now.unreadable.iter().map(String::as_str).collect();
        let mut diff = WorktreeDiff::default();
        for (path, blob) in &held {
            match blobs.get(path.as_str()) {
                Some(now) if now == blob => {}
                Some(_) => diff.modified.push(path.clone()),
                // A file the worktree holds but cannot read is modified, since its content is
                // unknown; a read of it then fails.
                None if unreadable.contains(path.as_str()) => diff.modified.push(path.clone()),
                None => diff.deleted.push(path.clone()),
            }
        }
        let unheld = (blobs.keys().copied()).chain(unreadable.iter().copied());
        diff.untracked = unheld
            .filter(|path| !held.contains_key(*path))
            .map(str::to_owned)
            .collect();
        for paths in [&mut diff.modified, &mut diff.deleted, &mut diff.untracked] {
            paths.sort();
        }
        Ok(diff)
    }

    /// Reads each path from `worktree` as a walk lists a file: a regular file, never through a
    /// symlink and never a FIFO or device, which a walk skips.
    fn read_worktree(
        &self,
        worktree: &Path,
        paths: &[&str],
        sink: &mut dyn FnMut(&str, &[u8]),
    ) -> Result<(), String> {
        for path in paths {
            let file = worktree.join(path);
            let regular = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file());
            if !regular {
                return Err(format!("{} is not a regular file", file.display()));
            }
            let bytes =
                std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
            sink(path, &bytes);
        }
        Ok(())
    }

    /// Reads each blob from a path a remembered listing gives it, and refuses bytes that no
    /// longer hash to it: the directory changed since it was listed.
    fn read_blobs(
        &self,
        blobs: &[String],
        sink: &mut dyn FnMut(&str, &[u8]),
    ) -> Result<(), String> {
        let paths: HashMap<String, String> = {
            let listings = self.listings.lock().map_err(|e| e.to_string())?;
            listings
                .values()
                .flatten()
                .map(|e| (e.blob.clone(), e.path.clone()))
                .collect()
        };
        for blob in blobs {
            let path = paths
                .get(blob)
                .ok_or_else(|| format!("blob {blob} is in no listing"))?;
            let file = self.root.join(path);
            let bytes =
                std::fs::read(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
            if content_id(&bytes) != *blob {
                return Err(format!("{path} changed since it was listed"));
            }
            sink(blob, &bytes);
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::sync::mpsc;
    use std::time::Duration;

    /// A directory holding one regular file, `src/lib.rs`, and an empty `.rigger`, so a corner
    /// can sit both in the walked tree and at the always-in-scope workflow path.
    fn tree_with_one_file() -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(root.path().join("src")).expect("create src");
        std::fs::create_dir_all(root.path().join(".rigger")).expect("create .rigger");
        std::fs::write(root.path().join("src/lib.rs"), b"fn real() {}\n").expect("write lib.rs");
        root
    }

    /// The bytes of a file outside the tree, which no answer may hold.
    const OUTSIDE: &[u8] = b"bytes outside the root\n";

    fn mkfifo(path: &Path) {
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "test setup: mkfifo must succeed");
    }

    /// What the directory source answers over a tree.
    struct Answers {
        /// The head's listing.
        paths: Vec<String>,
        /// The listed blobs, and the blobs a read of them gave.
        blobs: Vec<String>,
        read: Vec<String>,
        /// Whether a read of the outside file's content was refused, and what it gave.
        outside_refused: bool,
        outside_read: Vec<String>,
        diff: WorktreeDiff,
        /// Whether a read of the corner from the worktree gave bytes.
        corner_read: bool,
    }

    /// The source's answers over `root`, run off the test's thread so a corner that blocks a read
    /// fails the test instead of hanging it.
    fn answers(root: &Path, outside_blob: String) -> Answers {
        let at = root.to_path_buf();
        let (done, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let source = DirTreeSource::new(&at);
            let run = || -> Result<Answers, String> {
                let tip = source.head()?;
                let listing = source.list(&tip.tree)?;
                let blobs: Vec<String> = listing.iter().map(|e| e.blob.clone()).collect();
                let mut read = Vec::new();
                source.read_blobs(&blobs, &mut |blob, _| read.push(blob.to_owned()))?;
                let mut outside_read = Vec::new();
                let outside_refused = source
                    .read_blobs(&[outside_blob], &mut |blob, _| {
                        outside_read.push(blob.to_owned())
                    })
                    .is_err();
                let diff = source.changed_against_worktree(&tip.tree, &at)?;
                let corner_read = source
                    .read_worktree(&at, &["src/corner.rs"], &mut |_, _| {})
                    .is_ok();
                Ok(Answers {
                    paths: listing.into_iter().map(|e| e.path).collect(),
                    blobs,
                    read,
                    outside_refused,
                    outside_read,
                    diff,
                    corner_read,
                })
            };
            let _ = done.send(run());
        });
        outcome
            .recv_timeout(Duration::from_secs(10))
            .expect("the listing, the read and the diff return; a corner blocked them")
            .expect("a tree holding a corner lists, reads and diffs")
    }

    /// A directory with no `.git` lists the files its walk visits, path-sorted byte-wise: no
    /// dot-named path but the workflow definition, nothing its `.gitignore` names and no
    /// symlink. The listing is of the worktree asked about, whatever the source's own root.
    #[test]
    fn a_directory_lists_the_files_its_walk_visits_in_path_order() {
        struct Row {
            name: &'static str,
            /// Whether the source sits over an empty directory rather than the one listed.
            source_elsewhere: bool,
            /// Files planted beside the directory every row holds.
            extra: &'static [&'static str],
            listed: &'static [&'static str],
        }
        let rows = [
            Row {
                name: "a source over the directory",
                source_elsewhere: false,
                extra: &[],
                listed: &[".rigger/workflow.yml", "notes.txt", "src/a.rs"],
            },
            Row {
                name: "a source over another directory",
                source_elsewhere: true,
                extra: &[],
                listed: &[".rigger/workflow.yml", "notes.txt", "src/a.rs"],
            },
            Row {
                name: "a file the walk visits after a directory it sorts before",
                source_elsewhere: false,
                extra: &["src.rs"],
                listed: &[".rigger/workflow.yml", "notes.txt", "src.rs", "src/a.rs"],
            },
        ];
        for row in rows {
            let root = tempfile::tempdir().expect("tempdir");
            let files = [
                "src/a.rs",
                "notes.txt",
                ".rigger/workflow.yml",
                ".github/workflows/ci.yml",
                ".env",
                "out/x",
            ];
            for file in files.iter().chain(row.extra) {
                let path = root.path().join(file);
                std::fs::create_dir_all(path.parent().expect("a file sits in a directory"))
                    .expect("create the file's directory");
                std::fs::write(&path, file.as_bytes()).expect("write the file");
            }
            std::fs::write(root.path().join(".gitignore"), b"out/\n").expect("write .gitignore");
            symlink(root.path().join("notes.txt"), root.path().join("link.txt"))
                .expect("link to notes.txt");
            let elsewhere = tempfile::tempdir().expect("tempdir");
            let source = DirTreeSource::new(if row.source_elsewhere {
                elsewhere.path()
            } else {
                root.path()
            });
            assert_eq!(
                source.text_files(root.path()),
                Ok(row.listed.iter().map(|p| (*p).to_owned()).collect()),
                "{}",
                row.name
            );
        }
    }

    /// However often the directory changes between heads, the source holds the listing of the
    /// last head only.
    #[test]
    fn the_source_holds_the_last_heads_listing_only() {
        let root = tree_with_one_file();
        let source = DirTreeSource::new(root.path());
        let mut tree = String::new();
        for round in 0..3 {
            std::fs::write(
                root.path().join("src/lib.rs"),
                format!("fn f{round}() {{}}\n"),
            )
            .expect("rewrite lib.rs");
            tree = source.head().expect("head").tree;
        }
        let held: Vec<String> = source.listings.lock().unwrap().keys().cloned().collect();
        assert_eq!(held, [tree]);
    }

    #[test]
    fn a_gitignored_workflow_definition_is_left_out_of_the_listing_like_any_ignored_file() {
        let root = tree_with_one_file();
        std::fs::write(root.path().join(".rigger/workflow.yml"), b"stages: []\n")
            .expect("write the workflow definition");
        std::fs::write(root.path().join(".gitignore"), b".rigger/\n").expect("write .gitignore");
        let got = answers(root.path(), content_id(OUTSIDE));
        assert_eq!(got.paths, ["src/lib.rs"]);
    }

    #[test]
    fn each_walk_corner_is_kept_out_of_the_listing_and_the_read_and_diffs_as_its_row_says() {
        /// A corner planted at `src/corner.rs` and at the always-in-scope workflow path.
        struct Corner {
            name: &'static str,
            /// Plants the corner at `file`, given a regular file outside the root; answers
            /// whether it took for this user (root reads a file whatever its bits).
            plant: fn(&Path, &Path) -> bool,
            /// The paths the worktree diff names untracked when the corner took.
            untracked: &'static [&'static str],
        }
        let corners = [
            Corner {
                name: "a file symlink pointing outside the root",
                plant: |file, outside| {
                    symlink(outside, file).expect("link the corner outside the root");
                    true
                },
                untracked: &[],
            },
            Corner {
                name: "a FIFO",
                plant: |file, _| {
                    mkfifo(file);
                    true
                },
                untracked: &[],
            },
            Corner {
                name: "an unreadable file: differing, since its content is unknown",
                plant: |file, _| {
                    std::fs::write(file, b"locked\n").expect("write the locked file");
                    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000))
                        .expect("strip the file's permission bits");
                    std::fs::read(file).is_err()
                },
                untracked: &[".rigger/workflow.yml", "src/corner.rs"],
            },
        ];
        for corner in corners {
            let outside = tempfile::tempdir().expect("tempdir");
            let secret = outside.path().join("secret.rs");
            std::fs::write(&secret, OUTSIDE).expect("write the outside file");
            let root = tree_with_one_file();
            let mut took = true;
            for file in ["src/corner.rs", ".rigger/workflow.yml"] {
                took &= (corner.plant)(&root.path().join(file), &secret);
            }

            let got = answers(root.path(), content_id(OUTSIDE));
            // A corner that did not take is a plain file, listed and unchanged like any other.
            let (listed, untracked): (&[&str], &[&str]) = if took {
                (&["src/lib.rs"], corner.untracked)
            } else {
                (
                    &[".rigger/workflow.yml", "src/corner.rs", "src/lib.rs"],
                    &[],
                )
            };
            assert_eq!(got.paths, listed, "{}: listing", corner.name);
            assert_eq!(
                got.read, got.blobs,
                "{}: every listed blob is read",
                corner.name
            );
            assert!(
                got.outside_refused && got.outside_read.is_empty(),
                "{}: no byte outside the root is read: {:?}",
                corner.name,
                got.outside_read
            );
            assert_eq!(
                got.diff,
                WorktreeDiff {
                    untracked: untracked.iter().map(|p| (*p).to_owned()).collect(),
                    ..WorktreeDiff::default()
                },
                "{}: worktree diff",
                corner.name
            );
            assert_eq!(
                got.corner_read, !took,
                "{}: a worktree read gives a regular file's bytes and refuses the corner",
                corner.name
            );
        }
    }
}
