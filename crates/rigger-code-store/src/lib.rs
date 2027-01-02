//! rigger's owned stores: the binary [`format`](mod@format) every store file is written in, the [`code`]
//! store, which holds one immutable snapshot of the tree's facts per stamp, the [`published`]
//! read of a store file and the one scoped [`walk`] of a project's files.
//!
//! The crate depends only on `rigger-domain`, std, the `ignore` gitignore engine, `crc32fast`,
//! which checksums each store file, and `memmap2`, which maps a published file on the OSes that
//! map. It holds no language knowledge: extraction and grouping are passed in through the
//! domain's `Extract` and `Group` interfaces.

#[cfg(any(feature = "store", not(feature = "core")))]
pub mod code;
pub mod format;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod published;
pub mod sync_dir;
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod walk;

/// The directory listing fixture the directory source's and the scoped walk's tests share with
/// the root crate's tests, compiled here from the same file.
#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
#[path = "../../../tests/common/fixtures/dir_listing.rs"]
mod dir_listing_fixtures;
