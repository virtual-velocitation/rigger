//! Item fixtures (specs 163, 164 and 169): the directory an item's tree lies in, the run `rigger
//! reset --runs` judges an item by, the line its close gives for a unit landed on one, the lines
//! it gives when it deletes one and when it keeps one, the lines it gives for a `rigger-item-`
//! directory no item names, and what it and a run's start call a leftover review tree (spec 312).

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
    started_run(start, done.then_some("abc"))
}

/// The done run `r1` of the spec at `specs/x.md` on the base `base`, whose item was at the commit
/// `base_tip` when it started (none recorded when empty) and whose one unit `u1` landed as
/// `commit`: the run status and the dash offer for a pull request.
pub fn landed_run(base: &str, base_tip: &str, commit: &str) -> Vec<Event> {
    let start = rigger::run::RunStarted {
        run: "r1".to_string(),
        spec: "specs/x.md".to_string(),
        base: base.to_string(),
        base_tip: base_tip.to_string(),
        ..Default::default()
    };
    started_run(start, Some(commit))
}

/// The run `start` begins, with its one unit `u1` started, and integrated as `landed` when it
/// names a commit.
fn started_run(start: rigger::run::RunStarted, landed: Option<&str>) -> Vec<Event> {
    let integrated = landed.map(|commit| {
        ev(
            rigger::ledger::TYPE_UNIT_INTEGRATED,
            &format!(r#"{{"id":"u1","commit":"{commit}"}}"#),
        )
    });
    [
        start.to_event().unwrap(),
        ev(
            rigger::ledger::TYPE_UNIT_STARTED,
            r#"{"id":"u1","agent":"worker"}"#,
        ),
    ]
    .into_iter()
    .chain(integrated)
    .collect()
}

/// The line `rigger reset --runs` prints for closing unit `unit` of run `r1`, whose branch tip
/// `tip` is landed on the run's item `item`, before whatever it adds about the fold.
pub fn closed_unit_line(unit: &str, tip: &str, item: &str) -> String {
    format!(
        "reset --runs: closed unit {unit:?} of run r1: no driver of this clone is alive and its \
         branch tip {tip} is landed on {item}, so its UnitIntegrated is recorded (by operator)"
    )
}

/// The whole line the reap gives when it deletes `item` at its judged `tip`.
pub fn item_deleted_line(item: &str, tip: &str) -> String {
    format!(
        "deleted the item {item} at {tip}; its tree, if it had one, went with any file git \
         ignores in it; git branch {item} {tip} restores it until git prunes the commit, and the \
         next reset deletes a restored item again while its run reads landed"
    )
}

/// The record a person makes by hand that the run `run` landed on `base`.
pub fn landed_by_hand(run: &str, base: &str) -> Event {
    let landed = serde_json::json!({"run": run, "base": base, "commit": "abc"});
    super::ev_value(
        rigger::contextgraph::TYPE_DECISION_MADE,
        serde_json::json!({"id": "by-hand", "summary": "merged", "landed": landed}),
    )
}

/// Why the reap keeps an item that gained a commit once the landing of its run `r1` was on record.
pub const HOLDS_LATER_COMMITS: &str =
    "it holds commits made after the landing of run r1 was recorded";

/// Why an item is kept where no commit its base `base` gained after the item's tip is the item (spec
/// 317).
pub fn no_commit_is_the_item(base: &str) -> String {
    format!("no commit of the base {base} made after its tip is the item")
}

/// The whole line the reap gives when it keeps `item`, saying `why`.
pub fn item_kept_line(item: &str, why: &str) -> String {
    format!("kept the item {item}: {why}")
}

/// What the reap says git reports at a `rigger-item-` directory this repository's git lists a
/// tree at, before any mark git gives it.
pub const GIT_LISTS_A_TREE: &str = "git lists a tree of this repository there";

/// What the reap says git reports at a `rigger-item-` directory this repository's git lists no
/// tree at.
pub const GIT_LISTS_NO_TREE: &str = "git lists no tree of this repository there";

/// The whole line the reap gives for the `rigger-item-` directory `dir` no item names when it
/// leaves it, `state` being what git reports there.
pub fn unnamed_dir_kept_line(dir: &str, state: &str) -> String {
    format!("{dir}: no item names it; {state}; rigger leaves it for the operator to judge")
}

/// The whole line the reap gives when it removes the empty `rigger-item-` directory `dir` no
/// item names.
pub fn unnamed_dir_removed_line(dir: &str) -> String {
    format!(
        "{dir}: no item names it; {GIT_LISTS_NO_TREE} and it held no .git and no file; it is \
         removed"
    )
}

/// What `rigger reset --runs` and the start of `rigger run` call the leftover review tree `dir`
/// whose branch `branch` is at `tip`, in each line they say of it.
pub fn review_tree_named(dir: &str, branch: &str, tip: &str) -> String {
    format!("the review tree {dir} and its branch {branch} at {tip}")
}
