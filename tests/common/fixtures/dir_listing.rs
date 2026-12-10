//! THE DIRECTORY LISTING FIXTURE: a directory with no git whose files cover each rule a
//! directory's text listing applies, shared by the directory source's own test and the root
//! suite that reads its listing from outside its crate, and the plant beneath it, shared with the
//! scoped walk's tests. It names no crate, so every lane compiles it; the corners it links and
//! the file it strips of permission bits are Unix's, so those items are compiled on Unix only.

use std::path::Path;

/// What a walk of a [`plant_listing_corners`] directory with no extra file visits, path-sorted
/// byte-wise.
#[cfg(unix)]
pub const LISTING_CORNERS_VISITED: &[&str] = &[".rigger/workflow.yml", "notes.txt", "src/a.rs"];

/// Plants each of `files` under `root`, holding its own path, and, when `gitignore` is not empty,
/// a `.gitignore` holding it.
pub fn plant(root: &Path, files: &[&str], gitignore: &str) {
    for file in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("a file sits in a directory"))
            .expect("create the file's directory");
        std::fs::write(&path, file.as_bytes()).expect("write the file");
    }
    if !gitignore.is_empty() {
        std::fs::write(root.join(".gitignore"), gitignore).expect("write .gitignore");
    }
}

/// Plants under `root` `src/a.rs`, `notes.txt`, `.rigger/workflow.yml`,
/// `.github/workflows/ci.yml`, `.env`, a `.gitignore` naming `out/`, `out/x`, `link.txt` (a
/// symlink to `notes.txt`) and each `extra` file, every file holding its own path: the walk
/// visits no dot-named path but the workflow definition, nothing the `.gitignore` names and no
/// symlink.
#[cfg(unix)]
pub fn plant_listing_corners(root: &Path, extra: &[&str]) {
    let corners = [
        "src/a.rs",
        "notes.txt",
        ".rigger/workflow.yml",
        ".github/workflows/ci.yml",
        ".env",
        "out/x",
    ];
    let files: Vec<&str> = corners.iter().chain(extra).copied().collect();
    plant(root, &files, "out/\n");
    std::os::unix::fs::symlink(root.join("notes.txt"), root.join("link.txt"))
        .expect("link to notes.txt");
}

/// Writes `file` with no permission bits; answers whether a read of it fails, which it does not
/// for a user who reads a file whatever its bits, as root does.
#[cfg(unix)]
pub fn plant_unreadable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(file, b"locked\n").expect("write the locked file");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000))
        .expect("strip the file's permission bits");
    std::fs::read(file).is_err()
}
