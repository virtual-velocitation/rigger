//! The harness CLI and the single composition root: it constructs the concrete
//! adapters (event store, agent driver, grounder, projector) and injects them into
//! the conductor, which depends only on interfaces. `rigger run` executes the configured
//! workflow, spawning each agent as its own host CLI process - the event store
//! (`--eventstore sqlite|kurrentdb`) is selected by flag; `rigger graph` inspects
//! the context graph; `rigger init`/`setup` scaffold a project.

mod cli;

use cli::{
    check_point, cmd_canary, cmd_correct, cmd_critique, cmd_dash, cmd_docs, cmd_emit, cmd_gate,
    cmd_graph, cmd_grep_guard, cmd_ground, cmd_guard_write, cmd_hold, cmd_hook, cmd_init,
    cmd_instructions, cmd_listen, cmd_mcp, cmd_owed, cmd_peers, cmd_playbooks, cmd_prime,
    cmd_progress, cmd_release, cmd_replay, cmd_reset, cmd_result, cmd_resume_unit, cmd_run,
    cmd_say, cmd_setup, cmd_stats, cmd_status, cmd_validate, cmd_version, cmd_watch,
    relaunch_a_dead_driver, CheckPoint, Site,
};

// Spec 74, criterion 2: the SAME derivation seam `build.rs` embeds at compile time
// (`build/gitsemver.rs`, already `#[path]`-included into `build.rs` and the two
// derivation-seam test binaries - see that file's own module doc comment: "that is the
// ONE derivation seam ... never a parallel reimplementation of it") is included here a
// third time so `cmd_validate` can re-derive the CHECKOUT's current version for the
// behind-the-tree comparison. This is a live, runtime invocation of `go-gitsemver` (and
// git) - but only from `validate`'s comparison path, never from `rigger version`'s own
// self-report, which stays the compile-time-only `GITSEMVER_VERSION` const below. The
// Global constraint ("version values are computed at COMPILE time only - no runtime git
// or tool invocation") reads narrowly, scoped to that self-report: a runtime tool/git call
// from `validate` for comparison purposes is in bounds.
#[path = "../build/gitsemver.rs"]
#[allow(dead_code)]
mod gitsemver;
#[cfg(test)]
#[allow(dead_code, unused_imports)]
#[path = "../tests/common/fixtures/prompt_surface.rs"]
mod prompt_surface_fixtures;
#[cfg(test)]
#[path = "../tests/common/fixtures/mod.rs"]
mod test_support;

/// The canonical command surface, in dispatch order. This is the SINGLE list of
/// subcommand names: the runtime reads it (the unknown-command help below names the
/// known commands from it) and `rigger docs` reads it so the generated discipline's
/// command list is code-derived, not hand-copied. Keep it in step with the `main`
/// dispatch match below. `docs_context` and the `commands_registry_agrees_with_dispatch` test guard
/// it against drift.
const SUBCOMMANDS: &[&str] = &[
    "run",
    "resume-unit",
    "hold",
    "release",
    "graph",
    "stats",
    "canary",
    "playbooks",
    "replay",
    "status",
    "dash",
    "watch",
    "ground",
    "emit",
    "gate",
    "progress",
    "result",
    "peers",
    "owed",
    "say",
    "listen",
    "correct",
    "reset",
    "critique",
    "validate",
    "init",
    "setup",
    "docs",
    "prime",
    "instructions",
    "mcp",
    "grep-guard",
    "guard-write",
    "hook",
    "version",
    "help",
];

/// The subcommands whose arguments are not their own flags, so a `-h` or `--help` among them is
/// one of those arguments, handed over like any other, never a request for help:
/// - `emit`, `result` and `progress` take a payload recorded as given: an event's type and JSON
///   body, an agent's output or failure text, an activity line.
/// - `ground` takes a free-text query, and `--help` is a fair thing to look up.
/// - `mcp`, `grep-guard`, `guard-write` and `hook` are launched by the host, from the argv its
///   server or hook registration composes, and the host reads their answer. `guard-write` fails
///   closed, so an argument it does not know must deny with its blocking exit code, never exit 0.
const HELP_PASSES_THROUGH: &[&str] = &[
    "emit",
    "result",
    "progress",
    "ground",
    "mcp",
    "grep-guard",
    "guard-write",
    "hook",
];

/// A reader that goes away early (`rigger prime | head -1`) closes stdout under the command
/// still writing to it, and `println!` panics on the broken pipe. That is not a failure of the
/// command: the reader has everything it asked for. So, for every command at once, a panic that
/// is std's report of a failed stdout write on a broken pipe ends the process quietly with
/// status 0; every other panic keeps the default report.
fn exit_quietly_when_stdout_closes() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or_default();
        if is_closed_stdout_report(payload) {
            std::process::exit(0);
        }
        report(info);
    }));
}

/// Whether a panic `message` is std's report of a stdout write that failed on a broken pipe
/// (`failed printing to stdout: Broken pipe (os error 32)`).
fn is_closed_stdout_report(message: &str) -> bool {
    message.starts_with("failed printing to stdout")
        && message
            .to_ascii_lowercase()
            .contains(&std::io::ErrorKind::BrokenPipe.to_string())
}

fn main() {
    rigger::child_tree::serve_keeper_if_asked();
    exit_quietly_when_stdout_closes();
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        usage();
        std::process::exit(2);
    }
    if let Some(code) = answer_help(&args[1], &args[2..]) {
        std::process::exit(code);
    }
    // A RUN SURVIVES ITS DRIVER: the few checking verbs relaunch the project's run whose driver
    // died, before the verb, since a verb may end the process itself, or after the verbs whose
    // effect the relaunch must see; every other verb checks nothing here, an answer `emit` records
    // bringing its run back itself, and a verb asked for its help (answered above) runs no verb, so
    // it checks nothing either.
    let verb = args[1].as_str();
    let check = check_point(&args[1..]);
    if check == CheckPoint::Before {
        let site = Site::here();
        relaunch_a_dead_driver(&site, false);
        site.lend_discovery();
    }
    let result = match args[1].as_str() {
        "run" => cmd_run(&args[2..]),
        "resume-unit" => cmd_resume_unit(&args[2..]),
        "hold" => cmd_hold(&args[2..]),
        "release" => cmd_release(&args[2..]),
        "graph" => cmd_graph(&args[2..]),
        "stats" => cmd_stats(&args[2..]),
        "canary" => cmd_canary(&args[2..]),
        "playbooks" => cmd_playbooks(&args[2..]),
        "replay" => cmd_replay(&args[2..]),
        "status" => cmd_status(&args[2..]),
        "dash" => cmd_dash(&args[2..]),
        "watch" => cmd_watch(&args[2..]),
        "ground" => cmd_ground(&args[2..]),
        "emit" => cmd_emit(&args[2..]),
        "gate" => cmd_gate(&args[2..]),
        "progress" => cmd_progress(&args[2..]),
        "result" => cmd_result(&args[2..]),
        "peers" => cmd_peers(&args[2..]),
        "owed" => cmd_owed(),
        "say" => cmd_say(&args[2..]),
        "listen" => cmd_listen(&args[2..]),
        "correct" => cmd_correct(&args[2..]),
        "reset" => cmd_reset(&args[2..]),
        "critique" => cmd_critique(&args[2..]),
        "validate" => cmd_validate(&args[2..]),
        "init" => cmd_init(&args[2..]),
        "setup" => cmd_setup(&args[2..]),
        "docs" => cmd_docs(&args[2..]),
        "prime" => cmd_prime(&args[2..]),
        "instructions" => cmd_instructions(&args[2..]),
        "mcp" => cmd_mcp(&args[2..]),
        "grep-guard" => cmd_grep_guard(&args[2..]),
        "guard-write" => cmd_guard_write(&args[2..]),
        "hook" => cmd_hook(&args[2..]),
        "version" | "--version" | "-V" => cmd_version(),
        "help" | "-h" | "--help" => {
            help(&args[2..]);
            Ok(())
        }
        other => {
            rigger::whole_line::say(format_args!("rigger: unknown command {other:?}"));
            rigger::whole_line::say(format_args!("known commands: {}", SUBCOMMANDS.join(", ")));
            usage();
            std::process::exit(2);
        }
    };

    let code = match result {
        Ok(()) => 0,
        Err(e) => {
            rigger::whole_line::say(format_args!("rigger: {e}"));
            1
        }
    };
    if check == CheckPoint::After {
        relaunch_a_dead_driver(&Site::here(), verb == "release");
    }

    std::process::exit(code);
}

/// The full `rigger --help` / bare-`rigger` text.
const USAGE_TEXT: &str =
    "rigger - a config-driven, event-sourced multi-agent dev-loop harness\n\n\
usage:\n  \
rigger run [spec] [opts]    run the workflow (opts below)\n  \
rigger resume-unit <unit>   give an escalated unit of the current run more attempts\n            \
[--attempts <n>]  (default 1) on its same branch: the next `rigger run`\n                              \
re-parks its implementer there. Refuses, recording\n                              \
nothing, when the unit is not escalated or its branch\n                              \
is gone; a speculation group re-enters on fresh lane\n                              \
worktrees, so its deleted branches are no refusal\n  \
rigger hold --reason <text> hold this clone's current run for the operator, the\n                              \
text its reason: no probe ends this hold; `rigger\n                              \
release`, a new run, or `rigger run` reaching done\n                              \
does. Refuses, recording nothing, when no run is live\n  \
rigger release              end the hold of this clone's current run, whichever\n                              \
writer declared it; with no hold open it records nothing\n                              \
and says so\n  \
rigger graph --lookup <term>... answer each term from the graph, your tree and its prose\n  \
rigger graph --around <id>  print the context subgraph around a node\n  \
rigger graph --show <entity> print an entity's definition site + line-numbered body\n                              \
(the text half of lookup; resolves a full id, a bare name or a path);\n                              \
of a file, also what it is for, who wrote that, who reviewed it\n                              \
and how many changes reached the file since, the owner's\n                              \
correction of that first where one stands\n  \
rigger graph build          advance the project's code store to the head, from a\n                              \
cold checkout or a live one (no run required)\n  \
rigger graph communities    print the code store's coupling communities, read-only\n                              \
[--resolution <r>]          (stored at the default r=1.0; any other r is computed)\n  \
rigger graph concepts       print the code store's intent-layer concepts, read-only\n                              \
[--resolution <r>]          (stored at the default r=1.0; any other r is computed)\n  \
rigger stats                print the operator metrics of this clone's own run:\n                              \
first-pass yield, per-gate remediation counts,\n                              \
escalation rate, and review approve/reject counts.\n                              \
--all reports every run on the record. --canary\n                              \
reports the latest canary run's judge-the-judges\n                              \
recall scorecard\n  \
rigger canary               run the review panel against the seeded-defect corpus\n            \
[--corpus <dir>]         (default ./canaries) and score per-tier catch rate,\n                              \
adjudicator correctness, and verdict stability under\n                              \
finding-order shuffle, into the project's canary stream\n                              \
(read back with `rigger stats --canary`)\n            \
[--jobs <n>]              caps the total concurrent review-panel spawns\n                              \
across sharded items and each item's lens fan-out\n                              \
together (default: the crate's default worker\n                              \
width, floored at 2)\n            \
[--model <tier>=<id>]    pins a tier's (lens/adversary/adjudicator)\n                              \
model for this run only, repeatable; the scorecard\n                              \
header prints its resolved id\n  \
rigger playbooks --rebuild  reconstruct the distilled playbook pool under\n                              \
.rigger/playbooks/ from the recorded LessonLearned\n                              \
stream: deduplicated, trigger-scoped agent-files the\n                              \
lessons injector ranks by blast-radius relevance (a\n                              \
rebuildable projection of the log, never hand-edited)\n  \
rigger replay <run|latest>  re-drive a completed run's recorded trajectory under a\n            \
--against <rev>          candidate config (workflow + prompts at git <rev>) in an\n                              \
isolated scratch namespace, and print the stats diff\n                              \
vs the recorded baseline. Never writes the real run\n                              \
stream - past runs become a regression corpus for a\n                              \
config edit (\"did that change regress first-pass yield?\")\n  \
rigger status [--json|--line] present the live per-agent view of this clone's\n                              \
current run, the newest it started: for each in-flight\n                              \
agent, what it is doing (latest progress),\n                              \
its heartbeat age, and how long since its last store event\n                              \
(the blackout). --json prints the dash machine shape;\n                              \
--line prints only the one-line statusline (the same line\n                              \
`rigger setup` registers as the editor's status bar), with\n                              \
the record a clone set to another than its own reads;\n                              \
neither names another clone's run. The readable form also\n                              \
names each run another clone has live on the record: its\n                              \
orchestrator, its spec, whether its driver is alive and\n                              \
the files its pieces at work name, and says where the work\n                              \
of a done run landed\n  \
rigger dash [--port <n>]    serve the console, the read-only page of this project's\n                              \
runs, memory and code, on 127.0.0.1 (default port 7420).\n                              \
A run and the project's understanding each save as one\n                              \
file from its palette\n  \
rigger watch [--interval <s>] the driver-independent watchdog: polls the store,\n            \
[--once] [--notices]      process table, and status for the five rigger-watch-a-run\n                              \
signals (escalated blockers, heartbeat staleness, dash\n                              \
liveness, reject-recurrence trend, frontier progress) plus\n                              \
store integrity and a red CI check on the run branch's tip\n                              \
(read with gh; a CI gh cannot read is noted on stderr),\n                              \
and every open question about the run's spec,\n                              \
printing one line per anomaly naming signal, subject,\n                              \
and response. --once prints standing\n                              \
anomalies and exits (cron/CI); default streams (poll every\n                              \
180s, dedup'd) and never talks to the driver - it works\n                              \
with the driver dead. It also prints each message another\n                              \
orchestrator sends this clone with `rigger say`, within\n                              \
seconds, and as it starts those no session here was given.\n                              \
--notices prints a notice of each in place of its words.\n                              \
Each poll also looks for the work of every done run on\n                              \
its base and records the landing of each it finds there,\n                              \
once, for `rigger status` to tell\n  \
rigger ground <query> [k]   print up to k (default 8) repo references the project's\n                              \
configured grounder finds for <query>, as `file:line: text`\n  \
rigger emit <type> <json>   append {type, data:<json>} to the event store and fold\n                              \
it into the context graph (the CLI form of rigger_emit).\n                              \
A question about a spec is a DecisionMade carrying\n                              \
{\"id\": \"<id>\", \"summary\": \"<the doubt>\", \"by\": \"<you>\",\n                              \
\"question\": {\"spec\": \"<path>\", \"quote\": \"<its words>\",\n                              \
\"choices\": [{\"choice\": \"<a choice>\", \"leads_to\":\n                              \
\"<what follows>\"}], \"recommends\": \"<a choice>\"}},\n                              \
raised with or without a run and read back, with its\n                              \
answers, by `rigger graph --show <id>`. You or the\n                              \
orchestrator answer one, and no agent of a run does,\n                              \
with a DecisionMade carrying {\"id\": \"<id>\",\n                              \
\"by\": \"<you>\", \"answer\": {\"question\": \"<its id>\",\n                              \
\"says\": \"<a choice or your own words>\"}}; an answer\n                              \
with \"unknown\": true in place of `says` says \"I don't\n                              \
know\" and settles nothing, and one with\n                              \
\"for_the_owner\": \"<why>\" in its place hands the\n                              \
question to the owner and settles nothing either. One you\n                              \
raise at the terminal is the owner's from the start, and\n                              \
an agent's is the orchestrator's until it is handed over.\n                              \
`by` may be left out of all of them, and an answer whose\n                              \
`by` is \"owner\" is the owner's own. His stands over any\n                              \
other's, whose answer is refused while it does; else the\n                              \
latest stands\n  \
rigger gate <id>            ask the driver serving this run to run declared gate <id>\n                              \
on this unit worktree's committed tree; it signs and\n                              \
records the verdict and reuses a green one for that commit\n                              \
instead of running the gate again. With no driver serving,\n                              \
runs the gate for information only and records nothing.\n                              \
Refuses uncommitted changes\n  \
rigger progress <id> <act>  record one live progress line for spawn <id> to the\n                              \
separate .rigger/progress.db (never the run stream), so an\n                              \
observer can see what a working agent is doing between\n                              \
milestones - `rigger status` and the dash present it\n  \
rigger result <id> [out]    record a spawn's outcome to the run log, which the next\n                              \
`rigger run` answers that spawn from: <out> (or stdin) is\n                              \
the agent's output (with --error, its failure message). It\n                              \
refuses to replace the result of a spawn that already\n                              \
ended unless --supersede, the repair a reviewer halt names\n  \
rigger peers [file|label ...]\n                              \
print peer decisions, lessons, and findings from the\n                              \
context graph: all of them, or what meets one of the\n                              \
given files or labels, its messages first (the CLI form\n                              \
of rigger_peers)\n  \
rigger owed                 print each open obligation on the log, oldest first,\n                              \
then each open question about a spec, or\n                              \
`nothing owed`, then the age bound that marks an\n                              \
obligation overdue, never a question\n                              \
(defaults.obligation_age_bound in\n                              \
.rigger/workflow.yml); with no store, `nothing owed`\n                              \
alone\n  \
rigger say [--json] [--ask | --answers <id>] [--about <label>]... \"<text>\"\n                              \
tell the orchestrators of the project's other clones\n                              \
something: <text> is recorded for each clone that has\n                              \
recorded on the project, but this one. What an agent of\n                              \
a run says goes to its own clone too, and says its run,\n                              \
its role and its piece. With --about,\n                              \
given once for each label, it is for those of them alone\n                              \
that listen to one of the labels: to:<orchestrator>,\n                              \
run:<id>, spec:<number>, file:<path from the project's\n                              \
root>, topic:<path> or tag:<word>. A clone listens to\n                              \
its orchestrator's name, its live run, that run's spec,\n                              \
the files its pieces at work name and each label it\n                              \
chose (`rigger listen`). A\n                              \
session of a clone it is for, set up by `rigger setup`,\n                              \
is given it once, at its next tool call, and a running\n                              \
`rigger watch` there prints it. An agent at work whose\n                              \
piece's criteria name a file it is about is given it so\n                              \
too, in any run. Prints the message's id,\n                              \
with --json as an object. An agent of a run is refused\n                              \
--ask, --answers and --owner: it raises a question.\n                              \
With --ask it asks: `rigger owed` lists it in every clone\n                              \
until it is answered. --answers <id> answers the ask of\n                              \
that id, whichever clone runs it, tells the clone that\n                              \
asked whatever the labels, and closes the ask; run in\n                              \
that clone itself it withdraws the ask. An id that is no\n                              \
ask's is refused\n            \
[--json] --owner [<time>] [--answers <question>]\n                              \
instead tell every other clone that has recorded what a\n                              \
person typed in this session, word for word as its host\n                              \
recorded it, as the owner's word: his newest line, or the\n                              \
one typed at <time>, HH:MM or HH:MM:SS on this machine's\n                              \
clock. Prints which line and when he typed it. It takes\n                              \
no words, label or ask. --answers <question> makes that\n                              \
line his answer to the question of that id too, settling\n                              \
it, or where it is \"I don't know\" giving it back to the\n                              \
orchestrator, and prints what it sets going; one line may\n                              \
answer several questions, one at a time. A time two lines\n                              \
fit is refused, naming each, and so are a line passed on\n                              \
already (with --answers, for that question), an id that is\n                              \
no question's, a line typed before the question was\n                              \
raised, and a host that does not record who began a turn\n            \
[--read [--json]]         instead print what the others said that this session\n                              \
was not given yet, or at a terminal that names none\n                              \
what no reader of this clone was, the owner's word first,\n                              \
whole and as his own, and mark it given: how a\n                              \
session whose host runs no `rigger hook tell` gets it,\n                              \
as by the `rigger_messages` tool of `rigger mcp`.\n                              \
--json prints each message whole. In the session of an\n                              \
agent at work, print instead what that agent was not\n                              \
given yet: each message about its piece's files, whole\n                              \
but for rigger's own, which is one line,\n                              \
each decision about them by an agent of another piece,\n                              \
and what the operator recorded for its run's spec, all\n                              \
since its session began\n  \
rigger listen [--json] [<label>]\n                              \
have this clone listen to <label>, as `rigger say` takes\n                              \
one, from now on, in every session: it is given each\n                              \
message about it, and for topic:<path> each about a topic\n                              \
under it. With no label, print what this clone chose,\n                              \
what its work has it listen to, and every label a message\n                              \
or a listening has named with the orchestrators that\n                              \
chose it. --json prints what came of any of these as an\n                              \
object. An agent of a run listens to nothing of its own\n            \
[--stop <label>]          instead end what this clone chose by that very label,\n                              \
and say what still covers it; refused for any other\n  \
rigger correct <part> \"<words>\"\n                              \
say what a part of the project is for, in the owner's\n                              \
words: a file, the id of a group or a concept, or `.` for\n                              \
the system, as `rigger graph --show` takes it. `--show`\n                              \
then gives them as what it is for, with the account it\n                              \
had beside them, until the part is corrected again, that\n                              \
account is accepted or one written over them is on the\n                              \
main line. Prints what `--show` then says.\n                              \
The owner's own act: refused in a run\n            \
--accept                  instead of the words: accept the account beside the\n                              \
correction that stands, which ends that; refused where\n                              \
none stands\n  \
rigger reset --runs         drop every superseded / dead run's decisions and\n                              \
findings from the context graph, keeping every lesson and\n                              \
those of each clone's newest run. Sheds dead-run\n                              \
grounding noise without wiping the store: its prune\n                              \
deletes no event. reset itself does write the log once,\n                              \
on a store still under the legacy basename namespace: the\n                              \
one-time identity migration renames those streams and\n                              \
records one DecisionMade before either mode prunes. When\n                              \
no driver of this clone is alive and every spawn of the\n                              \
run has ended on a real result, it also closes the units\n                              \
of this clone's own run whose branch work is landed on\n                              \
its run's item, appending the UnitIntegrated a hand\n                              \
landing never recorded; a dead run's hung spawn (answered\n                              \
only by its liveness fault) keeps them open and is named\n                              \
with its remedy, `rigger result <id>`. The item is\n                              \
checked out in its tree under the scratch root, which\n                              \
`git worktree list` names, where a hand landing merges\n                              \
the unit without squashing\n                              \
(`git -C <item tree> merge rigger/u/<unit-id>`). The\n                              \
reset prints and removes what a session's keeper left\n                              \
running (`.rigger/keeper.out`).\n                              \
With no driver alive, on the embedded store, it moves\n                              \
the log's episodic rows of every ended run, each but the\n                              \
newest of a clone that still stands, to\n                              \
.rigger/episodes.db, compressed, and reclaims the space\n                              \
they held; rigger never deletes that file, so delete it,\n                              \
with its -wal and -shm, once you no longer want those\n                              \
runs' mechanics. Beside an archive this log did not\n                              \
write, or one that cannot be opened, it moves nothing,\n                              \
says so and to move that file aside, prunes, runs the\n                              \
other modes given and then ends as a failure, with a row\n                              \
to move or none. Another clone's driver on a shared\n                              \
local record holds back this move alone, and the reset\n                              \
names that clone. With no driver of this clone alive, it\n                              \
also deletes an item whose last run is done and landed,\n                              \
with its clean, unheld tree and any file git ignores in\n                              \
it. It landed where the base that run recorded has it in\n                              \
its history, or has a commit made after the item's last\n                              \
that is the item and holds nothing the item took back,\n                              \
or where you recorded the landing by hand and the item\n                              \
gained no commit since. It names each item it keeps and\n                              \
why; it also judges each\n                              \
`rigger-item-` directory under the scratch root that no\n                              \
item names, removing one at which git lists no tree of\n                              \
this repository and that holds no `.git`, no file and\n                              \
no process, and naming each other with what this\n                              \
repository's git reports there, leaving it for the\n                              \
operator. It also removes each review tree a stopped\n                              \
review left under the scratch root, with its\n                              \
`rigger/review/` branch, and each such branch no tree\n                              \
has checked out, naming the files that differ; one git\n                              \
marks locked or a process holds stays, named.\n                              \
It removes a stale graph.db.pruned,\n                              \
the pruned copy a rebuild's stopped swap\n                              \
left, unless another `rigger setup` or `rigger reset` holds graph.db.lock\n  \
rigger reset --derived      delete every derived event of the EVENT LOG in one\n                              \
transaction (`rigger setup` runs the same delete once\n                              \
its rebuilt graph is in place), and vacuum so the file\n                              \
shrinks on disk.\n                              \
Once the delete has run it removes the code store's\n                              \
facts memo (a cache reads refill); a refused --derived\n                              \
removes nothing.\n                              \
Every other event survives;\n                              \
composes with --runs (each sheds its own accumulation);\n                              \
on a server record the two together are refused and\n                              \
nothing is done, so give --runs without --derived there.\n                              \
Refuses while a driver is at work here (a held step\n                              \
lock, an in-flight spawn's marker inside its wall-clock\n                              \
bound, or a driver registration's heartbeat inside the\n                              \
idle window) or any run on the record is live, its\n                              \
driver alive or dead (until it is done, its clone starts\n                              \
another or its clone is gone), naming what it found: the\n                              \
delete\n                              \
leaves revision gaps by design, and a stale writer can\n                              \
reissue one and reorder the log - the corruption this\n                              \
guard exists to prevent. --force-live skips the check\n                              \
entirely and checks nothing: pass it only once you are\n                              \
certain no writer is using this store, since forcing\n                              \
past a genuinely live writer is exactly that corruption\n  \
rigger reset --build-cache  reclaim the SHARED gate build cache (a pure cache,\n                              \
always safe to cold-rebuild) under the scratch root.\n                              \
Composes with --runs/--derived (each sheds its\n                              \
own accumulation); reports the exact bytes reclaimed,\n                              \
or 0 when there was nothing to reclaim. Refuses loudly\n                              \
- never waiting - while a rigger-launched build still\n                              \
holds the cache's guard lock; retry once it is idle\n  \
rigger reset --scratch-orphans\n                              \
reclaim every cache-home scratch root (under\n                              \
$XDG_CACHE_HOME/rigger, else ~/.cache/rigger) whose repo\n                              \
no longer exists: a root keyed on a deleted checkout or a\n                              \
test fixture's tempdir has no owner left to reclaim it.\n                              \
Rigger does this itself whenever it creates a default-\n                              \
placed root; this is the explicit on-demand form. Reports\n                              \
the number of roots reclaimed; composes with the others\n  \
rigger reset --onto <connection string>\n                              \
move this project's record from its local file onto a\n                              \
KurrentDB server: copy every record of the log and of\n                              \
its archive there, each with the times it had, and leave\n                              \
this clone recording there by .rigger/store.conn. The\n                              \
local file and its archive stand as they were, and that\n                              \
file takes no more records: a command that would record on\n                              \
it, from any clone, is refused, saying the record has\n                              \
moved, until this is run in that clone too. Refuses,\n                              \
changing nothing, while a driver is alive on the record,\n                              \
and where the server holds records of this project that\n                              \
are not the start of this one. Stopped partway, run it\n                              \
again: it copies only what is missing. Then run\n                              \
`rigger setup`, here and in each other clone whose\n                              \
.rigger/store.conn names the server\n  \
rigger critique <spec>      hold the spec's meeting before any run, whole in one\n                              \
call: the seats the workflow names (its critic, the\n                              \
agent that builds a piece, its test author and each\n                              \
lens of its default review) that owe a turn on the\n                              \
spec's text are started together, each in a session of\n                              \
its own that stays open, and what a seat says is\n                              \
recorded, printed and given to the others, who answer\n                              \
it there. When no seat is left to ask and words still\n                              \
wait for its author, the call says which, how the\n                              \
author answers and, once every seat has spoken, the\n                              \
command that closes the meeting, and waits. It ends\n                              \
once the text is settled, no seat having anything to\n                              \
add, or closed, or when that wait does. A new run\n                              \
begins only on a settled or closed text, and a call on\n                              \
one asks no seat; takes --eventstore/--conn as run\n                              \
does\n  \
rigger validate             load and validate the workflow + agents\n  \
rigger init [--template <dir>]\n                              \
set up a project: scaffold .rigger/ (workflow.yml +\n                              \
an agents/ folder) and install the Claude Code\n                              \
SessionStart hook (it runs `rigger prime`). The\n                              \
workflow's gates come from the gate template set in\n                              \
<dir>/scaffold/ whose marker sits at the project root;\n                              \
with no --template it declares no gates: write each\n                              \
as <id>: { run: \"<command>\" } under gates:, and list\n                              \
its id in the implement and checkin stages\n  \
rigger setup [--template <dir>] [--agents <dir>]\n                              \
full setup: everything `init` does, PLUS install the\n                              \
registry skills, the MCP server entry and the session\n                              \
settings. After it: `rigger run <spec> --base <ref>`\n  \
rigger docs                 for work on rigger itself: render the documents its own\n                              \
repository commits (skills/ and two pages of\n                              \
docs/handbook/). Another project needs neither:\n                              \
`rigger setup` installs the skills\n  \
rigger docs --check         check every rendered output against a fresh render,\n                              \
writing nothing: prints `fresh <path>` or `drifted <path>`\n                              \
per output on disk; exits 1 when any drifted\n  \
rigger prime [<spec>]       print what the hook runs: outside a run, first the count\n                              \
of the open obligations, of the overdue ones when an\n                              \
age bound is declared, and of the open questions about\n                              \
a spec; then the instructions in force,\n                              \
outside a run the seat .rigger/seat/ resolves to, and\n                              \
the recent decisions. Given a spec path, also names\n                              \
`rigger validate <spec>` (the pre-launch spec lint) as a\n                              \
next step\n  \
rigger instructions         print the instructions every spawned agent is held to:\n                              \
each built-in with its state (in force, replaced,\n                              \
switched off), then each unshadowed operator file in\n                              \
.rigger/instructions/ (filename order)\n  \
rigger version              print the crate version and the build-provenance id\n                              \
(a git commit/describe embedded at build time) so an\n                              \
agent can identify the exact binary. Also `--version`\n  \
rigger help [<command>]     print this text, or given a command, only its entry: the\n                              \
one `rigger <command> --help` prints for each command\n                              \
whose arguments are its own flags\n\n\
run options:\n  \
--base <ref>                     the branch or commit a new run starts from and hands its\n                                   \
work back to (or set RIGGER_BASE). Default origin/main;\n                                   \
where that does not exist, the current HEAD\n  \
--eventstore <sqlite|kurrentdb>  sqlite (default): embedded file in .rigger/,\n                                   \
or the one .rigger/store.conn names (`sqlite:<path>`);\n                                   \
kurrentdb: shared server backend, always available\n  \
--conn <url>                     KurrentDB connection url (or set KURRENTDB_CONN)\n  \
--fresh                          begin a NEW run even if this clone's latest run matches\n                                   \
this spec (which is otherwise adopted/resumed). The evented\n                                   \
restart for a run wedged in a terminal state (e.g. an\n                                   \
escalated plan-critique) whose spec is unchanged; the\n                                   \
prior run stays in the log as history and context\n  \
--rebase-definition              accept a definition (workflow.yml, agent prompts,\n                                   \
instructions) that drifted from what this live run\n                                   \
pinned at start: record the supersession and continue\n                                   \
instead of halting. In a git repository a run reads its\n                                   \
definition from its item's tree, so an edit reaches it\n                                   \
once committed onto the item there, and this is how a\n                                   \
live run takes it (it otherwise HALTS loudly on\n                                   \
definition drift)\n  \
--relaunch-at-login              keep a login entry with the OS's login-start facility\n                                   \
while the run is live, so a machine that reboots\n                                   \
mid-run relaunches the run at the next login; the\n                                   \
driver removes it as it ends, a login owing no\n                                   \
relaunch removes it. Nothing is registered without it;\n                                   \
each flagged launch and `rigger setup` remove an entry\n                                   \
whose program was since uninstalled or moved\n  \
--at-login <root>                what that entry runs: relaunch the run of the project\n                                   \
at <root> if its driver died, removing the entry once\n                                   \
no relaunch is owed. Takes no other argument\n  \
--adopt <run>                    adopt that run and no other: refuse, recording\n                                   \
nothing, when the start would adopt another or begin a\n                                   \
new one. What a relaunch after a driver died passes\n\n\
storage and graph live in ./.rigger/ (per project, like .git/), the event log and its\n\
archive where .rigger/store.conn names a local record, scoped to the\n\
project identity so one backend can hold many projects without their data mixing.\n";

fn usage() {
    say_text(USAGE_TEXT);
}

/// Say `text`, lines carrying their own newlines, on stderr in one write.
fn say_text(text: &str) {
    rigger::whole_line::on_stderr(|err| {
        rigger::whole_line::write_whole(err, format_args!("{text}"))
    });
}

/// The block, or blocks, of [`USAGE_TEXT`] that document `name`: each line `  rigger <name>` with
/// the lines indented under it, up to the next entry, then each [`usage_options`] section naming
/// it. Empty when nothing documents it.
fn usage_entry(name: &str) -> String {
    let mut inside = false;
    let mut entry = String::new();
    for line in USAGE_TEXT.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("  rigger ") {
            inside = rest.split_whitespace().next() == Some(name);
        } else if !line.starts_with("   ") {
            inside = false;
        }
        if inside {
            entry.push_str(line);
        }
    }
    entry + &usage_options(name)
}

/// The sections of [`USAGE_TEXT`] headed `<command>/<command> options:` that name `name`, each
/// from the blank line before its heading to its last option line: the options an entry that
/// says "opts below" points at.
fn usage_options(name: &str) -> String {
    USAGE_TEXT
        .split("\n\n")
        .filter(|section| {
            section
                .lines()
                .next()
                .and_then(|heading| heading.strip_suffix(" options:"))
                .is_some_and(|commands| commands.split('/').any(|command| command == name))
        })
        .map(|section| format!("\n{section}\n"))
        .collect()
}

/// Answer a subcommand asked for its help before it runs. When `sub` is a subcommand outside
/// [`HELP_PASSES_THROUGH`] and an argument after it, before any `--` separator, is exactly `-h` or
/// `--help`, print its [`usage_entry`] and give the exit code, having run nothing. A subcommand
/// with no entry is refused rather than run. `None` when the call does not ask for help.
fn answer_help(sub: &str, rest: &[String]) -> Option<i32> {
    let covered = SUBCOMMANDS.contains(&sub) && !HELP_PASSES_THROUGH.contains(&sub);
    let asks = rest
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "-h" || arg == "--help");
    if !(covered && asks) {
        return None;
    }
    let entry = usage_entry(sub);
    if entry.is_empty() {
        rigger::whole_line::say(format_args!(
            "rigger: the usage text has no entry for {sub:?}"
        ));
        return Some(1);
    }
    say_text(&entry);
    Some(0)
}

/// `rigger help [<command>]`: the usage text, or given a command with an entry, that entry alone.
fn help(rest: &[String]) {
    match rest.first().map(|name| usage_entry(name)) {
        Some(entry) if !entry.is_empty() => say_text(&entry),
        _ => usage(),
    }
}

/// The binary crate's registry test (spec 121, criterion 16), invoked here because this file
/// sits beside `src/prompt_surface.rs`, the module the test reads by `include_str!`.
#[cfg(test)]
mod prompt_surface_registry {
    use crate::prompt_surface_fixtures::registry_test;
    use rigger::prompt_surface::prompt_groups;

    registry_test!(every_binary_prompt_text_is_a_group);
}

/// RIGGER OWED LISTS WHAT IS OWED (spec 138): the command surface names `owed`.
#[cfg(test)]
mod owed_is_on_the_command_surface {
    use super::{usage_entry, SUBCOMMANDS};

    /// `SUBCOMMANDS` lists `owed` and the usage text has an entry for it, which
    /// `rigger help owed` prints.
    #[test]
    fn subcommands_and_the_usage_text_list_owed() {
        assert!(SUBCOMMANDS.contains(&"owed"));
        assert_ne!(usage_entry("owed"), "");
    }
}
