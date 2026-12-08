# 145 - a record reads historical only on evidence

## Goal

`rigger peers` (the CLI and the MCP `rigger_peers` tool, both through `peers_json`) labels each
decision and finding LIVE or HISTORICAL by run: a record before the read's latest `RunStarted` reads
HISTORICAL, and a lesson carries no label. Each new run turns every standing ruling HISTORICAL, so an
agent discounts a decision that still holds, while a decision a later one superseded inside the
active run reads LIVE.

This spec labels a decision and a lesson on recorded evidence alone: a later decision superseded
it, or a later record restated its id. A decision or lesson with no such evidence reads LIVE,
whichever run recorded it. A finding, the review of one run's diff, takes the same evidence first
and otherwise reads HISTORICAL once a later run starts, as it does today. The run boundary stays in
the rank, below the label, so a fresh sibling's record still outranks an earlier run's decision.

## Design

**EXISTING MECHANISMS JOINED, decided here so no unit adds a parallel one.**

- Run read (`read_run`, `crates/rigger-domain/src/run/read.rs:69`): unchanged. It reads from the
  latest `RunStarted`; the gather pass takes the position of the latest `RunStarted` the read holds.
- Side-car read (`Sidecar::read`, `crates/rigger-driver/src/sidecar.rs:279`): it gathers the
  evidence in one pass before `obligations::is_obligation` leaves obligations out.
- Peer decode (`Peer`, `Peer::collect`, `sidecar.rs:85`, `:112`): the pass counts a record only when
  it decodes as its kind's peer type. `PeerDecision`'s `collect` override (`:135`) is removed, and
  `PeerDecision` gains no `supersedes` field.
- Supersession (`contextgraph::superseded`, `crates/rigger-domain/src/contextgraph.rs:716`): the
  pass reads `supersedes` from the payload as a JSON value; a string goes through `superseded`, and
  any other value names nothing.
- Peer line (`peer_line`, `crates/rigger-dash/src/mcpserver.rs:982`): it prints the label.
  `peers_json`, `peers_reply`, `cmd_peers` and `tool_peers` keep their signatures.
- Rank (`Rank`, `rank_into`, `sidecar.rs:248`, `:388`): `superseded` becomes `historical`, and
  `earlier_run` follows it.

**MECHANISMS CONSIDERED AND NOT USED.**

- The fold's payload check (`check_fold_payload`,
  `crates/rigger-graph-sqlite/src/contextgraph/mod.rs:133`): `rigger-driver` does not depend on
  `rigger-graph-sqlite`. The pass decodes with the peer types instead, so a payload the fold
  rejects but the peer type decodes still counts as evidence. That divergence is accepted.
- The run attribution (`run::run_attribution`, `RunOf`, `crates/rigger-domain/src/run.rs:319`,
  `:343`): it keys records by run id, not position. It stays for its other readers (`kept_holder`,
  `superseded_graph_nodes`, `src/cli/hygiene.rs`); only the side-car stops reading it. The
  run-closure prune (`superseded_graph_nodes`, `run.rs:514`) stays run-attributed, so after a cold
  rebuild or `rigger reset --runs` an earlier-run decision peers reads LIVE is absent from
  `graph.db`, grounding and the dash; that divergence is accepted.
- A `graph.db` read: peers reads the log, and the graph keeps folding as it does today. No
  `PROJECTION_VERSION` change. The graph's `SUPERSEDES` edge and its GOVERNS invalidation are blind
  to position and read a self-naming `supersedes` as superseding, so in the self-named and
  restated-after corners the dash and grounding differ from peers' label; that divergence is
  accepted.
- An emit guard on `supersedes`: `check_emit` already refuses a non-string `supersedes` through
  `check_fold_payload` (`mod.rs:183`), so rule (a)'s "names nothing" covers only a record that
  predates the guard or was written to the store directly. No refusal is added.
- Spec 25's disposition of a finding (`Adjudication.discarded`,
  `crates/rigger-domain/src/spawn.rs:447`, and `UnitIntegrated` after `upheld`,
  `invalidate_finding_edges`, `crates/rigger-graph-sqlite/src/contextgraph/sqlite.rs:3208`):
  `read_run` carries neither `SpawnResult` nor `UnitIntegrated` across runs (`CARRY_OVER_TYPES`,
  `run/read.rs:24`), and rule (c) already answers for an earlier run's finding. Within the active
  run a dispositioned finding reads LIVE, as it does today.

**THE RULES.** A record is HISTORICAL when one of these holds, checked in this order, and LIVE
otherwise:
- (a) a DecisionMade recorded after the record, of whatever kind, has a `supersedes` naming its id;
  reason `superseded by <id>`, naming the earliest such DecisionMade. Rule (a) reads a lesson's id
  exactly as it reads a decision's or a finding's. A decision naming its own id supersedes only its
  earlier records, never itself.
- (b) a later record of any kind carries its id; reason `restated later`.
- (c) the record is a finding recorded before the read's `RunStarted`; reason `recorded before
  this run`. A read holding no `RunStarted` labels nothing by this rule.

A record carries an id when its own `id` field equals it; no other field is read for (b). A later
record counts only when it decodes as its kind's peer type, the decode `Peer::collect` uses. An
empty id is never evidence and takes no label from (a) or (b). A same-id record by any author
counts under (b), matching the graph's one node per id, and the emit guard's run-attributed freeing
of an earlier run's id (`refuse_another_authors_id` over `run::kept_holder`) is accepted as it is.

**ONE GATHER PASS, BY POSITION.** `Sidecar::read` walks the run read once before it leaves
obligations out. It records, for each id, the superseding DecisionMade ids with their positions and
the latest position of any record carrying the id, plus the position of the latest `RunStarted` the
read holds, the boundary `run::current_run` folds to. Every before and after in the rules and in
`Rank.earlier_run` compares `Event::position` (`crates/rigger-domain/src/eventstore.rs:112`), never
an index into the read's vector, which leaving obligations out makes shorter. An obligation is
evidence: a record an obligation supersedes or restates reads HISTORICAL, while the obligation
itself is in no peers list. `Provenance` (`sidecar.rs:180`) and `PeerDecision.live` are removed.

**THE RANK AND THE LINE.** `RankedPeer.live: Option<bool>` becomes `label: Label`, a new enum in
`sidecar.rs`: `Label::Live` or `Label::Historical(String)`, holding the reason. `Rank` becomes
`ceremony, other_unit, historical, earlier_run, files_named, at`. `historical` is true for a
HISTORICAL record. `earlier_run` is true for a decision or finding recorded before the read's
`RunStarted` and false for a lesson, so a lesson ranks as this run's record does, and a sibling's
fresh record outranks every other unit's earlier-run LIVE decision in one reply. `at` keeps its
index, which orders as position does.

`peer_line` prints `<kind> <id> | LIVE | ...` or `<kind> <id> | HISTORICAL: <reason> | ...` for
every record. The prompt-surface contracts (`crates/rigger-dash/src/prompt_surface.rs:24-32`) state
that line, `<kind> <id> | LIVE|HISTORICAL: <reason> | [by <reviewer> | ]<summary>`, and the rank in
`Rank`'s order. `SPAWN_BOUND_RIGGER_PEERS` reads "best first: your own unit's records, then LIVE
before HISTORICAL, then this run's records and every lesson, then those naming more of `files`,
then the newest, with reviewer verdicts last". `LOOKUP_RIGGER_PEERS` reads "best first: LIVE before
HISTORICAL, then this run's records and every lesson, then those naming more of `files`, then the
newest, with reviewer verdicts last".

**TEST DISPOSITIONS.** These re-pin to the behaviour this spec states.
- `sidecar.rs`: `the_sidecar_reads_the_run_from_its_boundary_and_the_carry_over_by_type` (:442)
  maps decisions by id alone, its doc saying every decision and lesson without evidence reads LIVE;
  `assert_ranked` (:811) maps labels through `ranked_ids` (:753), `d-prior` and `l-a` LIVE, every
  order unchanged.
- `mcpserver.rs`: in `the_mcp_tools_read_the_run_from_its_boundary_and_the_carry_over_by_type`
  (:1240) the lesson gains `| LIVE |`, `d-a` reads LIVE above `f-b`, and `f-b` reads `HISTORICAL:
  recorded before this run`; `peers_json_core_matches_the_mcp_tool` (:1855) pins the lesson's `|
  LIVE |`; the `peer` helper (:2189) takes a `Label`; the doc of
  `the_peers_reply_leaves_out_every_obligation_and_the_by_id_read_keeps_one` (:1905) reads LIVE; the
  doc of `only_a_live_holder_or_a_lesson_refuses_an_id` (:1634) calls its rule a live holder by run
  attribution, separate from the peers label.
- `tests/common/fixtures/obligations.rs`: `PEER_LOG_LINES` reads `decision d-old | LIVE | d-old`,
  still last, and its doc and `peer_log`'s say so; so does every test doc describing it.
- `tests/cli.rs`: :217 reads `decision d-old | LIVE | the prior run's ruling`, its doc (:208-215)
  saying so; :414's lesson line gains `| LIVE |`; `seed_hot_files`' doc (:166) drops "HISTORICAL
  once the run starts".
- `tests/one_shot_reads_periphery.rs`: :413 reads as the mcpserver test at :1240 does, its comment
  (:422-423) saying so; :1287 and :1340 read every earlier-run decision LIVE, their assertion
  messages giving evidence, not the run, as the reason.
- `tests/compaction_generations_periphery.rs`: :5370 is THE SURFACES LABEL ON EVIDENCE's test;
  :5492 reads `decision d-old | HISTORICAL: superseded by d-new | s`, its doc stating the prune's
  answer and peers' answer as two answers.
- `crates/rigger-conductor/src/conductor/tests.rs`:
  `grounding_still_surfaces_a_prior_run_decision_that_peers_labels_historical` (:7467) drops its
  part (b) and is renamed `grounding_surfaces_a_prior_run_decision`, its comments describing only
  grounding's cross-run surface of the decision.
- `src/cli/prime.rs` (:197): the test literal drops `live`.

**DOCUMENT EDITS.** In the same commit as the change each one describes:
- `docs/architecture-addendum-pit-of-success.md` §6.2: its Problem paragraph says a label by run
  reads a standing ruling HISTORICAL once a new run starts and a superseded one LIVE inside the run;
  its Fix paragraph states the three rules, the lesson's label, and the run boundary kept in the
  rank; its _Code_ line names `sidecar.rs`. The §7 bullet on §6.1 and §6.2 says §6.2 labels on
  evidence and shares no attribution with §6.1.
- The doc comments of `PeerDecision`, `RankedPeer`, `Rank`, `Sidecar::read`, `Sidecar::ranked`,
  `peers_json` and `peer_line` state the label on evidence. `RunOf`'s docs (`run.rs:316-317`,
  `:325`, `:337-339`) stop naming `rigger peers`. The doc of `SPAWN_BOUND_RIGGER_PEERS`
  (`prompt_surface.rs:24-25`) says the spawn's own unit's records rank first, then LIVE ones, and
  the doc of `LOOKUP_RIGGER_PEERS` (`:29-30`) says LIVE records rank first.

## Global constraints

- Hyphens, not em dashes (U+2014 fails the diff gate). Both feature lanes green
  (`sh .rigger/gates/lanes.sh no-default` and `sh .rigger/gates/lanes.sh core`).
- No new event type, config key, verb, relation, dependency, record or reply key. No
  `PROJECTION_VERSION` change: the graph folds as it does today.
- No OS facility and no new byte: each read computes the label and persists none.
- Line numbers are read at aa23ffd7d; a unit finds code by its name.

## Done when

- [ ] SUPERSEDED BY A LATER DECISION: a test in `crates/rigger-driver/src/sidecar.rs`, over a log
  whose first two records are obligations, proves rule (a): a decision whose id two later
  DecisionMade records' `supersedes` name reads `HISTORICAL: superseded by <id>`, naming the
  earlier of the two; a finding and a lesson a later decision supersedes read the same, the lesson
  failing a pass that gathers evidence for decisions and findings alone; a decision whose
  `supersedes` names its own id reads LIVE while its earlier record reads `HISTORICAL: superseded
  by <id>`; a list-valued `supersedes` and an empty one name nothing; a decision a later
  obligation's `supersedes` names reads HISTORICAL while the obligation is in no list; a later
  DecisionMade with a string `governs`, which `PeerDecision` does not decode, superseding a
  record labels nothing; an id restated directly after a decision superseding it reads LIVE on its
  later record (a pass that compared indices of the read before and after obligations leave it
  would label it superseded). This criterion OWNS rule (a), the gather pass, `Label` and the
  removal of `Provenance` and `PeerDecision.live`; rule (b) is RESTATED BY A LATER RECORD's, NOT
  this one's.
- [ ] RESTATED BY A LATER RECORD: a test in `crates/rigger-driver/src/sidecar.rs` proves rule (b):
  an earlier record of an id a later lesson carries reads `HISTORICAL: restated later` and the
  lesson LIVE; a lesson whose id a later decision carries reads `HISTORICAL: restated later`; a
  record whose id a later obligation carries reads the same while the obligation is in no list; a
  later DecisionMade with a string `governs` whose own `id` is a record's id labels nothing; a later
  lesson whose `about` names a record's id restates nothing; an earlier record with an empty id
  reads LIVE beside a later empty-id record; a record both superseded and later restated reads
  `superseded by <id>`, which tells the rules' order from a reversed one. This criterion OWNS rule
  (b) and the order of the rules; rule (a) is SUPERSEDED BY A LATER DECISION's, NOT this one's.
- [ ] THE RUN BOUNDARY RANKS BELOW THE LABEL: a test in `crates/rigger-driver/src/sidecar.rs`,
  over a read with no ceremony and no calling unit, proves: every HISTORICAL record ranks below
  every LIVE one, a HISTORICAL record recorded after the `RunStarted` included; an earlier-run LIVE
  decision naming two of the passed files ranks below a decision naming one recorded directly
  after the `RunStarted`; an earlier-run lesson naming two ranks above that decision. A rank that
  orders by run before the label, or that counts a lesson's run, fails one of these. This
  criterion OWNS `Rank.historical` and `Rank.earlier_run`; the label is SUPERSEDED BY A LATER
  DECISION's, NOT this one's.
- [ ] THE LINE CARRIES ITS LABEL: a test in `crates/rigger-dash/src/mcpserver.rs` proves
  `peer_line` prints `decision d1 | LIVE | chose X now`, `finding f1 | HISTORICAL: superseded by d2
  | by lens:sdet | found y`, `lesson l1 | LIVE | learned z`, and a clipped lesson summary after `|
  LIVE |`; and that each prompt-surface contract contains the line and its rank text as THE RANK
  AND THE LINE states them. A line that leaves a lesson unlabelled, a `HISTORICAL` with no reason,
  or a contract ranking this run's records before LIVE ones fails it. This criterion OWNS
  `peer_line`, the two contracts and their docs; the rank is THE RUN BOUNDARY RANKS BELOW THE
  LABEL's, NOT this one's.
- [ ] THE SURFACES LABEL ON EVIDENCE: the test at `tests/compaction_generations_periphery.rs:5370`,
  renamed
  `a_decision_recorded_before_any_run_is_live_on_both_peers_surfaces_before_and_after_a_run_starts`,
  proves that a decision `d-early` emitted before any run reads LIVE on `rigger peers` and on the
  `rigger_peers` tool of one live `rigger mcp` session, both before and after a `RunStarted` and
  the run's decision `d-run`; and that once a decision `d-late` governing the same file, whose
  `supersedes` names `d-early`, is emitted, both surfaces read `d-early` as `HISTORICAL: superseded
  by d-late`. A label by run reads `d-early` HISTORICAL after the `RunStarted`. This criterion
  OWNS the two surfaces' read of the label end to end; the line is THE LINE CARRIES ITS LABEL's,
  NOT this one's.
- [ ] AN EARLIER RUN'S FINDING READS HISTORICAL: a test in `crates/rigger-driver/src/sidecar.rs`,
  over a log whose first two records are obligations, then a decision, a lesson and two findings,
  then a `RunStarted`, then a finding, proves rule (c): the first earlier finding reads
  `HISTORICAL: recorded before this run`; the second, which a decision after the `RunStarted`
  supersedes, reads `HISTORICAL: superseded by <id>`; the earlier decision and lesson read LIVE;
  the finding recorded directly after the `RunStarted` reads LIVE (a pass that compared its index
  in the read against the `RunStarted`'s position would label it earlier); and over the same
  records with no `RunStarted`, every finding without evidence reads LIVE. A rule by run for every
  kind mislabels the decision; a rule by evidence alone mislabels the first finding. This criterion
  OWNS rule (c) and the `RunStarted` position; rules (a) and (b) are SUPERSEDED BY A LATER
  DECISION's and RESTATED BY A LATER RECORD's, NOT this one's.

## Notes

**Corners decided.** A read holding no `RunStarted` ranks no record as earlier-run. Each call
reads the log again and persists no label, so a record emitted between two calls shows in the
second. Two `RunStarted` in one read (a run started between `read_run`'s two store calls, or a
hand-written log) are told apart by position, and the latest one is the boundary. A decision or
lesson about a file since deleted from the tree reads LIVE until a later record supersedes or
restates it.

**OUT of scope:** a label for a record whose files are gone from the tree, the run-closure prune and
`rigger reset --runs`, `kept_holder` and one holder per id, `code_subgraph`, the reader bound and
`newest_records`, digests, `distills`, altitude in the rank, the undistilled instrument, the
consolidator skill, ship candidates and their emit guards, and `rigger prime`'s recent-decisions
block (`src/cli/prime.rs:153-161`), a recency digest that carries no label.

**Not pins, checked at aa23ffd7d:** `run_attribution`, `RunOf` and `RunOf::is_live` keep their
readers in `run.rs` (`kept_holder` at :555, `superseded_graph_nodes` at :514), `hygiene.rs`,
`metrics.rs` and the stores, so they keep their spelling. `tests/cli.rs`'s two prompt-surface
compares read the constants, not copies. No doc or skill holds a rendered copy of either contract.
`Label` is a new name in `rigger-driver`; `rigger_domain::composed::Label` is a different type in
another crate.

## Landing order

1. All six criteria as one unit. `RankedPeer.label` replaces `live`, which `peer_line` reads, so no
   criterion compiles without the others' change. It carries every TEST DISPOSITION and DOCUMENT
   EDIT.

## Before launch (operator)

1. In one commit, add this spec and re-pin the corpus totals `tests/spec_lint.rs` holds
   (`spec_lint_self_clean_over_the_committed_corpus`).
2. After landing, rebuild and install the binary and run `rigger setup` here.
