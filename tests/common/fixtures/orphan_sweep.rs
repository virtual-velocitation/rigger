//! Orphan-sweep fixtures: the lines the run-start orphan sweep gives the operator.

use std::path::Path;

/// The whole line the orphan sweep gives when it keeps `tree`, a `rigger-wt-` tree git has on the
/// item branch `rigger/item/x`.
pub fn kept_item_tree_line(tree: &Path) -> String {
    format!(
        "rigger run: orphan sweep: kept {tree:?} - git has the item rigger/item/x checked out there"
    )
}
