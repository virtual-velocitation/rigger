//! Item fixtures (specs 163 and 164): the directory an item's tree lies in, the run `rigger reset
//! --runs` judges an item by, the line its close gives for a unit landed on one, and the lines it
//! gives when it deletes one and when it keeps one.

use std::path::{Path, PathBuf};

use super::ev;
use rigger::eventstore::Event;

/// The directory a start at the desk `root` drives `item` in under its scratch root `scratch`:
/// the tree [`rigger::spawn::item_tree_name`] names for the desk's physical path.
pub fn item_tree(root: &Path, scratch: &Path, item: &str) -> PathBuf {
    scratch.join(rigger::spawn::item_tree_name(&super::physical(root), item))
}

/// Run `run` of the spec at `spec` (empty for a spec-less run), started on `base` as the
/// conductor mints it (no base recorded when `base` is empty), with its one unit `u1` started,
/// and integrated when `done`: the run a reset judges the spec's item by.
pub fn item_run(run: &str, spec: &str, base: &str, done: bool) -> Vec<Event> {
    let start = rigger::run::RunStarted {
        run: run.to_string(),
        spec: spec.to_string(),
        base: base.to_string(),
        ..Default::default()
    };
    let unit = [
        (
            rigger::ledger::TYPE_UNIT_STARTED,
            r#"{"id":"u1","agent":"worker"}"#,
        ),
        (
            rigger::ledger::TYPE_UNIT_INTEGRATED,
            r#"{"id":"u1","commit":"abc"}"#,
        ),
    ];
    std::iter::once(start.to_event().unwrap())
        .chain(
            unit[..1 + usize::from(done)]
                .iter()
                .map(|(t, body)| ev(t, body)),
        )
        .collect()
}

/// The line `rigger reset --runs` prints for closing unit `unit` of run `r1`, whose branch tip
/// `tip` is landed on the run's item `item`, before whatever it adds about the fold.
pub fn closed_unit_line(unit: &str, tip: &str, item: &str) -> String {
    format!(
        "reset --runs: closed unit {unit:?} of run r1: no driver is alive and its branch tip {tip} \
         is landed on {item}, so its UnitIntegrated is recorded (by operator)"
    )
}

/// The whole line the reap gives when it deletes `item` at its judged `tip`.
pub fn item_deleted_line(item: &str, tip: &str) -> String {
    format!(
        "deleted the item {item} at {tip}; its tree, if it had one, went with any file git \
         ignores in it; git branch {item} {tip} restores it until git prunes the commit, and the \
         next reset deletes a restored item again while its run reads done on that base"
    )
}

/// The whole line the reap gives when it keeps `item`, saying `why`.
pub fn item_kept_line(item: &str, why: &str) -> String {
    format!("kept the item {item}: {why}")
}
