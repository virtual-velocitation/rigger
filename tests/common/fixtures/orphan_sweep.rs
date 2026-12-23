//! Orphan-sweep fixtures: the lines the run-start orphan sweep gives the operator.

use std::path::Path;

/// The whole line the orphan sweep gives when it keeps `tree`, a `rigger-wt-` tree git has on the
/// item branch `rigger/item/x`.
pub fn kept_item_tree_line(tree: &Path) -> String {
    format!(
        "rigger run: orphan sweep: kept {tree:?} - git has the item rigger/item/x checked out there"
    )
}

/// The whole line the orphan sweep gives when it keeps the unit branch `branch`, saying `why`.
pub fn kept_branch_line(branch: &str, why: &str) -> String {
    format!("rigger run: orphan sweep: kept branch {branch} - {why}")
}

/// Why the orphan sweep keeps a unit branch no unit start in the run log records.
pub const NO_UNIT_START_RECORDS_IT: &str =
    "no unit start in the run log records it, so whose it is cannot be read";
