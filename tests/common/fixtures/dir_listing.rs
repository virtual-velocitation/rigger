//! THE DIRECTORY LISTING FIXTURE: a directory with no git whose files cover each rule a
//! directory's text listing applies, shared by the directory source's own test, the root suite
//! that reads its listing from outside its crate and the root suite that looks its files' lines up
//! through the shipped binary. It names no crate, so every lane compiles it; it links a file, so it
//! is mounted on Unix only.

use std::path::Path;

/// What a walk of a [`plant_listing_corners`] directory with no extra file visits, path-sorted
/// byte-wise.
pub const LISTING_CORNERS_VISITED: &[&str] = &[".rigger/workflow.yml", "notes.txt", "src/a.rs"];

/// The regular files [`plant_listing_corners`] plants beside its `.gitignore`, each holding its
/// own path.
pub const LISTING_CORNERS_PLANTED: &[&str] = &[
    "src/a.rs",
    "notes.txt",
    ".rigger/workflow.yml",
    ".github/workflows/ci.yml",
    ".env",
    "out/x",
];

/// Plants under `root` the [`LISTING_CORNERS_PLANTED`] files (`src/a.rs`, `notes.txt`,
/// `.rigger/workflow.yml`, `.github/workflows/ci.yml`, `.env`, `out/x`), a `.gitignore` naming
/// `out/`, `link.txt` (a symlink to `notes.txt`) and each `extra` file, every file holding its own
/// path: the walk visits no dot-named path but the workflow definition, nothing the `.gitignore`
/// names and no symlink.
pub fn plant_listing_corners(root: &Path, extra: &[&str]) {
    for file in LISTING_CORNERS_PLANTED.iter().chain(extra) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("a file sits in a directory"))
            .expect("create the file's directory");
        std::fs::write(&path, file.as_bytes()).expect("write the file");
    }
    std::fs::write(root.join(".gitignore"), b"out/\n").expect("write .gitignore");
    std::os::unix::fs::symlink(root.join("notes.txt"), root.join("link.txt"))
        .expect("link to notes.txt");
}

/// Writes `file` with no permission bits; answers whether a read of it fails, which it does not
/// for a user who reads a file whatever its bits, as root does.
pub fn plant_unreadable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(file, b"locked\n").expect("write the locked file");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000))
        .expect("strip the file's permission bits");
    std::fs::read(file).is_err()
}
