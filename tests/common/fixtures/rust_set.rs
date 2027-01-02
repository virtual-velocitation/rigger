//! The repository's own Rust gate template set, read from its file. Mounted by the root package
//! alone, whose manifest directory is the repository root.

use std::path::Path;

/// The repository's `scaffold/rust/set.yml`, the Rust set `--template <repository root>` loads.
pub fn rust_set() -> yaml_serde::Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("scaffold/rust/set.yml");
    yaml_serde::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The persona the repository's Rust set carries under `implementer:`.
pub fn rust_set_implementer() -> String {
    rust_set()["implementer"]
        .as_str()
        .expect("the Rust set's implementer")
        .to_string()
}
