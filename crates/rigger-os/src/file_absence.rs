//! Whether a failed read means that no file stands at the path.

/// Whether the failed read `e` found no file at the path: nothing there, or a path component
/// that is no directory. The one test for "an operator's copy that is not there is no copy",
/// read wherever a project's own file shadows a shipped default, and where a tree's uncommitted
/// files are listed, for a path no file stands at.
pub fn is_absent(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}
