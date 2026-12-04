# 108 - The hive consolidates upward: history by evidence, digests by altitude

**Goal:** the graph holds the project's whole understanding and the log is only its persistence,
so the graph never forgets a record by its age, a record leaves the live view only on recorded or
structural evidence, and what accumulates about one file is consolidated upward into digests
rather than dropped. Today the graph forgets by age: `rigger reset --runs`
(`src/cli/hygiene.rs:918`) prunes every closed run's decisions and findings through
`Projector::prune` (`crates/rigger-graph-sqlite/src/contextgraph/sqlite.rs:1380`), and every
rebuild `rigger setup` runs swaps in a copy pruned the same way (`prune_a_copy`, :1785), so at
5d085690 `graph.db` holds 400 decision nodes (657 at 282d1cbd0) while the log holds 14,699 live decisions, 9,589 live
findings and 327 live lessons (a record's latest event per kind and id, not named by a later
`supersedes`). `rigger peers` labels a record HISTORICAL by the run that wrote it
(`Provenance::live`, `crates/rigger-driver/src/sidecar.rs:196`), not by any evidence about it, and
nothing consolidates: no event carries `distills` or `generalizes`, and no `DISTILLS` relation
exists. At 5d085690, 605 present files have records about them; 78 of them hold more records than
one `rigger peers` reply can carry (`PEERS_REPLY_BUDGET_BYTES`, 40,000 bytes of lines), the
smallest of those 78 holding 77 records and `src/main.rs` 4,229; 5,166 live records (2,897
decisions, 2,258 findings, 11 lessons) name only files the tree no longer holds. This spec moves
three figures: `graph.db` holds every live record the fold accepts (657 decision nodes at
282d1cbd0); `rigger peers --undistilled` lists the files whose records overflow one reply (78 at
5d085690); and `rigger peers --undistilled <file>` prints every undistilled record of a listed
file, none being printable at 5d085690, so one `rigger-consolidate-the-hive` pass puts each listed
file's whole group before the judge.

## Design

**UNIT ORDER AND BASE, decided here.** The base is 282d1cbd0 on rigger-run, so these are existing
code: `Projector::rebuild`, `Projector::prune`, `count_prunable`, `prune_a_copy`, `pruned_copy`,
`forget_stale_copy`, `refuse_a_lossy_refold`, `REBUILD_STATE` and `PROJECTION_VERSION` (7)
(`crates/rigger-graph-sqlite/src/contextgraph/sqlite.rs`); `run_attribution`, `current_run_id`,
`RUN_CLOSURE_TYPES`, `superseded_graph_nodes`, `superseded_edge_boundary` and `kept_holder`
(`crates/rigger-domain/src/run.rs`); `refuse_another_authors_id`
(`crates/rigger-graph-sqlite/src/contextgraph/mod.rs:245`); `Sidecar`, `Provenance`, `is_ceremony`,
`Rank` and `RankedPeer` (`crates/rigger-driver/src/sidecar.rs`); `peers_json` and `peer_line`
(`crates/rigger-dash/src/mcpserver.rs:915`, :982); `cmd_peers` (`src/cli/observe.rs:612`);
`Head`, `Compared` and `in_scope` (`crates/rigger-domain/src/code_view.rs`); `file_of` and
`referenced_id` (`crates/rigger-domain/src/contextgraph/query.rs:166`); `skill_registry`
(`crates/rigger-domain/src/docs.rs`); `distill` (`crates/rigger-domain/src/playbooks.rs`) and
`rebuild` (`crates/rigger-config-files/src/playbooks.rs`); `cmd_playbooks`
(`src/cli/eval.rs:288`). Spec 114 is not landed (no `crates/rigger-domain/src/archive.rs`). The
units and their needs, each a real dependency:

| Unit | Criteria | Needs | Why |
|---|---|---|---|
| U1 forgetting ends | 1, 2, 3, 13, 14 | none | |
| U2 history on evidence | 4, 5, 12 | none | |
| U3 ship candidates | 9, 10 | none | |
| U4 digests fold | 6 | U1, U3 | it moves `PROJECTION_VERSION` from U1's 8 to 9 and adds rule 9 beside U1's rule 8, and reads `distills` through U3's `lenient_strings` |
| U5 altitude and the instrument | 7, 8 | U1, U2, U3 | `PeerDecision.distills` reads through U3's `lenient_strings`, the rank's `altitude` sits beside U2's `historical`, the instrument reads U2's label, and it removes the run attribution U1 and U2 leave without a production reader |
| U6 the consolidator skill | 11 | U4, U5 | its test sees U4's DISTILLS edge and U5's instrument empty a group |

Three units start at once (U1, U2, U3); the longest chain is three units (U1 or U3, then U4, then U6, or U1, U2 or U3, then U5, then
U6).

**FORGETTING BY AGE ENDS.** Nothing removes a record from `graph.db`. `rigger reset --runs` keeps
its steps up to and including `close_landed_units` (the stale-copy removal, the run store's
identity migration, the one stream read, `open_graph`, `live_writer_facts`,
`forget_driver_output`, `close_landed_units`) and drops its four prune steps: the drop set
(`superseded_graph_nodes`), the edge boundary (`superseded_edge_boundary`), `graph.prune` and
`graph.compact()`. Its closing line becomes the fixed text `reset --runs: the context graph keeps
every record, so nothing is pruned from it; this deletes no event from the log. The one thing
\`rigger reset\` writes there are the one-time identity migration it runs first (on a store still
under the legacy basename namespace it renames the streams and records one DecisionMade) and one
UnitIntegrated per hand-landed unit it closes, each printing its own line`. `reset_menu` drops its
`over_the_run_store_at` call, the menu's migration staying `cmd_reset`'s `migrate_identity_at`
(`src/cli/hygiene.rs:40`); its `--runs` line is
`contextgraph::REBUILD_OWED` when the graph owes its rebuild, as today, and otherwise the fixed text
`--runs: the context graph keeps every record, so nothing is prunable; \`rigger reset --runs\`
closes hand-landed units and removes a stale pruned copy`.

`Projector::rebuild` backs the shadow, stamped with the fold rule it was folded under
(`open_shadow`), up into the live file directly, with no pruned copy between. Removed, with every
reader: `Projector::prune`, `Projector::compact`, `count_prunable`, `prune_in`, `prune_run_closure`, `prune_a_copy`,
`superseded_edges_sql`, `PruneStats`, `Rebuilt::pruned` (`Rebuilt` keeps `log_held`),
`fold_source`'s gather flag, the `rebuild_run_closure` table and the cursor's `pruned_nodes` and
`reclaimed_edges` columns, `shadow_resumable`'s test for the gathered attribution,
`RUN_CLOSURE_TYPES`, `superseded_graph_nodes`, `superseded_edge_boundary`, `runs_menu_line`,
`pruned_line`, and `rigger setup`'s "from the rebuilt graph" line. `REBUILD_STATE` becomes
`rebuild_cursor (position)` alone; `DROP_REBUILD_STATE` drops `rebuild_cursor` and
`DROP TABLE IF EXISTS rebuild_run_closure`. Kept: `forget_stale_copy` and `pruned_copy` (an older
binary's stopped swap still leaves that file), `current_run_id` and `refuse_a_lossy_refold`. `PROJECTION_VERSION` becomes 8, its doc adding rule 8: no run-closure
prune, so a file folded before it lacks the closed runs' records and owes one cold rebuild, which
restores them. `RECORDS_ONLY_RULE` stays 7 and `RECORD_FOLD_RULES` stays 5..7, so a file at rule
7 or later is not compared by `refuse_a_lossy_refold`, its rebuild being the recovery.

**A RECORD WIDENS NO BLAST RADIUS.** `graph_tiered` (`crates/rigger-conductor/src/conductor/prompt_context.rs:148`)
and `seeded_subgraph` (:371), the one seeded traversal every grounding render reads, read their
subgraph through a new `ContextGraph::code_subgraph(seed, depth)`, which `Composed`
answers with the one `composed::subgraph` walk (`crates/rigger-domain/src/composed.rs:1692`) under
a flag: a decision, finding or lesson node the walk reaches is held with its live edges among the
ids the whole walk reaches, read once the walk ends, and the walk steps from it to nothing new.
`subgraph` passes the flag off, and U1 gives every test double of the `ContextGraph` interface a
`code_subgraph` answering as its `subgraph` does. `files_reachable` (`conductor.rs:10081`) crosses
no edge with a decision, finding or lesson end, so no file enters the radius, its precise tier or
its safe tier through a record, two files sharing a record never enter each other's radius
however many records the graph holds, and the subgraph holds the same files as over the same
graph without its records; a code edge still widens it. A record is not code a unit edits
through, so the safe view's contract (context-management addendum section 2.4) holds.

Every other reader keeps `subgraph`'s walk, which reaches every record about a reached file in
one hop, so a reply listing a subgraph's records bounds them through one function beside
`recency_by_own_edge` (`conductor.rs:9723`), `newest_records(g)`: the newest
`AROUND_GOVERNANCE_CAP` (10, moving there from `src/cli/graph.rs:129`) decision and finding nodes
by that recency, the id breaking a tie, and the count of the rest. `print_around_subgraph` prints
its capped section through it; the MCP `rigger_graph` `around` reply (`mcpserver.rs:676`) keeps
every other node, those records and the edges both of whose ends it keeps, and adds
`"records_not_shown": <n>`; and the dash's run snapshot (`build_graph_view`, `dash.rs:1446`,
read by `/api/state` and the export, whose events still carry the run's records) lists those
records, `GraphView` gaining `records_not_shown`, which Decision history prints as `+<n> more
decision(s)/finding(s) not shown`. The dash's `/api/graph` routes read the whole projection on
request, never on the poll, and keep their reads.

**ONE HOLDER PER ID.** With closed runs' records kept, a record id names one node across every run,
so `run::kept_holder` returns the latest record holding the id from any run, a lesson included, and
keeps its name; its doc says so. `refuse_another_authors_id` is otherwise unchanged: a record whose
id another seat's record holds is refused with today's message, a seat restating its own id is
accepted, and an emit with no `META_SPAWN` stamp is never refused. So a spawn restating an id an
operator's obligation holds is refused as any other seat's id is, while closing an obligation, an
unstamped emit, is unchanged.

**HISTORY ON EVIDENCE.** `rigger peers` (the CLI and the MCP `rigger_peers` tool, both through
`peers_json`) labels every record, a lesson included, LIVE or HISTORICAL, and a HISTORICAL label
carries its reason. A record is HISTORICAL when one of these holds, checked in this order, and
LIVE otherwise:
- (a) a DecisionMade recorded after the record, of whatever kind, has a `supersedes`, a JSON string,
  naming its id; reason `superseded by <id>`, naming the earliest such DecisionMade. A `supersedes` that is not a JSON string names
  nothing, and a decision naming its own id supersedes only its earlier records, never itself.
- (b) a later record of any kind carries its id; reason `restated later`.
- (c) it was recorded before the read's latest `RunStarted` (so a read holding none labels
  nothing by this rule); it names at
  least one location whose `file_of(referenced_id(location))` is a relative tree path (no leading
  `/`, no `\` and no `:` anywhere) that `in_scope` admits; and
  every such file is absent from the caller's tree; reason `its files are gone`. A record's
  locations are a decision's `governs` and a lesson's or finding's `about` and `file`
  (`Peer::SCOPE`, `about_and_file`).

The caller's tree is `code_view::Presence`, a new enum: `Listed(HashSet<String>)`, the paths
`head.view.files()` lists, or `Unchecked(String)`, the reason rule (c) cannot be read.
`Presence::of(Result<&Head, &str>)` is `Unchecked` with the error when the head did not open, with
`the worktree cannot be compared with the code view` when `head.compared` is `Uncomparable`, with
the `behind` text when `head.behind` is set, and with `the code view lists no file` when the view
lists none (the light lane's `open_head` view holds no file), and `Listed` otherwise. The view lists
every in-scope file of the head's tree (`advance.rs:227-243`), less the worktree's deleted files and
plus its untracked ones (`Merged::files`, `crates/rigger-store/src/code/overlay.rs:401`). Under
`Unchecked`, rule (c) labels nothing.

`Sidecar::ranked` takes `presence: &Presence` and `RankedPeer.live: Option<bool>` becomes
`label: Label`, `Label::Live` or `Label::Historical(String)` holding the reason. `Provenance` holds
the read's latest `RunStarted` position in place of the run attribution; `PeerDecision.live` is removed; the
superseding ids, the restated ids and the `RunStarted` position are gathered in one pass over the
run read before `Sidecar::read` (`sidecar.rs:279`) leaves obligations out, so a record an
obligation supersedes or restates reads HISTORICAL as the graph fold retires it, while the
obligation itself is in no peers list. Every before and after in rules (a), (b) and (c) and in
`Rank.earlier_run` compares `Event::position`, and the pass records positions, never indices into
the read's vector, which obligations leave shorter. `Rank.superseded` becomes `historical`, true for a HISTORICAL record, and `Rank` gains
`earlier_run` after it, true for a record before the read's latest `RunStarted`, so a sibling's
fresh record outranks every other unit's earlier-run LIVE record inside one reply. `peer_line` prints
`<kind> <id> | LIVE | ...` or `<kind> <id> | HISTORICAL: <reason> | ...` for every record.
`peers_json(peers, files, caller, presence)` adds `"absence_unchecked": "<reason>"` to the reply
under `Unchecked`, its reserve counting that key, and `cmd_peers` writes `absence unchecked:
<reason>` to stderr, so its stdout stays the record lines. `cmd_peers` builds its presence from
`site.tree().and_then(|t| open_head(&site, &t))` (`src/cli/mod.rs:2208`), so any failure to read
the caller's tree is `Unchecked` with its reason; `tool_peers` from `self.context`'s `head()`, and with no context wired
from `Unchecked("no code view is wired")`. The prompt-surface contracts `SPAWN_BOUND_RIGGER_PEERS`
and `LOOKUP_RIGGER_PEERS` (`crates/rigger-dash/src/prompt_surface.rs:24-32`) state the new line and
keep "then this run's" in the rank they describe. With U1's `kept_holder` and this block's
`Provenance`, `run::run_attribution`, `RunOf` and `RunOf::is_live` have no production reader; U5,
which needs both, removes them with their tests in `run.rs`.

**DIGESTS FOLD.** A digest is a DecisionMade whose body carries `distills`, a list of record ids.
The emit and fold DTO for DecisionMade (`crates/rigger-graph-sqlite/src/contextgraph/mod.rs`) gains
`#[serde(default)] distills: Vec<String>`, read through U3's `contextgraph::lenient_strings`, so
the fold accepts every payload it accepts today, and U3's emit guard refuses a `distills` that is
not a list of strings. The DecisionMade fold arm (`sqlite.rs:2934`)
adds a `DISTILLS` edge at `TIER_EXTRACTED` from the digest to each listed id other than the
digest's own whose decision, finding or lesson node a record of that id folded (a node whose attrs
carry `summary`), and makes no node
and no edge for any other id: an artifact's path, an unheld id, or a node `ensure_node` made only
for a `supersedes` reference. `REL_DISTILLS = "DISTILLS"` joins the relation constants in
`crates/rigger-domain/src/contextgraph.rs`. The fold's supersede update (`sqlite.rs:2974-2982`)
retires the superseded id's DISTILLS edges along with its GOVERNS edges, so a superseded digest
distills nothing in the graph. `PROJECTION_VERSION` becomes 9, its doc adding rule 9: a digest's
DISTILLS edges, so a file folded before it owes one cold rebuild. No file an older rule folded
holds a DISTILLS edge, so `RECORD_FOLD_RULES` stays 5..7 and its comparison still holds.

**ALTITUDE IN THE RANK.** `PeerDecision` gains `#[serde(default)] distills: Vec<String>`, read
through U3's `lenient_strings`, so such an event reads as no digest rather than dropping the record. `Rank` gains `altitude` after `earlier_run`, the first of these that holds: 0 for a LIVE
digest (a decision with a non-empty `distills`), 2 for a record a LIVE digest's `distills` names,
1 otherwise; a digest's own id in its `distills` names nothing. A record carrying `owed` is an
obligation whatever else it carries, so peers leaves it out, a digest included, and a `distills`
naming an id peers does not hold changes nothing in peers. So
within one ceremony class, one unit class, one label and one run class, a digest leads, then the undistilled
records, then the distilled sources; a source stays LIVE and readable. U5 adds that clause to
`SPAWN_BOUND_RIGGER_PEERS` and `LOOKUP_RIGGER_PEERS`, whose other text stays criterion 4's.

**THE UNDISTILLED INSTRUMENT.** `rigger peers --undistilled [<file>...]` reports what consolidation
owes, as a fixed function over the records and the caller's tree. It needs `Presence::Listed`, and
otherwise exits 1 with `peers --undistilled: absence unchecked: <reason>`. A file's group is its
undistilled records: every LIVE, non-ceremony record (`is_ceremony`, or a finding marked as a
sign-off) whose locations name the file, that is not a digest and that no LIVE digest's `distills`
names. A decision closing an obligation is an ordinary record, grouped and digested like any
other, and an obligation is in no group. A location names a file through `file_of(referenced_id(location))` over the record's
locations when that passes rule (c)'s relative-tree-path test, rule (c)'s reading and the one the
Goal's figures used; it is wider than `rigger peers
<file>`'s scope (`Peer::SCOPE` by `referenced_id` alone), so the group is what is recorded about
the file. A record naming several files sits in each of their groups and leaves all of them when
a LIVE digest names it. A line costs what `peers_json` charges it (its JSON string plus a comma),
through one helper `peer_line_cost` both call, and a group overflows when its lines cost more
than `PEERS_REPLY_BUDGET_BYTES` less the reserve of a reply holding no record.
- With no file, it prints one line per present in-scope file whose group overflows:
  `<file> | <n> undistilled record(s) | <bytes> bytes`, `<bytes>` being the sum of its group's
  `peer_line_cost`, sorted by `n` descending and then by path,
  or the one line `no file's undistilled records overflow one peers reply` when there is none.
- With files, for each named file in the given order it prints `file <file> | <n> undistilled
  record(s)` and then every record of its group in rank order, one `peer_line` each, with no reply
  budget; a named file the caller's tree does not hold prints `file <file> | not in the caller's
  tree`.

`undistilled_lines(peers, files, presence) -> Result<Vec<String>, String>` sits beside `peers_json`
in `mcpserver.rs` and `cmd_peers` prints it; the MCP `rigger_peers` tool gains no argument.

**THE CONSOLIDATOR IS A SKILL.** Consolidation is an operator-run skill, not a workflow stage:
`skill_registry` gains `SkillEntry { name: "rigger-consolidate-the-hive", body:
DocBody::Static(CONSOLIDATE_THE_HIVE_BODY) }`, rendered to
`skills/rigger-consolidate-the-hive/SKILL.md` and installed and shadowed as every skill is. Its
description: use after a run lands, or when `rigger peers --undistilled` lists a file. Its
procedure:
1. Remove each directory under `.rigger/tmp/consolidate/` whose `<unix-seconds>` is more than
   86,400 behind the time now, the reaper of an interrupted pass's directory that leaves a
   concurrent pass's alone, then run `rigger peers --undistilled` and stop when it prints the no-overflow line; on exit 1,
   stop, write no digest and report the printed reason.
2. Read the time as `<unix-seconds>` and the shell's process id as `<pid>`, once, write `rigger
   peers --undistilled <file>` for each listed file to
   `.rigger/tmp/consolidate/<unix-seconds>-<pid>/<path-slug>.txt`, `<path-slug>` being the file's
   position in the list from 1, a `-`, and the path with each `/` and `.` replaced by `-`, and dispatch one `lookup` helper per record id
   those files list, in parallel with at most 16 in flight, each returning that record's claim from `rigger_graph` `show
   <id>` and its locations from `rigger_graph` `around <id>` at depth 1, which reaches only the
   record's own files and the records that name it, in the record's words. The helpers read and never judge.
3. Dispatch the JUDGE section once per 100 records of a file's list, in list order, on the
   strongest model (`opus`) through the host's agent tool, with the helpers' returns for those
   records and, as the stated goals, the design-doc and spec nodes `rigger graph --around <file>`
   returns. It groups the claims that state one understanding, and for each group worth one it
   writes one digest, `<b>` numbering the batch from 1 and `<k>` counting its digests from 1, its `governs` listing `<file>` and
   every other file its sources name: `rigger emit DecisionMade
   '{"id":"digest-<path-slug>-<unix-seconds>-<pid>-<b>-<k>","summary":"<the understanding>","governs":["<file>"],"distills":[<source ids>]}'`.
   It may write one lesson for an understanding that holds beyond this project: `rigger emit
   LessonLearned '{"id":"...","summary":"...","about":["<file>"],"generalizes":true}'`, emitted
   before the digest of that understanding, which names that lesson's id in its `distills`, so the
   fold links it and no lesson the pass writes stays undistilled. It never
   supersedes, restates, deletes or rewrites a source; a group of one record, or one not worth a
   digest, gets nothing.
4. Dispatch the `verify` helper to rerun `rigger peers --undistilled` and report each listed
   file's count before and after and the files it still lists; on exit 1 it reports the printed
   reason.
5. Remove `.rigger/tmp/consolidate/<unix-seconds>-<pid>/`.

The skill body carries the step 3 DecisionMade payload in a fenced `json` block, the one example
its test emits. No `.claude/agents/` helper is added, because every spawn carries the helpers.

**SHIP CANDIDATES.** A lesson's body may carry `generalizes: true`: an understanding that holds
beyond this project. `playbooks::LessonEvent` gains `#[serde(default)] id: String` and
`#[serde(default)] generalizes: bool`, the latter read through `contextgraph::lenient_bool`, a `deserialize_with` reader in
`crates/rigger-domain/src/contextgraph.rs` that takes any non-bool as false, so a lesson whose
`generalizes` is not a bool still folds and distills, as no candidate. U3 adds it beside
`lenient_strings`, which takes any value other than a list of strings as empty, and adds
`refuse_a_mistyped_field` to the emit guard beside `refuse_a_record_naming_no_location`
(`contextgraph/mod.rs:216`), refusing a non-bool `generalizes` and a `distills` that is not a list
of strings, each read from the raw payload. `Playbook` gains `candidate: bool`, true when, for some
id among the lessons `distill` folds into it, that id's latest lesson in the log is folded into this
playbook and generalizes. `rebuild` writes `ships: candidate` in a candidate's
frontmatter and no such key otherwise. `rigger playbooks --ship-candidates` resolves and reads the
store as `--rebuild` does, writes no pool file, and prints `<id> | <summary>` per candidate in
`distill`'s order, or `playbooks: no lesson is a ship candidate`. Moving a candidate into the
binary is the operator's act.

**CONSTRAINTS WALK, decided.**
- *An older binary's pruned copy:* `forget_stale_copy` still removes `graph.db.pruned` at `reset
  --runs` and the next rebuild still removes its own; no new binary writes one.
- *A v7 graph, shadow or tail:* a file at 7 owes one cold rebuild (`OlderRule`); a shadow folded
  at 7 is discarded by `open_shadow`'s rule check and the log folded from its start; a live file a
  v7 rebuild swapped in still owing its tail carries rule 7, so it owes the cold rebuild, whose
  backup replaces its content whole, the old cursor columns and `rebuild_run_closure` with it.
- *Graph size:* keeping closed runs' records grows `graph.db` about tenfold, to about 25-30 MB at
  5d085690; the rebuild already folds every record into the shadow, so its time does not grow.
- *Grounding:* the grounding render holds each reached record with its edges among the reached
  nodes, so `recency_by_own_edge` dates it and the Full slice's decisions stay recency-capped
  (`write_capped_decisions`, `crates/rigger-conductor/src/conductor.rs:10216`): more held records
  lengthen no prompt.
- *Ids held by two seats:* 41 ids are held by two or more seats in the log; they stay as recorded,
  and only a new emit by another seat is refused.
- *A record naming no file:* 496 decisions, 925 findings and 128 lessons name no file location;
  rule (c) never labels them.
- *An active-run record about a file a sibling unit is creating:* rule (c) reads only records
  before the latest `RunStarted`, so it stays LIVE in every worktree.
- *An operator decision about a file not yet written:* it stays LIVE until a run starts, and then
  reads HISTORICAL until the file exists; accepted, since its reason names the absence.
- *An uncomparable, behind or empty view:* `absence_unchecked` names why, and rules (a) and (b)
  still label.
- *A restored file:* rule (c) reads the present tree, so a file restored by a revert makes its
  records LIVE again.
- *A payload the fold rejects:* 173 events at 5d085690 (`rigger validate`'s passed-over note),
  the one list-valued `supersedes` among them, fail the fold DTO's decode and are passed over as
  today (`PAYLOAD_REJECTED`), so `graph.db` never held them and no age forgets them; `rigger
  peers` reads them from the log, a list-valued `supersedes` naming nothing.
- *A decision superseding its own id:* 22 events in the log do; each supersedes the id's earlier
  records and stays LIVE itself in `rigger peers`, which reads its `governs` and `distills` from
  the log, while the fold's supersede update retires its graph edges as today; accepted, and U4
  leaves the update unbounded, since bounding it by position changes the edges a rule 5 to 7 file
  refolds to, so `refuse_a_lossy_refold` would refuse every such refold.
- *A digest source the fold never held:* an unfolded or rejected source gets no `DISTILLS` edge
  while `rigger peers` still counts it distilled from the log; accepted, since the graph holds no
  node for it to point at.
- *A location that is no tree path:* an absolute or backslash location, or one whose
  `file_of(referenced_id(location))` still holds a `:` (a URL, `lib/x.rs:12:5`, `lib/x.rs:fn_name`,
  `Cargo.toml:[deps]`), names no file for rule (c) or for the instrument's per-file grouping; a bare name such as `sqlite.rs` reads as a root-level path, so a record naming only it reads
  HISTORICAL when the root holds no such file; accepted, since `rigger peers` never scoped it to
  the nested file either.
- *Opening the head:* `rigger peers` opens the head through `open_head` as `rigger graph` does,
  which may advance the code store; accepted, since every graph read already pays it, and a behind
  view reads `Unchecked`.
- *An adopted attempt's records:* a unit carried over from an earlier run keeps records written
  before the latest `RunStarted`, so one about a file it is still creating reads `HISTORICAL: its
  files are gone` until the file lands; accepted, since the reason names the absence.
- *A digest naming an id recorded after it:* the fold links only ids it already holds, so the
  graph has no edge for it, while the sidecar reads `distills` from the log and ranks the source
  at altitude 2; accepted, since the skill writes a digest only after reading its sources and emits a lesson it
  writes before the digest naming it.
- *Argument limits:* a digest names at most 100 sources, about 4 KB of ids, under Windows' 32,767
  character command line and Linux's 128 KB argument, since the judge reads 100 records at a
  time; an understanding spanning more takes several digests.
- *Concurrent digests:* two passes over one file write two digests; both are LIVE and both distill
  their sources. A restated digest id makes the earlier record HISTORICAL by rule (b), so its
  sources return to the group unless the later one names them.
- *A digest's sources superseded:* the digest stays LIVE until evidence about it says otherwise; a
  digest is a decision like any other.
- *A restated digest dropping a source:* the fold keeps the earlier DISTILLS edge, as it keeps an
  earlier GOVERNS edge; the sidecar reads the latest record's `distills`.
- *Cold start:* an empty log has no group; under `Listed` the instrument prints the no-overflow
  line, and otherwise it exits 1 with the `Unchecked` reason.
- *Cross-platform:* the presence read is the code store's own interface; the skill runs `rigger`
  commands and the host's own file and shell tools, `<pid>` being the shell's process id (`$$` in a
  POSIX shell, `$PID` in PowerShell).

**STATE PLACEMENT.** Every record, digest and DISTILLS link is a log event folded by the
projection; supersession by `supersedes` stays the graph's `valid_to`; the HISTORICAL label is
computed at each read from the read's records and the caller's tree, and stored nowhere. A cached
list of absent files, a stored label or a marker of consolidated files is NOT an implementation.

**OUT OF SCOPE.** Spec 25's finding disposition; spec 114's archive; a rename successor for a moved
file (a moved file's records read HISTORICAL until restated against the new path); digests of
digests; the conductor's grounding slices beyond the one `code_subgraph` read U1 gives
`graph_tiered` and `seeded_subgraph`. Spec 27's automatic consolidation by age is superseded
by this spec, and U6 removes `specs/27-consolidation-distiller.md` (git keeps it).

## Global constraints

- No new event type, one new relation (`DISTILLS`), no new dependency.
- The log is persistence and the graph is understanding: no unit deletes a record from the graph.
- The consolidator judges abstraction only: it never supersedes, restates, deletes or rewrites a
  source.
- Judgment runs on the strongest model; the fan-out helpers only read; the `verify` helper reruns
  the instrument; gap detection is the instrument, never a model's report.
- Language and process agnostic: the skill is consumer-overridable guidance, no stage is added to
  any workflow, and no rule names a language.
- Cross-platform: every OS facility is behind its existing interface.
- Each unit rewrites, in the same commit, every document sentence its change falsifies (DOCUMENT
  EDITS).
- Hyphens, not em dashes.

## Done when

- [ ] a test in `tests/cli.rs` proves RESET KEEPS EVERY RECORD: over a store holding a closed run's decision and finding, an active run's decision and a lesson, `rigger reset --runs` leaves all four in `graph.db` (`rigger graph --show` of the closed run's decision prints it with no logged-site note), prints the fixed closing line, and `rigger reset` with no flag prints the fixed `--runs` menu line.
  This criterion OWNS `reset_runs`, `reset_menu`, the removed prune readers and `src/main.rs`'s `reset --runs` usage; the rebuild is criterion 2's, NOT this one's.
- [ ] a test in `crates/rigger-graph-sqlite/src/contextgraph/sqlite.rs` proves A REBUILD KEEPS EVERY RECORD: `Projector::rebuild` over a log holding a closed run's decision and finding swaps in a file holding both at `PROJECTION_VERSION` with no pruned copy written, and a file stamped 7 owes one rebuild.
  This criterion OWNS the rebuild's swap, `REBUILD_STATE`, rule 8 and `rigger setup`'s rebuild lines; `reset --runs` is criterion 1's, NOT this one's.
- [ ] a test in `crates/rigger-dash/src/mcpserver.rs` proves ONE HOLDER PER ID: an id an implement seat recorded in a closed run is refused to a review seat in the active run with today's message, the implement seat restating it is accepted, an unstamped emit of it is accepted, and an id whose latest record a review seat wrote after an implement seat's record of it is refused to the implement seat.
  This criterion OWNS `kept_holder`; the emit refusal's message is unchanged and NOT this one's.
- [ ] a test in `crates/rigger-driver/src/sidecar.rs` proves HISTORY ON RECORDED EVIDENCE: over a log whose first two records are obligations, under `Presence::Unchecked`, a decision a later `supersedes` names reads `HISTORICAL: superseded by <id>`, a decision whose `supersedes` names its own id reads LIVE while its earlier record reads `HISTORICAL: superseded by <id>`, a list-valued `supersedes` names nothing, an earlier record of a restated id reads `HISTORICAL: restated later`, a closed run's lesson and finding read LIVE, the HISTORICAL records rank below the LIVE ones, and a closed run's LIVE decision naming two of the files ranks below an active-run decision naming one, recorded directly after the `RunStarted`.
  This criterion OWNS rules (a) and (b), `Label`, `Rank.historical`, `Rank.earlier_run`, `peer_line`'s label and the two prompt-surface contracts; rule (c) is criterion 5's, NOT this one's.
- [ ] a test in `tests/cli.rs` proves HISTORY ON A GONE FILE, IN THE CALLER'S TREE: over a git fixture with `gone.rs` and `kept.rs` committed and `gone.rs` then deleted in the worktree, and a log whose first two records are obligations, `rigger peers` and the MCP `rigger_peers` tool both label a decision governing `gone.rs:3` alone LIVE before any `RunStarted` and `HISTORICAL: its files are gone` once one is recorded, and LIVE a decision recorded before that `RunStarted` governing both files, one governing only `.hidden/x.rs`, one governing only `/abs/gone.rs`, one governing only `lib/x.rs:3:5` and an active-run decision governing `gone.rs` recorded directly after the `RunStarted`; after `gone.rs` is restored the first reads LIVE; and on a build without the `symbols` feature the first reads LIVE, the CLI writes `absence unchecked: the code view lists no file` to stderr and the tool's reply carries that reason under `absence_unchecked`.
  This criterion OWNS rule (c) and the two surfaces' presence wiring; `Presence::of` is criterion 12's, NOT this one's.
- [ ] a test in `crates/rigger-graph-sqlite/src/contextgraph/sqlite.rs` proves A DIGEST FOLDS ITS DISTILLS EDGES: a DecisionMade whose `distills` names a held decision, a held finding, an unheld id, a governed file's path and its own id folds two `DISTILLS` edges and no node for the unheld id; a later DecisionMade superseding it retires its `DISTILLS` and `GOVERNS` edges; the file is at `PROJECTION_VERSION` 9; and `check_emit` refuses a `distills` that is not a list of strings.
  This criterion OWNS the DTO field, the fold edge, the supersede update's DISTILLS retirement, `REL_DISTILLS` and rule 9; the emit guard is criterion 9's, NOT this one's.
- [ ] a test in `crates/rigger-driver/src/sidecar.rs` proves ALTITUDE ORDERS THE PEERS RANK: among LIVE, non-ceremony records of one file, a digest naming its own id among its sources ranks first, an undistilled record next and a record the digest names last, a decision whose `distills` is a string ranks as an undistilled record, and a HISTORICAL digest raises nothing and lowers none of its sources.
  This criterion OWNS `PeerDecision.distills`, `Rank.altitude`, the two prompt-surface contracts' altitude clause and the removal of `run_attribution`, `RunOf` and `RunOf::is_live`.
- [ ] a test in `tests/cli.rs` proves THE UNDISTILLED INSTRUMENT: over a git fixture holding no record, `rigger peers --undistilled` prints `no file's undistilled records overflow one peers reply`; after 120 records with 480-byte summaries about `big.rs` (one also naming `small.rs`), 90 about `mid.rs`, two more about `small.rs`, and about `big.rs` a ceremony record, a sign-off finding and a decision a later one naming no file supersedes, it prints `big.rs | 120 undistilled record(s) | <bytes> bytes` and then `mid.rs | 90 undistilled record(s) | <bytes> bytes`; with `big.rs` named it prints `file big.rs | 120 undistilled record(s)` and 120 record lines, with `small.rs` named `file small.rs | 3 undistilled record(s)`, and with `gone.rs` named `file gone.rs | not in the caller's tree`; after a digest naming 60 of the `big.rs` records, the shared one among them, it prints `file big.rs | 60 undistilled record(s)` and 60 record lines and `file small.rs | 2 undistilled record(s)`, and with no file it lists only `mid.rs`; and on a build without the `symbols` feature it exits 1 with `peers --undistilled: absence unchecked: the code view lists no file`.
  This criterion OWNS `undistilled_lines`, `peer_line_cost` and `src/main.rs`'s `peers` usage.
- [ ] a test in `tests/cli.rs` proves A GENERALIZING LESSON IS MARKED: `rigger emit LessonLearned` with `"generalizes":"yes"` and `rigger emit DecisionMade` with `"distills":"d-1"` each exit non-zero and append nothing; after a lesson with `"generalizes":true`, a plain lesson, a plain lesson and a later generalizing one sharing a third summary, and a lesson appended straight to the log with `"generalizes":"yes"` are recorded, `rigger playbooks --rebuild` writes `ships: candidate` in the first's and the shared summary's pool files and no `ships` key in the plain one's or the appended one's, which still gets its pool file.
  This criterion OWNS `LessonEvent.id`, `LessonEvent.generalizes`, `Playbook.candidate`, the frontmatter key, `lenient_bool`, `lenient_strings` and `refuse_a_mistyped_field`.
- [ ] a test in `tests/cli.rs` proves SHIP CANDIDATES ARE LISTED: `rigger playbooks --ship-candidates` prints `<id> | <summary>` for each of the two candidates, in summary order, in a store holding two generalizing lessons and a plain one, and writes no file under `.rigger/playbooks/`, and prints `playbooks: no lesson is a ship candidate` over a store holding neither.
  This criterion OWNS the flag in `cmd_playbooks` and `src/main.rs`'s `playbooks` usage.
- [ ] a test in `tests/cli.rs` proves THE CONSOLIDATOR'S DIGEST EMPTIES ITS GROUP: the fenced `json` example in `rigger-consolidate-the-hive`'s registry body, with its placeholders filled for a fixture file's group of three records, emitted through `rigger emit DecisionMade`, folds three `DISTILLS` edges, and `rigger peers --undistilled <file>` then prints `0 undistilled record(s)` for that file; and the registry test in `docs.rs` lists 11 entries including `rigger-consolidate-the-hive`.
  This criterion OWNS the skill body, its registry entry and its committed render.
- [ ] a table test in `crates/rigger-domain/src/code_view.rs` proves THE CALLER'S TREE IS LISTED OR NAMED UNCHECKED: `Presence::of` maps a head that did not open, an uncomparable worktree, a behind view, a view listing no file and a view listing files to `Unchecked` with the error, `the worktree cannot be compared with the code view`, the `behind` text and `the code view lists no file`, and to `Listed` with the view's paths.
  This criterion OWNS `Presence` and `Presence::of`; rule (c) is criterion 5's, NOT this one's.
- [ ] a test in `crates/rigger-domain/src/composed.rs` proves A RECORD WIDENS NO BLAST RADIUS: over a graph where a decision governs `a.rs` and `x.rs`, a finding and a lesson are each about `a.rs` and `c.rs`, an `EXTRACTED` code edge joins `a.rs` to `d.rs`, and a member of `a.rs` calls `run` in `x.rs`, `code_subgraph` from `a.rs` at depth 2 holds the `a.rs` and `d.rs` file nodes and `run` and no `x.rs` or `c.rs` node, the same files as over that graph without its records, and the decision's edge to `a.rs` and none to `x.rs`, while `subgraph` from `a.rs` at depth 2 still holds `x.rs`.
  This criterion OWNS `code_subgraph`, the walk's record flag, `files_reachable`'s record rule, which its re-pinned tier test in TEST DISPOSITIONS proves, and `graph_tiered`'s and `seeded_subgraph`'s reads.
- [ ] a test in `crates/rigger-dash/src/mcpserver.rs` proves A GRAPH REPLY BOUNDS ITS RECORDS: over a graph where 12 decisions govern `a.rs`, the `rigger_graph` `around a.rs` reply holds the `a.rs` node, the 10 newest decisions, no edge from the two oldest and `"records_not_shown": 2`, and `dash::build_state` over that graph lists the same 10 decisions with `records_not_shown` 2.
  This criterion OWNS `newest_records`, the cap's move, the `around` reply's bound and the snapshot's bound; `print_around_subgraph`'s output is unchanged and NOT this one's.
- [ ] `.rigger/gates/lanes.sh` runs green for both feature lanes on the finished tree, verified by `sh .rigger/gates/lanes.sh no-default` and `sh .rigger/gates/lanes.sh core` each exiting 0. This criterion OWNS only the lanes; every behaviour is criteria 1 to 14's, NOT this one's.

## Notes

**TEST HOMES.** Criteria 5, 8 and 11 run their symbols-lane assertions under
`#[cfg(feature = "symbols")]` and their light-lane assertions under `#[cfg(not(feature =
"symbols"))]`; criterion 11 is symbols-lane only, its instrument refusing on the light lane by
criterion 8. Every criterion 8 fixture record carries a 480-byte summary. Criterion 9's emitted
lessons carry an `about`, so U3's `refuse_a_mistyped_field` refuses them, not
`refuse_a_record_naming_no_location`. Criterion 6's refusal leg cross-checks criterion 9's guard
and is not a second home for it.

**Units.**

| Unit | Criteria | Needs | Estimated added lines |
|---|---|---|---|
| U1 forgetting ends | 1, 2, 3, 13, 14 | none | 1100 |
| U2 history on evidence | 4, 5, 12 | none | 950 |
| U3 ship candidates | 9, 10 | none | 320 |
| U4 digests fold | 6 | U1, U3 | 400 |
| U5 altitude and the instrument | 7, 8 | U1, U2, U3 | 850 |
| U6 the consolidator skill | 11 | U4, U5 | 350 |

**Landing order.** U1 and U2 both edit `sidecar.rs` (U1 only `LOGGED_SITE_NOTE` at :39 and the `site_of` doc at :293-297 that
cites the prune, which U2 leaves as it is; U2 :180-285 and :371-444), `tests/cli.rs` and `tests/compaction_generations_periphery.rs`, each in
different tests but one; U1's edits in `mcpserver.rs` are the emit-refusal tests (:1571-1666), the
`around` reply (:676-697) and criterion 14's test after criterion 3's, and U2's the peers tests and `peer_line`. The one test both re-pin,
`a_log_that_never_started_a_run_is_rebuilt_and_reset_without_pruning_anything`
(`tests/compaction_generations_periphery.rs:5492`), is split by line: U1 re-pins its rebuild,
menu and reset expectations and keeps its name; U2 re-pins only its `decision_lines(&peers)`
expectation, to `decision d-old | HISTORICAL: superseded by d-new | s`. U4 and U5 edit different
DTOs: U4 the fold DTO in `crates/rigger-graph-sqlite`, U5 `PeerDecision` in
`crates/rigger-driver`; `src/cli/prime.rs:197`'s `PeerDecision` literal drops `live` in U2 and
gains `distills` in U5. Each new `tests/cli.rs` test sits directly after a test its own unit owns,
so no two units add at one place: criterion 1's replaces
`reset_runs_prunes_dead_runs_from_the_graph_keeping_lessons_active_run_and_reused_ids` (:554);
criteria 9 and 10 follow `playbooks_rebuild_distills_the_lesson_log_into_a_deduped_pool` (:314);
criterion 5's follows `a_record_citing_lines_of_a_file_is_about_that_file_in_peers_and_the_graph`
(:414); criterion 8's follows criterion 5's; criterion 11's follows criterion 8's. Criterion 13's
test follows `subgraph_is_one_bfs_over_both_halves` in `composed.rs`, which no other unit edits.

**TEST DISPOSITIONS.** Each test below re-pins in the unit named, to the behaviour this spec
states:
- U1: `tests/reset_menu.rs` (:90, :138); `tests/reset_menu_identity_migration_periphery.rs` (:82
  drops its `--runs: 1 dead-run node(s)` assertion and keeps the `--derived` line as its proof of
  the migration); `tests/cli.rs` (:659
  `reset_runs_prunes_dead_runs_from_the_graph_keeping_lessons_active_run_and_reused_ids`, :774,
  :947, :1023, :1052), its `projector_compact_returns_the_on_disk_bytes_reclaimed_and_never_changes_a_query`
  (:1094) removed; `tests/common/cli.rs` `pruned_from_the_rebuilt_graph` (:1712)
  removed with its 13 uses; `tests/compaction_generations_periphery.rs` (:713, :4821, :4957,
  :5133, :5269, :5324, and :5492 as the landing order splits it); `hygiene.rs` `runs_menu_line_names_the_measured_counts_and_the_flag`
  (:2023) removed; `run.rs` `the_run_closure_rule_reads_only_the_run_closure_types` and
  `a_log_without_a_run_boundary_has_nothing_dead` (:979) removed; `sqlite.rs` :3973, :4058, :4124,
  :5871 and `a_rebuild_interrupted_in_its_swap_resumes_its_unpruned_shadow_to_the_cold_graph`
  (:5718) re-pinned to the unpruned `Rebuilt { log_held }`, :5718 dropping its prune oracle and its
  `pruned` leg so its kept ids are the cold rebuild's whole record set, and
  `a_rebuild_applies_the_run_closure_prune_before_its_swap_even_when_resumed` (:5598), the helper
  `reset_runs_leaves` (:5677), :6099 and `a_compaction_reports_only_the_bytes_the_file_lost_on_disk`
  (:3850) removed; `conductor/tests.rs`
  `confidence_tier_radius_splits_the_one_edge_set_into_extracted_precise_and_structural_safe`
  (:31019) pushes onto its own graph a decision node governing `combat.rs`, `physics.rs` and
  `legacy.rs` through `TIER_EXTRACTED` edges, as the `DecisionMade` fold writes them, its precise
  and safe sets unchanged, which a walk crossing the record widens to all three files, and
  `decisions_prompt_injection_is_capped_under_budget_with_elision_note` (:7276) stays as it is, the
  proof that the Full slice keeps the newest decisions through `code_subgraph`; `mcpserver.rs` :1571, :1625, :1638
  `only_a_live_holder_or_a_lesson_refuses_an_id`, :1660, and :3064-3111's note literal;
  `tests/reset_derived_compaction_periphery.rs` :940's note literal; `docs.rs`
  `discipline_carries_graph_hygiene_pre_run_reset` (:1724) and
  `discipline_names_reset_derived_as_the_event_logs_own_prune` (:1846).
  `hygiene.rs`
  `superseded_graph_nodes_drops_dead_runs_and_preboundary_keeping_lessons_active_and_reused_ids`
  (:1100) and `superseded_edge_boundary_is_the_active_runs_start_or_none_without_a_run` (:1149)
  removed, and `the_denoise_leaves_metrics_run_pruning_and_blast_radius_unaffected` (:1207)
  re-pinned without its prune leg. `tests/event_classes_are_one_table.rs` drops its
  `RUN_CLOSURE_TYPES` import (:21) and that set's place in `cross_run_types`' chain (:130), the set
  of types the test names staying the same, and its two doc comments (:124, :134) say three
  cross-run lists.
- U2: `tests/one_shot_reads_periphery.rs` (:413, :1287, :1340); `tests/compaction_generations_periphery.rs`
  :5492's peers expectation; `mcpserver.rs` :1240
  `the_mcp_tools_read_the_run_from_its_boundary_and_the_carry_over_by_type`, :1855
  `peers_json_core_matches_the_mcp_tool` and :2189-2218; `tests/compaction_generations_periphery.rs`
  :5370; `tests/cli.rs`
  `peers_of_six_hot_files_keeps_the_newest_under_the_shared_budget_through_the_cli_and_the_tool`
  (:217) and `a_record_citing_lines_of_a_file_is_about_that_file_in_peers_and_the_graph` (:414, its
  lesson line gaining `| LIVE |`); `sidecar.rs` `the_sidecar_reads_the_run_from_its_boundary_and_the_carry_over_by_type`,
  `ranked_ids` (:753) and the tests reading `PeerDecision.live` (:453, :805); `conductor/tests.rs` :7467
  `grounding_still_surfaces_a_prior_run_decision_that_peers_labels_historical`, part (b) re-pinned to
  a `supersedes` and its run-attribution read (:7513-7517) dropped.
- U5: `run.rs`' tests of `run_attribution` and `RunOf` (:838-886, :1007-1013) removed with them.
- U6: the `docs.rs` registry test's 10 entries become 11, and every list of the registry's skills
  the tree pins; `src/cli/mod.rs` gains a row `("rigger-consolidate-the-hive", &["peers", "graph",
  "emit"])` after `spec_preflight_skill_references_only_real_subcommands`; `tests/spec_lint.rs`
  `spec_lint_self_clean_over_the_committed_corpus` (:1870) re-pins its corpus totals without spec
  27.

**DOCUMENT EDITS.** U1: `docs.rs` :237-251 (Graph hygiene before a large run), :278-286, :955-961
(rigger-reset-store) and :1038-1044 (rigger-build-graph), and their renders in
`skills/using-rigger/SKILL.md`, `skills/rigger-reset-store/SKILL.md`,
`skills/rigger-build-graph/SKILL.md` and `docs/handbook/using-rigger.md`; `src/main.rs` :310-324;
`docs/architecture-addendum-the-code-store.md` :1299; `docs/architecture-addendum-pit-of-success.md`
section 6.1, :543-544 and :562-563; `docs/architecture-addendum-context-management.md` lines 28-31,
53, 81, 89-95, 97-123 (the radius crosses no record), 170-179 and 484-485; `confidence_tier_radius`'s doc at `conductor.rs` :10019-10021 and `ContextGraph::subgraph`'s at
`crates/rigger-domain/src/contextgraph.rs` :1094-1097 (the radius reads `code_subgraph`); the
comments at `mcpserver.rs` :634-636 (`logged_site`'s, keeping its obligation clause) and `src/cli/graph.rs` :244-248; `pay_owed_rebuild`'s doc at `src/cli/setup.rs` :1442-1444; `docs.rs` :504-507 and its render
`skills/planning-a-spec/SKILL.md` :65; `docs/architecture-addendum-the-owned-store.md` :358; `LOGGED_SITE_NOTE` (`sidecar.rs:39`) becomes `read from the event log: the
graph does not hold this record`. U2: `docs/architecture-addendum-pit-of-success.md` section 6.2 and
`docs/architecture-addendum-grounding-as-tool.md` section 2.4. U4: `docs/architecture-addendum-the-code-store.md` :1251-1257 and its diagram at :1301-1312
(DISTILLS joins the record edges) and the `RECORD_FOLD_RULES` doc at `sqlite.rs` :1797-1808. U5:
`src/main.rs` :302, `crates/rigger-domain/src/metrics.rs` :697, :908-911 and :2312-2343,
`crates/rigger-store-sqlite/src/run_store.rs` :3-5, and the two prompt-surface contracts' altitude
clause. U6: `docs/plans/0003-context-management.md`'s mentions of spec 27 (:50, :67, :120, :133). U3: `src/main.rs` :252.

**Measured at 5d085690.** A record's latest event per kind and id, less those a later string
`supersedes` names: 14,699 decisions, 9,589 findings, 327 lessons. 16,677 DecisionMade events
(16,194 ids); 167 `RunStarted`; about 37% of decisions are ceremony; 1,661 string-valued and 1
list-valued `supersedes`. Groups by present file: 605 files; `src/main.rs` 4,229 records,
`tests/cli.rs` 2,267, `sqlite.rs` 1,214, `conductor.rs` 786; 78 groups over 40,000 bytes of
`peer_line`, the smallest holding 77 records. At 282d1cbd0, `graph.db` holds 657 decision nodes. The Goal's
figures after the first consolidation pass are the operator's to read and no unit's to prove.
