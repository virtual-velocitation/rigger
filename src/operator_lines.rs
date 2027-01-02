//! Lines `rigger reset`, `rigger setup`, `rigger emit`, `rigger run`, `rigger say`, `rigger
//! resume-unit` and `rigger status` print to an operator that a test must name: each has its one home
//! here, and the binary prints it from here. None is a
//! prompt text, so none is in a [`crate::prompt_surface`] registry. Pure over plain values, so the
//! core lane ships it.

use crate::eventstore::Position;
use std::fmt::Display;

/// What `rigger setup` prints before it rebuilds a `graph.db` that owes its rebuild for `causes`.
pub fn rebuild_line(causes: &[&str]) -> String {
    format!(
        "rebuilding graph.db from the event log: {}, so the log's live selection is refolded \
         once",
        causes.join(", and ")
    )
}

/// What `rigger setup` prints once its rebuild is in place.
pub const REBUILT_LINE: &str = "rebuilt graph.db from the event log";

/// The progress line `rigger setup` prints when its rebuild has folded `folded` events, the last
/// through position `through` of a log headed at `head`, `percent` of the way.
pub fn rebuild_progress(folded: usize, through: Position, head: Position, percent: u64) -> String {
    format!("rebuilt {folded} events, through position {through} of {head} ({percent}%)")
}

/// What a run-closure prune removed, in the one set of words both of its reports use: `rigger
/// reset --runs` for its prune of the live graph, and `rigger setup` for the prune its rebuild
/// makes of the rebuilt one (spec 101).
pub fn pruned_line(nodes: usize, superseded_edges: usize) -> String {
    format!("pruned {nodes} dead-run node(s) and reclaimed {superseded_edges} superseded edge(s)")
}

/// What `rigger setup` prints once it has pruned the graph it rebuilt ([`pruned_line`]).
pub fn pruned_from_the_rebuilt_graph(nodes: usize, superseded_edges: usize) -> String {
    format!(
        "{} from the rebuilt graph",
        pruned_line(nodes, superseded_edges)
    )
}

/// The line `rigger setup` prints once its catch-up of `graph.db` reached the log's head with `n`
/// positions recorded by its calls (spec 124, CATCH-UP LINES).
pub fn caught_up_line(n: usize) -> String {
    format!("caught graph.db up with the event log: folded {n} event(s) it missed")
}

/// The line `rigger setup` prints, exiting zero, when another writer stopped its catch-up at the
/// position `at` its last call read from (spec 124, CATCH-UP LINES).
pub fn catch_up_skipped_line(at: Position) -> String {
    catch_up_stopped(
        at,
        "another writer holds the write lock or advanced the cursor past this call's \
         read - the next fold through the folding store or the next rigger setup \
         continues it",
    )
}

/// The line `rigger setup` fails with when its catch-up stopped at the position `at` its last call
/// read, or would read, its page from, on `error` (spec 124, CATCH-UP LINES).
pub fn catch_up_failed_line(at: Position, error: impl Display) -> String {
    catch_up_stopped(
        at,
        &format!("{error} - rerun rigger setup once the cause is fixed"),
    )
}

/// The line `rigger setup` says its catch-up of `graph.db` stopped with, at the position `at` its
/// last call read, or would read, its page from, for the reason `why` (spec 124, CATCH-UP LINES).
fn catch_up_stopped(at: Position, why: &str) -> String {
    format!("graph.db catch-up stopped at position {at}: {why}")
}

/// What `rigger setup` prints, exiting zero, when the transaction that seeds the `graph.db` cursor
/// meets another writer's lock past the busy timeout (spec 124, CATCH-UP LINES).
pub const SEEDING_SKIPPED_LINE: &str = "graph.db catch-up was not started: another writer holds \
     the write lock - the next rigger setup starts it";

/// What a reset, opening with `label`, prints when the log's file held no free page.
pub fn log_left_as_it_stands_line(label: &str) -> String {
    format!(
        "{label}: the log file holds no reclaimable free page, so it was left as it stands \
         rather than rewritten to reclaim nothing"
    )
}

/// How `rigger reset --onto` is given.
pub const ONTO_USAGE: &str = "rigger reset --onto <connection string>";

/// How `rigger say` is given.
pub const SAY_USAGE: &str = "rigger say [--json] [--ask | --answers <id>] [--about <label>]... \
                             \"<text>\" | rigger say [--json] --owner [<time>] [--answers <question>] | \
                             rigger say --read [--json]";

/// Why `rigger say --owner` refuses `given`, which stands beside it.
pub fn owner_takes(given: &str) -> String {
    format!(
        "--owner takes a time of day, HH:MM or HH:MM:SS, or nothing, --answers with the id of a \
         question, and no words: its words are the line a person typed, not {given:?}"
    )
}

/// Why `rigger say --owner` refuses `--answers` with no id, or given twice (spec 241).
pub const ANSWERS_ONE_QUESTION: &str = "--answers beside --owner takes the id of one question";

/// Why a line of the owner's is not passed on as the answer to `id`, which no question has (spec 241).
pub fn answers_no_question(id: &str) -> String {
    format!(
        "say: no question on the project's record has the id {id:?}, so nothing was sent; `rigger \
         owed` lists each question still open with its id"
    )
}

/// Why a line of the owner's, typed at `typed`, is not passed on as the answer to the question `id`, which
/// was raised after that, at `raised` (spec 241).
pub fn answers_a_later_question(id: &str, typed: &str, raised: &str) -> String {
    format!(
        "say: the line was typed at {typed}, before the question {id:?} was raised, at {raised}, so \
         it answers nothing and nothing was sent; the owner's answer is a line he typed since"
    )
}

/// What every command that meets the file of a record that moved onto `server` says of it: the
/// refusal of an append there (`Store::moved_onto`), and what a command says that refuses or
/// answers before it.
pub fn moved_away(server: &str) -> String {
    format!(
        "this local record has moved onto {server} and takes no more records: run `{ONTO_USAGE}` in \
         this clone, naming that server, to record there"
    )
}

/// The line `rigger reset --runs` prints for closing unit `unit` of run `run_id`, whose branch tip
/// `tip` is landed on the run's item `item`, before whatever it adds about the fold.
pub fn closed_unit_line(unit: &str, run_id: &str, tip: &str, item: &str) -> String {
    format!(
        "reset --runs: closed unit {unit:?} of run {run_id}: no driver of this clone is alive \
         and its branch tip {tip} is landed on {item}, so its UnitIntegrated is recorded \
         (by operator)"
    )
}

/// The whole line the reap gives when it deletes `item` at its judged `tip`.
pub fn item_deleted_line(item: &str, tip: &str) -> String {
    format!(
        "deleted the item {item} at {tip}; its tree, if it had one, went with any file \
         git ignores in it; git branch {item} {tip} restores it until git prunes the \
         commit, and the next reset deletes a restored item again while its run reads landed"
    )
}

/// The whole line the reap gives when it keeps `item`, saying `why`.
pub fn item_kept_line(item: &str, why: &str) -> String {
    format!("kept the item {item}: {why}")
}

/// The reason the live-writer probe names while a `rigger run` holds `.rigger/step.lock`.
pub const STEP_LOCK_REASON: &str =
    "a `rigger run` is running right now (it holds .rigger/step.lock)";

/// The refusal of `command` to begin a new run on the spec it names `named`, for the reason `why`.
pub fn new_run_refusal(command: &str, named: &str, why: &str) -> String {
    format!("{command}: refusing to begin a new run on {named}: {why}")
}

/// What `rigger emit` prints for the `typ` record it appended at `position`, closing with `fold`,
/// what it says of the fold.
pub fn emitted_line(typ: &str, position: Position, fold: &str) -> String {
    format!("emitted {typ} (position {position}){fold}")
}

/// What `rigger status` says under `needs you:` where nothing does.
pub const NOTHING_NEEDS_YOU: &str =
    "Nothing needs a human right now. Walk away - you will be tapped.";

/// The command that sets a run going whose dead driver left its record: read by a person from the
/// project's main checkout, it relaunches that driver.
pub const STATUS_SETS_IT_GOING: &str = "rigger status";

/// What `rigger status` says above the matters of its run that are not the owner's yet (spec 322).
pub const NOT_YOURS_YET: &str = "stopped or waiting, and not yours yet:";

/// What says that a start by hand of the run of the spec at `spec_path`, of none for an empty one, sets
/// it going.
pub fn a_start_sets_it_going(spec_path: &str) -> String {
    format!("`{}` sets it going", start_by_hand(spec_path))
}

/// The start by hand of the run of the spec at `spec_path`, of none for an empty one.
pub fn start_by_hand(spec_path: &str) -> String {
    format!("rigger run {spec_path}").trim_end().to_string()
}
