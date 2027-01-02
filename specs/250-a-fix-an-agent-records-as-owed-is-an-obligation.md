# 250: A fix an agent records as owed is an obligation

## Goal

An agent of a run that finds a fault it did not cause is told to record a decision saying that the fix is owed.
Nothing then owes it. `rigger owed` lists obligations alone, and an agent's record that carries `owed` is refused.
So whoever holds the seat is told to read every decision of each finished run and open the obligations by hand. One
that is missed is owed by nobody, and nothing says so.

Since those words landed, 101 decisions and lessons have been recorded in this project's runs. One says a fix is
owed, and `rigger owed` does not list it. It is a fault that an agent of another run had already recorded as
a lesson. The listing meant for finding such a record is a poor tool for it. Asked for run
`cf2a536e-1ca2-4e02-a516-1d9b99fe8973`, it prints 84 messages and none of the run's 30 decisions. Asked with the id
as `rigger status` prints it, it prints nothing and succeeds.

The promise: a fix an agent records as owed stands in `rigger owed`, with its owner, its reason and what closes it,
from the moment it is recorded.

## What exists today

- An obligation is a `DecisionMade` carrying `owed {owner, reason, closes}`. `Ledger` opens, restates and closes one,
  whoever recorded it, and `rigger owed` prints each whole (`crates/rigger-domain/src/obligations.rs:68`, `:189`).
- Only the guard keeps an agent out. `refuse_a_spawn_writing_the_ledger` refuses a run's agent a record that carries
  `owed`, takes an open obligation's id, or names one in `supersedes` (`obligations.rs:245`), on every emit surface
  (`check_emit`, `crates/rigger-graph/src/contextgraph/mod.rs:247`). An agent is refused `rigger say --ask` too.
- The instructions ask for the words alone, in three places: `working-discipline.md:88` and `:155`, and
  `engineering-principles.md:49` (`crates/rigger-domain/src/instructions/`). The seat is told to read each ended
  run's decisions for them (`crates/rigger-domain/src/seat.md:8`).
- The peer reads, which agents use to see what others found, leave every obligation out but an ask (`is_listed`,
  `crates/rigger-domain/src/telling.rs:271`). An agent at work is told another piece's decision on its files by the
  same rule (`heeds`, `telling.rs:117`).
- What a piece was asked and did not do is said in its account, under `not_done`, which its reviewers judge with the
  change (`REVIEW_ACCOUNT`, `crates/rigger-conductor/src/prompt_surface.rs:589`).
- `rigger peers` and the `rigger_peers` tool share one reply (`peers_json`,
  `crates/rigger-servers/src/mcpserver.rs:1281`). A run's label meets a record by the whole id alone (`about_labels`,
  `crates/rigger-domain/src/sidecar.rs:379`; `Label::meets`, `crates/rigger-domain/src/labels.rs:113`), while
  `rigger status` prints the first 12 characters (`short_run_id`, `crates/rigger-domain/src/ledger.rs:723`).
- A record's words are cut at 480 bytes and end in `...` (`one_line`, `crates/rigger-domain/src/reply.rs:36`): 21 of
  the 50 lines listed for run `e69c914a-c278-43a2-826a-bf14c28f51f8`. The reply says how to read a record whole only
  where it left records out.

## Design

**Who may write what.** An agent of a run opens an obligation by recording a decision that carries `owed` under an id
no obligation has had, open or closed. It may state again or close one that is open and its own, and no other. One is
its own where the newest record that states it came from the same role of the same piece in the same run, whatever the
attempt. So a later attempt that states it again leaves one entry, and one that finds the fix made can close it, with
a decision that names it in `supersedes`. Once the orchestrator restates it, to name another owner say, it is the
orchestrator's. Any other agent's record that takes an open obligation's id or names one in `supersedes` is refused as
today.

The writer rule refuses three things more, and says so itself, whichever run holds the record:

- `owed` under the id of a closed obligation, to every agent, the one that opened it included. To open it again would
  overrule whoever closed it with no word said. A fault found back is recorded under a new id.
- A record that takes the id of the agent's own open obligation and does not carry `owed`: a lesson, a finding or a
  decision. It neither states the obligation nor closes it.
- An account that carries `owed`. Each hand-back records the account again under the same id, so the obligation would
  have to be stated again with every one.

The shape check stands for everyone.

**It is still a decision its peers see.** An obligation that an agent of a run opened is listed and told wherever the
same decision would be without `owed`. One opened at a terminal stays out, as today. So the next agent at those files
finds the fault recorded, and does not record it again. While the obligation is open, the agent's record is in force
and its line in the peers listing says that it is owed. That holds after the orchestrator restates it too: peers read
the agent's words, and the restatement is in `rigger owed` alone. An agent at work is told the agent's record when it
lands, and not the restatement. Once closed, the record reads HISTORICAL, as any does that a later one replaced, and its
line no longer says that it is owed. An obligation of the operator's that supersedes it closes it so, and stays out of
the listing itself.

**The same fix under two ids** is two obligations. Nothing compares their words. The seat closes each.

**What agents are told** has one home, `working-discipline.md`: a fault that is no part of the piece is recorded once,
as a decision naming the files in `governs` and carrying `owed`, whose shape is shown with the owner `orchestrator`.
One thing alone stops an agent from recording it: a peer record of that fault, for those files, that is in force and
whose line says that it is owed. A lesson, a decision without `owed` and a closed obligation do not. In doubt it
records: a second record costs the seat one closing, and a missed one is owed by nobody. What the piece itself was
asked to do is never owed this way: it is built, or said under `not_done`. A reviewer who meets an obligation for it
treats the criterion as unmet. `engineering-principles.md` and the second place of `working-discipline.md` point there
and give no second account. Nothing in the guard judges this, as only a reader can. The seat's instruction to read a
run's decisions goes.

**An obligation outlives what recorded it**: an attempt that is rejected, a piece that never lands, a run that ends or
is reset. The fault was there without them.

**A run asked for by the start of its id** is looked for first among the runs that the records read are of, and only
where none of those fits among the runs that a message's label names. In each, it is the one whose id is exactly what
was asked, or else the only one that opens with it. The reply lists what that run's whole id does. A run that is found
and has nothing to list is answered with one line that names it whole and says so, and the call succeeds. With several,
the call is refused, naming them. With none, it is refused, saying that no record read here is of or about a run of that
id, and never that there is no such run: another clone's live run may be one. Where it is refused, nothing else asked
for beside it is listed. One resolution serves the command and the tool.

**A reply that cuts a record's words says so**: after its records, how many lines are cut and how one is read whole,
in the words the reply has for a record left out (`RECORD_RECOVERY`). Which lines are cut is told by the rule that cuts
them (`one_line`), never by a second check of their length. The reply keeps its one budget with that in it.

**No filter is added.** `rigger owed` is the listing of what is owed, and it cuts nothing.

## Constraints

- No event type, command, flag, config key or gate is added.
- `Ledger`, `open` and what `rigger owed` prints of an obligation do not change.
- What the operator may record does not change.
- A test holds what is recorded, listed and refused, and takes a message from the product
  (`.rigger/instructions/tests-prove-behaviour.md`).
- Nothing assumes a host, a language or an operating system. Hyphens, not em dashes. Both feature lanes green.

## Done when

The three can be built side by side.

- [ ] A decision that an agent of a run records with `owed` is listed by `rigger owed` until it is closed, and its
  peers still see it (`refuse_a_spawn_writing_the_ledger`, `refuse_emit`, `OBLIGATION_REFUSED_SPAWN`, `is_listed`,
  `Evidence`, `peer_line`). The two land as one piece, because the record would otherwise leave its peers' sight as it
  becomes an obligation. This criterion OWNS the writer rule in `crates/rigger-domain/src/obligations.rs`, the
  obligation's part of `is_listed` in `crates/rigger-domain/src/telling.rs`, whether an agent's obligation reads as in
  force in `crates/rigger-domain/src/sidecar.rs`, what its line says of it in `crates/rigger-servers/src/mcpserver.rs`,
  and the words that go with them, which are read in review: the two files of
  `crates/rigger-domain/src/instructions/`, `crates/rigger-domain/src/seat.md`, and what
  `docs/handbook/tools-and-context.md`, `docs/handbook/authoring-agents.md` and `docs/architecture.md` say of who
  writes the ledger. How a run is asked for and what a reply says of cut lines are the other two's. The test
  `an_agent_of_a_run_opens_an_obligation_and_closes_none_but_its_own` in `tests/obligation_writer_periphery.rs` holds,
  through the built binary: one that an agent opened is printed by `rigger owed` with its owner, whole reason and
  what closes it, in that run and after a later run has started; stated again by a later attempt of that role and
  piece it is one entry with the newest words, and that attempt can close it; another role, another piece, and the
  same role and piece in another run can neither take its id nor close it, and leave the log as it was; nor can any of
  them, or its own role, once the operator has restated it; `owed` under a closed obligation's id is refused to its own
  role and piece and to another, closed in this run and in an earlier one; a lesson, a finding and a decision without
  `owed` under the agent's own open id are refused; an account carrying `owed` is refused; and the operator closes it.
  `what_an_agent_says_is_owed_is_listed_among_its_peers` beside it holds what `rigger peers` lists for a file it governs:
  while open, the agent's record in force and said to be owed; after the operator restates it, the same line, in the
  agent's words; once closed, the record superseded and not said to be owed; after the operator supersedes it with a new
  obligation, that too, and the new one not listed; and no other obligation the operator opened.
- [ ] A run asked for by the start of its id is found, and one that cannot be found is refused and not answered with
  nothing (`cmd_peers`, `tool_peers`, `Sidecar`, `Label`). This criterion OWNS the resolution of a run's label in what
  `rigger peers` and `rigger_peers` are asked, in `crates/rigger-domain/src/sidecar.rs`, and the line that says a run
  has nothing to list. What the reply says of cut lines is the third's. The test
  `peers_finds_a_run_by_the_start_of_its_id_and_refuses_one_it_cannot` in
  `tests/messages_between_clones_periphery.rs` holds, over the command and the tool: the id as `rigger status` prints
  it lists what the whole id does, and still does where a message is labelled with that short form; so does the start of
  a run that only a message is about; a whole id that another opens with is itself; a run just started, and one whose
  only record is an agent's message about a file, are each answered with the line that names the run whole, and the call
  succeeds; a start that two runs share is refused, naming both; an id no record read is of or about, whole or not,
  another clone's live run among them, is refused as that, alone and beside a file that has records.
- [ ] A peers reply in which a record's words are cut says at its end how many are and how one is read whole
  (`peers_json`, `peers_reply`, `cmd_peers`, `one_line`). This criterion OWNS that note in
  `crates/rigger-servers/src/mcpserver.rs`, its last line in `src/cli/observe.rs`, and how `one_line` in
  `crates/rigger-domain/src/reply.rs` tells that it cut. The cut itself and its length stay. The test
  `a_peers_reply_says_which_words_it_cut` in `mcpserver.rs`, beside
  `the_peers_reply_stays_under_one_budget_over_an_oversized_file`, holds: no cut and no note; one and several cut, with
  their number; words of 480 bytes, not counted, and of 481, counted; words over only through whitespace that collapses,
  not counted; words that end in `...` themselves and are whole, not counted; and a reply that also leaves records out,
  which says both, counts only the lines it prints and stays under `PEERS_REPLY_BUDGET_BYTES`. A row in `tests/cli.rs`
  holds that the command prints the note after its records.

## Notes

- Spec 249 is in flight on `contextgraph/mod.rs`, `mcpserver.rs`, `prompt_surface.rs` and the peers listing. This
  spec starts from a main line that holds it.
- `writer_rows` and `writer_log` (`tests/common/fixtures/obligations.rs`) serve two suites: the periphery test above,
  which replaces `rigger_emit_refuses_a_spawn_writing_the_ledger_and_lands_the_operators`, and the emit core's table
  in `mcpserver.rs`. Their rows that carry `owed` change their answer. The one that carries it under an open id is
  refused for the `id`.
- An older rigger on the same record lists an agent's obligation in `rigger owed` and leaves it out of its peers.
- An obligation an agent opened grows overdue as any does, so `rigger watch` raises one nobody took up.

## Out

- Turning decisions already on record into obligations by reading their words.
- Telling that two obligations are of one fix.
- `rigger listen` and `rigger say --about` with the start of a run's id, and the console's pages.
- Reaching the records that a peers reply leaves out. It says how many they are. A run's decisions behind its
  messages are an item of their own, which the work list carries as R16b.
