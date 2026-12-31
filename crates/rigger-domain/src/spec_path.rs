//! The one reading of a spec's path: its place in the project ([`normalize_spec_path`]), the name two
//! spellings of one path share ([`spec_name`]) and whether two paths name one spec
//! ([`is_one_spec`]). Pure, and compiled in the `core` lane.

use std::path::{Component, Path};

/// `path`'s components resolved lexically: `.` dropped, `..` popping its parent, `None` when a
/// `..` climbs above the start. No filesystem access.
fn lexical_parts(path: &Path) -> Option<Vec<String>> {
    let mut parts: Vec<String> = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    Some(parts)
}

/// A spec path made relative to `root`, lexically (no filesystem access, so a symlinked absolute
/// spelling reads as outside): `.` components dropped, `..` resolved, an absolute path stripped
/// of `root` component by component, the rest joined with `/`. `None` is the outside verdict: an
/// absolute path not under `root`, or a `..` that climbs above it.
pub fn normalize_spec_path(root: &Path, path: &str) -> Option<String> {
    let path = Path::new(path);
    let parts = lexical_parts(path)?;
    let relative = if path.is_absolute() {
        parts
            .strip_prefix(lexical_parts(root)?.as_slice())?
            .to_vec()
    } else {
        parts
    };
    Some(relative.join("/"))
}

/// The name of the spec at `path`: its place in the project at `root` ([`normalize_spec_path`]),
/// or, for one outside the project, `path` as it was given. A question names its spec by it, and
/// two paths name one spec when their names are equal.
pub fn spec_name(root: &Path, path: &str) -> String {
    normalize_spec_path(root, path).unwrap_or_else(|| path.to_string())
}

/// Whether the paths `one` and `other` name one spec of the project at `root` ([`spec_name`]),
/// however each is written.
pub(crate) fn is_one_spec(one: &str, other: &str, root: &Path) -> bool {
    spec_name(root, one) == spec_name(root, other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spec_path_is_made_repo_relative_lexically_and_refused_outside_the_root() {
        let root = Path::new("/work/repo");
        let norm = |p: &str| normalize_spec_path(root, p);
        assert_eq!(norm("specs/a.md").as_deref(), Some("specs/a.md"));
        assert_eq!(norm("./specs/./a.md").as_deref(), Some("specs/a.md"));
        assert_eq!(norm("/work/repo/specs/a.md").as_deref(), Some("specs/a.md"));
        assert_eq!(
            norm("/work/repo/specs/../docs/a.md").as_deref(),
            Some("docs/a.md")
        );
        assert_eq!(norm("specs/../a.md").as_deref(), Some("a.md"));
        for outside in [
            "/work/other/a.md",
            "/work/repository/a.md",
            "/work/repo/../a.md",
            "../repo/specs/a.md",
            "specs/../../a.md",
            "/../../a.md",
        ] {
            assert_eq!(norm(outside), None, "{outside:?} is outside {root:?}");
        }
    }
}
