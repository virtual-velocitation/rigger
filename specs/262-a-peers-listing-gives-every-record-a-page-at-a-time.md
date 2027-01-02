# 262: A peers listing gives every record, a page at a time

## Goal

`rigger peers run:<id>` is how a person or an agent reads what a run decided. It prints one reply of bounded size, with
the run's messages first, and drops what does not fit. For run `cf2a536e-1ca2-4e02-a516-1d9b99fe8973` it prints 84
messages and none of the run's 30 decisions. It says how many records it dropped and gives no way to list them, so a
decision that someone has to act on is one nobody reads.

The promise: every record a listing holds can be read, a page at a time. Each page says how many records remain and how
to ask for the next, and a reader can ask for one kind alone, as for the run's decisions.

## What exists today

- `rigger peers` and the `rigger_peers` tool give one reply, `peers_json`
  (`crates/rigger-servers/src/mcpserver.rs:1287`), called by `cmd_peers` (`src/cli/observe.rs:933`) and `tool_peers`
  (`mcpserver.rs:613`). It keeps the best-ranked records that come to `PEERS_REPLY_BUDGET_BYTES`, 40,000 (`:1272`),
  which its comment derives from one host's limit. The rest it counts under `left_out`, whose `note` says to name fewer
  files. That cannot help a reader who asked for one run.
- `Sidecar::ranked` (`crates/rigger-domain/src/sidecar.rs:675`) puts the records in order by their `Rank` (`:508`): a
  message that meets what was asked for before every other record, ceremony last, and the newest first among equals. The
  record's place in the read breaks the last tie, so no two ranks are equal.
- A listing of files, and one of everything, goes through the same function and has the same fault. `rigger peers` with
  no argument leaves out over 41,000 records of this project.
- A message is a decision on the record. Its line opens `decision message-`, and `left_out` counts it as a decision.
- The project gives text in pieces in two places. `hand_over` (`crates/rigger-domain/src/messages.rs:792`) gives all
  that is unread where it fits, and otherwise as many whole records as fit, behind a count of those left, which the
  next calls bring. It knows what was given from receipts on the log. The console's messages are asked for by a place,
  `after` or `before` it, and each page counts what lies beyond it (`Sought`, `messages.rs:871`; `messages_asked`,
  `crates/rigger-servers/src/dash.rs:2343`).

## Design

**One function pages.** `peers_json` gives a page of any listing, of a run, of files or labels, or of everything. The
command and the tool both call it, and nothing else cuts a listing. It follows the two conventions above: whole records,
as many as fit, with a count of what is left, and the next page asked for by a place. `peers` records no receipt: it is
a read, and a reader may ask for any page again.

**A page.** All the records that are left, where the reply that holds them fits the page's length. Otherwise the
best-ranked ones that fit beside what the reply says of the rest. The order is the one `ranked` gives today, messages
first. A page that has a record to give gives at least one, whole as its line is, so a record longer than a page is a
page of its own and the listing always moves on.

**The page's length** stays 40,000 bytes of the serialized reply. It is rigger's own choice and is derived from no host:
the comment that derives it from one goes, and nothing asks which host is calling. What spec 250 says of lines that are
cut counts in it.

**What a page says of the rest.** Where records remain, the reply carries `remaining` in place of `left_out`: how many of
each kind, `after`, the place to ask from, and `note`, one line that says both in words, for the tool and for the
command. The note no longer says to name fewer files or to read a record by its id. The command prints it last, after
what spec 250 says of cut lines. A page with nothing after it has no `remaining`.

**Asking for the next page.** The caller asks the same again with the place it was given: `after` for the tool, `--after
<place>` for the command. Given another question, as other files or another kind, a page is what ranks below that place
in the answer to that one.

**The place is the rank of the page's last record**, written as one word that a shell takes as it stands. The next page
is every record that ranks below it, worked out on the log as it is then. An offset is NOT an implementation of this:
one record added or replaced between two pages moves every other, and one is passed over unsaid. Nor is the last
record's id, since that record may itself have moved. The tie that the record's place in the read breaks is broken by its
position on the log, which no later record changes.

**The place also says whose ranking it follows**: the piece the listing was ranked for, or that it was ranked for none.
A spawn's own piece ranks first at its tool, and the command ranks for no piece. The next page is ranked as the place
says, whoever asks for it in that clone. So a place from the command goes on in the command's order at a spawn's tool, a
place from that tool goes on in the tool's order at the command, and no record is passed over. A call with no place is
ranked for its caller, as today.

**What is recorded between two pages.**

- A new record that ranks above the place is on the first page of a new listing. One that ranks below it is on a page
  still to come.
- A record that was replaced since, or that became an earlier run's, ranks lower than it did. One still to come is still
  to come. One that was given already may be given again, labelled as it then reads. None is lost.
- A record ranks higher only where what had ended it is itself undone, as when the main line is moved back or a
  clone that was gone returns. One that so passes the place is in a new listing.
- What remains is counted anew for each page.

**One kind alone.** A caller may name one of four kinds: `message`, `decision`, `lesson` and `finding`. `kind` is the
tool's argument and `--kind <kind>` the command's. The listing then holds that kind alone, in the same order, and its
pages and what remains count nothing else. `message` is every message, one of rigger's own among them, and `decision` is
every decision that is no message, so the two together are what opens as `decision` in a listing. `remaining` counts the
four apart whether a kind was named or not, and its note says that one can be asked for alone. A line reads as it does
today: a message's still opens `decision message-`, which is what `rigger graph --show` says it is.

**Nothing to list.** Where a kind or a place was given and no record answers, the reply says so in one line that names
the kind, the place or both, and the call succeeds. The line that says a run has nothing to list (spec 250) is for a call
with neither.

**What is refused.** A kind that is none of the four, naming the four. A place that is none a page gave, saying where
one is found. Any other argument of the command that opens with `--`, and either option given twice or with no value: each
is read as a file's name today, and a listing of nothing would follow. A run that cannot be found is refused as spec 250
has it, whatever stands beside it. No call is refused for the length of its answer.

## Constraints

- No event type, command, config key or gate is added, and nothing is written by a read.
- What a listing holds, how its records are labelled and the order they come in do not change.
- A test holds what is listed, counted and refused, and takes a message from the product
  (`.rigger/instructions/tests-prove-behaviour.md`).
- Nothing assumes a host, a store, a language or an operating system. Hyphens, not em dashes. Both feature lanes green.

## Done when

Landing order: 262 is built after spec 250, which finds the run a listing is asked for and says which lines are cut, in
the same functions. Then 1, then 2. Each holds on the tree it lands on: the first asks for no kind.

- [ ] Every record of a listing is given by following its pages, and each page says how many remain and how to ask for
  the next (`peers_json`, `peers_reply`, `cmd_peers`, `tool_peers`, `Rank`, `ranked`). This criterion OWNS the page,
  the place, `remaining`, `after` and `--after`, and the refusal of any other `--` argument, in
  `crates/rigger-servers/src/mcpserver.rs`, `crates/rigger-domain/src/sidecar.rs` and `src/cli/observe.rs`. It also
  owns the words that say a listing is cut, which are read in review: the two `rigger_peers` descriptions in
  `crates/rigger-servers/src/prompt_surface.rs`, the help in `src/main.rs`, `docs/handbook/tools-and-context.md`, the
  comments on `within_budget` and `PEERS_REPLY_BUDGET_BYTES`, `docs/architecture.md:1215` and `:1407`,
  `docs/architecture-addendum-grounding-as-tool.md:86`, `docs/architecture-addendum-context-management.md:180`, and
  the comments at `crates/rigger-conductor/src/conductor.rs:10599` and `:11069`,
  `crates/rigger-conductor/src/conductor/prompt_context.rs:563`,
  `crates/rigger-conductor/src/conductor/tests.rs:9343`, `crates/rigger-conductor/src/prompt_surface.rs:422`,
  `sidecar.rs:71` and `:669`, `tests/graph_around_governance_boundaries.rs:252` and
  `tests/console_memory_periphery.rs:182`. Asking for a kind is the second's. The test
  `every_record_of_a_listing_is_given_a_page_at_a_time` in `tests/messages_between_clones_periphery.rs` holds, over
  the built command and the tool, following each page's place until none is given: of a run with more messages than
  one page holds and 30 decisions, every record once, in the order of the listing, with what remains counted right on
  each page; the same of a file and of everything; of a run with one record, that record and no `remaining`. It holds
  too, with records made between two pages, that every record of the first listing is given: with a message added
  above the place, with a decision added below it, and with a decision on each side of the place replaced, where the
  one given before is given again as HISTORICAL; and that a place past the last record is answered with the line that
  says so, and a place no page gave, an unknown option, and `--after` twice or with no value are refused. It holds of
  a tool bound to a spawn, followed over more than one page with records of its own piece and of others, that every
  page is in that spawn's order. It holds that a place from the command, followed at a spawn's tool while a record of
  that spawn's own piece is still to come, gives that record in the command's order, and that a place from that tool,
  followed by the command, goes on in the tool's. `a_place_holds_every_part_of_the_rank` in `sidecar.rs`, beside
  `ranked`, holds: of a listing a spawn asks for two files, over records that differ in each of the seven parts of
  `Rank` and have distinct positions on the log, each record's place is written as its word and read back, and asking
  from it gives exactly the records after it, in order. `a_page_holds_what_fits_and_at_least_one_record` in
  `mcpserver.rs`, beside `the_peers_reply_stays_under_one_budget_over_an_oversized_file`, holds: no record; records
  that come to the page's length exactly, all given with no `remaining`; one byte more, a page that fits and then the
  rest; and a record longer than a page, first and in the middle, given whole and followed by the next.
- [ ] A reader can ask a listing for one kind alone, and the decisions are then not behind the messages (`peers_json`,
  `kind_counts`, `PEER_KINDS`, `cmd_peers`, `tool_peers`, `ranked`). This criterion OWNS `kind` and `--kind`, which
  records are of each kind, the count of messages apart from decisions in `remaining`, the clause of its note on
  asking for one kind, and what the two descriptions, the help and the handbook say of it. How a page is cut and
  followed is the first's. The test `a_listing_is_asked_for_one_kind_alone` in
  `tests/messages_between_clones_periphery.rs` holds, over the built command and the tool: of a run with more messages
  than one page holds, `decision` gives its decisions on the first page and no message; each of the four gives its own
  records and no other, rigger's own notice and an ask being messages, and the four together give what the listing
  with no kind gives; a kind that takes two pages is followed by its place and counts only itself; a run with messages
  and no lesson, asked for lessons, is answered with the line that names the kind; a listing with no kind counts
  messages and decisions apart; and a word that is no kind, and `--kind` twice or with no value, are refused.

## Notes

- `RankedPeer` also serves the console's memory. The rank and the kind asked by stand beside it in what `ranked`
  answers, and are no part of it.
- The place holds each part of a `Rank` in its order, the position last, and the piece ranked for. It is opaque to its
  reader, and stays one word whatever the piece's id holds.
- Tests whose expected reply changes: `the_peers_reply_stays_under_one_budget_over_an_oversized_file`, spec 250's
  `a_peers_reply_says_which_words_it_cut`, and
  `peers_of_six_hot_files_keeps_the_newest_under_the_shared_budget_through_the_cli_and_the_tool` in `tests/cli.rs`. Each
  keeps what it holds of the first page.
- Lines are cited as they stand at `f03c53c95a` and are read again at the launch. Should what the command line shares
  with the MCP server have moved to a module of its own by then, the criteria's functions are read there.

## Out

- Following in one clone a place given in another, where the run that is current is another.
- A page length for each host. A host that shows less of a reply states that limit in its adapter.
- One call that gives a whole listing of any length.
- What an agent's prompt leaves out of its own sections, which `RECORD_RECOVERY` says how to read.
- Cutting a record's words on its line, and how one is read whole, which are spec 250's.
- The console's memory, which lists every record.
