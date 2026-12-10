//! A directory's text listing, read from outside its crate: `DirTreeSource::text_files` over a
//! directory in no git repository, as the composition root opens one when no repository encloses
//! the tree, set beside the listing the same source's head holds.

use crate::common;
use common::fixtures::{
    assert_outside_any_repository, plant_listing_corners, LISTING_CORNERS_VISITED,
};
use common::witness::make_fifo;
use rigger_domain::code_view::TreeSource;
use rigger_store::code::DirTreeSource;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// GIVEN a directory in no git repository holding the listing corners and, per row, nothing
/// more, a FIFO, or a file with no permission bits, WHEN its text listing and its head's
/// listing are read, THEN the text listing names exactly the files the walk visits: the corners'
/// three, never the FIFO, and the file with no bits too, which the head's listing leaves out
/// because it has no bytes to hash (a user who reads it anyway, as root does, finds it in both).
#[test]
fn a_directory_lists_its_heads_files_and_those_the_walk_could_not_read() {
    struct Row {
        name: &'static str,
        /// Plants the row's file under the directory; answers whether a read of it fails.
        plant: fn(&Path) -> bool,
        /// The text listing, then the head's listing when the planted file reads and when not.
        text: &'static [&'static str],
        head_read: &'static [&'static str],
        head_unread: &'static [&'static str],
    }
    /// The corners' files and the one with no permission bits.
    const WITH_LOCKED: &[&str] = &[
        ".rigger/workflow.yml",
        "notes.txt",
        "src/a.rs",
        "src/locked.rs",
    ];
    let rows = [
        Row {
            name: "the corners alone",
            plant: |_| false,
            text: LISTING_CORNERS_VISITED,
            head_read: LISTING_CORNERS_VISITED,
            head_unread: LISTING_CORNERS_VISITED,
        },
        Row {
            name: "a FIFO, which the walk passes over",
            plant: |dir| {
                make_fifo(&dir.join("src/pipe"));
                false
            },
            text: LISTING_CORNERS_VISITED,
            head_read: LISTING_CORNERS_VISITED,
            head_unread: LISTING_CORNERS_VISITED,
        },
        Row {
            name: "a file with no permission bits, which the walk visits",
            plant: |dir| {
                let file = dir.join("src/locked.rs");
                std::fs::write(&file, b"locked\n").expect("write the locked file");
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000))
                    .expect("strip the file's permission bits");
                std::fs::read(&file).is_err()
            },
            text: WITH_LOCKED,
            head_read: WITH_LOCKED,
            head_unread: LISTING_CORNERS_VISITED,
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        assert_outside_any_repository(dir.path());
        plant_listing_corners(dir.path(), &[]);
        let unread = (row.plant)(dir.path());
        let source = DirTreeSource::new(dir.path());
        let tree = source.head().expect("a directory has a head").tree;
        let head: Vec<String> = source
            .list(&tree)
            .expect("the head's tree lists")
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        let owned = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        let expected_head = if unread {
            row.head_unread
        } else {
            row.head_read
        };
        assert_eq!(
            (source.text_files(dir.path()), head),
            (Ok(owned(row.text)), owned(expected_head)),
            "{}",
            row.name
        );
    }
}
