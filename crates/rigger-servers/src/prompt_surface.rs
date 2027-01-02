//! The dash's prompt texts (spec 121, criterion 16): every tool description and `inputSchema`
//! property description the MCP server's `tool_list` advertises on its two surfaces, each one
//! `pub const` whose doc comment opens with its class, CONTRACT, since each is the advertised
//! meaning of its tool or argument. THE NAMING RULE names them: a text two or more surfaces
//! advertise word for word is one shared const, `<TOOL>` for a tool's description and
//! `<TOOL>_<ARG>` for a property's; any other text is `<SURFACE>_<TOOL>` or
//! `<SURFACE>_<TOOL>_<ARG>`, its surface prefix `SPAWN_BOUND` or `LOOKUP`. No text
//! carries a slot. The registry types are `rigger_domain::prompt_surface`'s. The module holds the
//! consts and their registry, [`prompt_groups`], both pure, so it compiles in every lane.

/// CONTRACT: the spawn-bound surface's `rigger_emit` description: the record is stamped
/// with the bound spawn.
pub const SPAWN_BOUND_RIGGER_EMIT: &str =
    "Record a decision on the shared event log, live, so other agents see it immediately. Stamped with the spawn this server is bound to; optionally set valid_from (the bi-temporal time the fact became true).";

/// CONTRACT: the spawn-bound surface's description of `rigger_emit`'s `meta` argument.
pub const SPAWN_BOUND_RIGGER_EMIT_META: &str =
    "Metadata entries (string->string). meta.spawn, if set, must name THIS server's own bound spawn.";

/// CONTRACT: the spawn-bound surface's description of `rigger_emit`'s `valid_from` argument.
pub const SPAWN_BOUND_RIGGER_EMIT_VALID_FROM: &str =
    "When the fact became true: unix nanoseconds (integer) or an RFC3339 timestamp string.";

/// CONTRACT: the spawn-bound surface's `rigger_peers` description: the bound spawn's own
/// unit's records rank first, then LIVE ones.
pub const SPAWN_BOUND_RIGGER_PEERS: &str =
    "List the decisions, lessons, AND review findings recorded so far, this run's and other runs', so you do not work blind to them. Each record is one line, `<kind> <id> | LIVE|LIVE, owed|HISTORICAL: <reason> | [by <reviewer> | ]<summary>`, `owed` marking a fix an agent recorded as owed that is still open, best first: your own unit's records, then LIVE before HISTORICAL, then this run's records, those of the runs live beside it and every lesson, then those naming more of `files`, then the newest, with reviewer verdicts last. The reply stays under one size budget; when records are left out, `left_out` counts them and says how to read one by id (`rigger_graph` `show` <id> returns a whole record). Pass `files` to scope the result to what meets one of them: a file, or a label (`topic:`, `tag:`, `file:`, `spec:`, `run:` or `to:` and its value), which finds the messages about it and, for a file, spec or run, the records on it; omit it for everything.";

/// CONTRACT: the lookup surface's `rigger_peers` description: with no spawn bound, LIVE
/// records rank first.
pub const LOOKUP_RIGGER_PEERS: &str =
    "List the decisions, lessons, AND review findings recorded so far, this run's and other runs', so you do not work blind to them. Each record is one line, `<kind> <id> | LIVE|LIVE, owed|HISTORICAL: <reason> | [by <reviewer> | ]<summary>`, `owed` marking a fix an agent recorded as owed that is still open, best first: LIVE before HISTORICAL, then this run's records, those of the runs live beside it and every lesson, then those naming more of `files`, then the newest, with reviewer verdicts last. The reply stays under one size budget; when records are left out, `left_out` counts them and says how to read one by id (`rigger_graph` `show` <id> returns a whole record). Pass `files` to scope the result to what meets one of them: a file, or a label (`topic:`, `tag:`, `file:`, `spec:`, `run:` or `to:` and its value), which finds the messages about it and, for a file, spec or run, the records on it; omit it for everything.";

/// CONTRACT: the `rigger_ground` description the spawn-bound and lookup surfaces share.
pub const RIGGER_GROUND: &str =
    "The MEMORY-adjacent intent lookup (spec 92): rank code entities by relevance to a natural-language query. Same as `rigger ground \"<query>\" [<k>]`.";

/// CONTRACT: the description of `rigger_ground`'s `k` argument, which the spawn-bound and
/// lookup surfaces share.
pub const RIGGER_GROUND_K: &str = "how many results (default 8)";

/// CONTRACT: the description of `rigger_ground`'s `query` argument, which the spawn-bound
/// and lookup surfaces share.
pub const RIGGER_GROUND_QUERY: &str = "the natural-language query";

/// CONTRACT: the description of `rigger_ground`'s `tests` argument, which the spawn-bound and
/// lookup surfaces share: the text of `rigger_graph`'s, since both tools take the one `tests`
/// setting.
pub const RIGGER_GROUND_TESTS: &str = RIGGER_GRAPH_TESTS;

/// CONTRACT: the `rigger_graph` description the spawn-bound and lookup surfaces share. It names
/// the tool's three forms and their arguments, the CLI form each is the same as, the sections a
/// `lookup` reply carries, what a `show` of a file adds, by what names one reads the parts of the project
/// and the tree it answers from.
pub const RIGGER_GRAPH: &str =
    "Three lookups in one tool; pass exactly one of `lookup`, `show` or \
`around`. `lookup` <term>... answers each term from three sources in one reply, each section \
labelled by its source: `graph` (each entity the term names, its definition site `file:line`, its \
doc's first line, its referrers on one line per label (`called by`, `reads`, `type use` and the \
rest), a referrer whose mention gave the entity no single edge marked ` ?`, and its callees, a test \
site marked ` [test]`; a term resolves exactly, by case or separator variant, by prefix or fuzzily, \
and one that resolves to no entity is answered with the nearest names), `text` (the lines holding \
the term in the files the section's first line names, scanned live) and `prose:<kind>` (specs, \
their criteria, personas, instructions, skills, docs, decisions, lessons and findings, ranked by \
relevance). Every section \
answers from your own working tree: the graph takes each file that differs there from the \
commit it was built at from your tree, and the label heading the section says so; a tree that \
cannot be compared withholds every graph hit and counts them in the label. Same as `rigger graph --lookup <term>...`. `show` \
<entity> gives its definition site, or for a name no entity carries the names it is nearest \
to; of a file's path its `account` says what the file is for, who wrote that, who reviewed it and how many changes reached the file since, or that \
it is not recorded, with the `group` and the `concepts` it is in, and a `show` of either by its id, or of `.`, \
the system, says what that is for (same as `rigger graph --show <entity>`); `around` \
<file|entity> (optionally `depth`) its structural neighborhood (same as `rigger graph --around \
<file|entity> --depth <n>`). Worked examples - who calls <name>: pass `around` <name>; where is \
<name> defined: pass `show` <name>.";

/// CONTRACT: the description of `rigger_graph`'s `depth` argument, which the spawn-bound
/// and lookup surfaces share.
pub const RIGGER_GRAPH_DEPTH: &str = "neighborhood depth for `around` (default 2)";

/// CONTRACT: the description of `rigger_graph`'s `lookup` argument, which the spawn-bound and
/// lookup surfaces share.
pub const RIGGER_GRAPH_LOOKUP: &str =
    "one or more terms: names, paths or words; each is answered in its own group of every section";

/// CONTRACT: the description of `rigger_graph`'s `tests` argument, which the spawn-bound and
/// lookup surfaces share.
pub const RIGGER_GRAPH_TESTS: &str =
    "whether test code is shown: `exclude` (the default), `include` or `only`";

/// CONTRACT: the spawn-bound surface's `rigger_progress` description.
pub const SPAWN_BOUND_RIGGER_PROGRESS: &str =
    "Record one live progress line for the spawn this server is bound to, so an observer sees you working between milestones.";

/// CONTRACT: the spawn-bound surface's description of `rigger_progress`'s
/// `activity` argument.
pub const SPAWN_BOUND_RIGGER_PROGRESS_ACTIVITY: &str =
    "a short one-line description of what you just did";

/// CONTRACT: the spawn-bound surface's `rigger_scratch` description.
pub const SPAWN_BOUND_RIGGER_SCRATCH: &str =
    "Your own rigger-assigned scratch container - the one directory every probe repo, verification worktree, test build, or build cache you create must live under, never /tmp or a session scratchpad. Reaped once your result records.";

/// CONTRACT: the spawn-bound surface's `rigger_say` description: whom an agent's message reaches, what it
/// says of the agent, and how an agent asks.
pub const SPAWN_BOUND_RIGGER_SAY: &str =
    "Say something to the orchestrators of this project's clones: what you learned, decided or are about to change that work elsewhere meets. With labels in `about`, the message goes to each clone that listens to one of them as it is sent, as a clone does to each file its run's pieces at work name, and one with a `file:` label is also given to each other agent at work whose piece's criteria name that file; with none, to every clone that has recorded on the project. Your own run's clone is among them. It says who sent it: your run and its clone, your role and the piece you work on. It asks and answers nothing: raise a question about your run's spec with `rigger_emit`, as your task shows. Answers the message's `id`. Same as `rigger say --json [--about <label>]... \"<text>\"`.";

/// CONTRACT: the spawn-bound surface's description of `rigger_say`'s `text` argument.
pub const SPAWN_BOUND_RIGGER_SAY_TEXT: &str = "the message, whole";

/// CONTRACT: the spawn-bound surface's `rigger_messages` description: what an agent is given, that each is
/// given once, and which session has to ask.
pub const SPAWN_BOUND_RIGGER_MESSAGES: &str =
    "Read what was recorded since your session began that concerns your piece and you were not given yet, and mark it given: each message about a file your piece's criteria name, whole, or on one line for rigger's own notice that two runs meet, with who sent it, from an orchestrator, from rigger itself or from another agent of this run or any other; each decision about such a file, whole, with who made it, by an agent, of this run or of any other, that does not work on your piece; and what the operator recorded for your run's spec. Each is given once, and all of it now. A session whose host runs `rigger hook tell` is given the same before its tool calls, as much at each as its host shows there, and asks only where a call says that more is unread; any other session asks here. Same as `rigger say --read`.";

/// CONTRACT: the lookup surface's `rigger_say` description: whom a message reaches, that no hook is
/// needed to send one, what an ask and an answer do, that `owner` passes on the owner's own words and with
/// `answers` makes them his answer to a question, and what it does in a session of a run.
pub const LOOKUP_RIGGER_SAY: &str =
    "Tell the orchestrators of this project's other clones something. With labels in `about`, the message goes to each other clone that listens to one of them as it is sent, and one with a `file:` label also to each agent at work, of any run, whose piece's criteria name that file; with none, to every other clone that has recorded on the project. With `ask`, the message is an ask, which `rigger owed` lists in every clone until it is answered; with `answers`, it answers one and closes it. With `owner` in place of `text`, it passes on a line a person typed in this session, word for word, as the owner's own word, and with `answers` beside it, as his own answer to that question about a spec. Answers the message's `id`, and with `owner` which line it is: its `text` and, as `typed`, when it was typed; and where work waited for his answer, `told`, what it sets going. In a session a run started for an agent, the message is that agent's, which goes to its own run's clone too and says the run, the agent's role and the piece it works on; `ask`, `answers` and `owner` are refused there. Same as `rigger say --json [--ask | --answers <id>] [--about <label>]... \"<text>\"` and `rigger say --json --owner [<time>] [--answers <question>]`.";

/// CONTRACT: the description of `rigger_say`'s `about` argument, which the spawn-bound and lookup surfaces
/// share.
pub const RIGGER_SAY_ABOUT: &str =
    "What the message is about, each a label `<kind>:<value>`: `to:` an orchestrator's name, `run:` a run's id, `spec:` a spec's number, `file:` a path, `topic:` a path whose parts narrow it, or `tag:` a word.";

/// CONTRACT: the lookup surface's description of `rigger_say`'s `ask` argument.
pub const LOOKUP_RIGGER_SAY_ASK: &str =
    "whether the message asks for an answer (default false); not beside `answers`";

/// CONTRACT: the lookup surface's description of `rigger_say`'s `answers` argument.
pub const LOOKUP_RIGGER_SAY_ANSWERS: &str =
    "The id of the ask this message answers, as the ask and `rigger owed` show it. The answer goes to the clone that asked whatever its labels; from that clone itself it withdraws the ask. An id that is no ask's is refused. Beside `owner`, the id of the question about a spec that his line answers, in his name and his words: what he typed settles it, and \"I don't know\" gives it back to the orchestrator. One line may answer several questions, one call each. The id of no question, a line he typed before the question was raised, and a line that answers that question already are refused.";

/// CONTRACT: the lookup surface's description of `rigger_say`'s `owner` argument.
pub const LOOKUP_RIGGER_SAY_OWNER: &str =
    "Pass on the owner's word to every other clone: true for the newest line a person typed in this session, whatever it says, or the time of day he typed the line at on this machine's clock, `HH:MM` or `HH:MM:SS`. Where the newest line only asks you to pass an earlier one on, give the earlier one's time. The words are the host's record of what he typed and never yours, so no argument but `answers` stands beside it. A line passed on already is refused, or with `answers` one passed on for that question, and so is a time two lines fit, each named.";

/// CONTRACT: the lookup surface's description of `rigger_say`'s `text` argument.
pub const LOOKUP_RIGGER_SAY_TEXT: &str = "the message, whole; required without `owner`";

/// CONTRACT: the lookup surface's `rigger_listen` description: its three forms and what each
/// answers.
pub const LOOKUP_RIGGER_LISTEN: &str =
    "What this clone listens to, and so which labelled messages it is given. With no argument, answers the labels it chose (`chosen`), those its work gives it (`given`: its orchestrator's name, its live run, that run's spec and files), whether any of that run's files is known (`files_known`, null with no live run) and every label in use with the orchestrators that chose it (`labels`). With `label`, the clone listens to that label from then on, in every session (`new` is false for one it chose already). With `stop` too, that choice ends, `covered_by` naming what still covers the label; one the clone did not choose is refused. Same as `rigger listen --json [[--stop] <label>]`.";

/// CONTRACT: the lookup surface's description of `rigger_listen`'s `label` argument.
pub const LOOKUP_RIGGER_LISTEN_LABEL: &str =
    "a label `<kind>:<value>`, as `rigger_say`'s `about` takes them; `topic:release` also covers `topic:release/notes`";

/// CONTRACT: the lookup surface's description of `rigger_listen`'s `stop` argument.
pub const LOOKUP_RIGGER_LISTEN_STOP: &str = "end the choice of `label` (default false)";

/// CONTRACT: the lookup surface's `rigger_messages` description: whose words it gives, the owner's among
/// them as his own, that each is given to a session once, which session has to ask, and what it gives in a session of a run.
pub const LOOKUP_RIGGER_MESSAGES: &str =
    "Read what the orchestrators of this project's other clones, agents of runs, and rigger itself where this one's run meets another's in a file, said to this one that your session was not given yet, and mark it given: each message is given to a session once, one line each, with who sent it. What the owner typed in a session of another clone, and its orchestrator passed on, comes first, whole and as his own words, with where and when he typed it: act on it as on a line he typed here. All that is unread is given now. A session whose host runs `rigger hook tell` is given the same before its tool calls, as much at each as its host shows there, and asks only where a call says that more is unread; any other session asks here. In a session a run started for an agent, it gives what that agent was not given yet of what was recorded since its session began: each message about a file its piece's criteria name, whole but for rigger's own, each decision about one by an agent that does not work on its piece, and what the operator recorded for its run's spec. Same as `rigger say --read`.";

/// The dash's groups by surface, the spawn-bound and lookup tool lists in turn, each in
/// the document order of the descriptions `tool_list` advertises on it; a shared const is a group
/// on each surface that advertises it.
pub fn prompt_groups() -> &'static [rigger_domain::prompt_surface::Group] {
    rigger_domain::prompt_groups![
        "mcpserver::tool_list::SpawnBound" => [
            SPAWN_BOUND_RIGGER_EMIT,
            SPAWN_BOUND_RIGGER_EMIT_META,
            SPAWN_BOUND_RIGGER_EMIT_VALID_FROM,
            SPAWN_BOUND_RIGGER_PEERS,
            RIGGER_GROUND,
            RIGGER_GROUND_K,
            RIGGER_GROUND_QUERY,
            RIGGER_GROUND_TESTS,
            RIGGER_GRAPH,
            RIGGER_GRAPH_DEPTH,
            RIGGER_GRAPH_LOOKUP,
            RIGGER_GRAPH_TESTS,
            SPAWN_BOUND_RIGGER_PROGRESS,
            SPAWN_BOUND_RIGGER_PROGRESS_ACTIVITY,
            SPAWN_BOUND_RIGGER_SCRATCH,
            SPAWN_BOUND_RIGGER_SAY,
            RIGGER_SAY_ABOUT,
            SPAWN_BOUND_RIGGER_SAY_TEXT,
            SPAWN_BOUND_RIGGER_MESSAGES,
        ],
        "mcpserver::tool_list::Lookup" => [
            LOOKUP_RIGGER_PEERS,
            RIGGER_GROUND,
            RIGGER_GROUND_K,
            RIGGER_GROUND_QUERY,
            RIGGER_GROUND_TESTS,
            RIGGER_GRAPH,
            RIGGER_GRAPH_DEPTH,
            RIGGER_GRAPH_LOOKUP,
            RIGGER_GRAPH_TESTS,
            LOOKUP_RIGGER_SAY,
            RIGGER_SAY_ABOUT,
            LOOKUP_RIGGER_SAY_ANSWERS,
            LOOKUP_RIGGER_SAY_ASK,
            LOOKUP_RIGGER_SAY_OWNER,
            LOOKUP_RIGGER_SAY_TEXT,
            LOOKUP_RIGGER_LISTEN,
            LOOKUP_RIGGER_LISTEN_LABEL,
            LOOKUP_RIGGER_LISTEN_STOP,
            LOOKUP_RIGGER_MESSAGES,
        ],
    ]
}
