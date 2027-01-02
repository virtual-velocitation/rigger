# 245: Two runs that meet are told once, and being told something costs no tool call

## Goal

An orchestrator is told that its run overlaps another live run once, when the overlap begins, and again
only for the files the overlap gains. And being told something never costs a session a tool call: each call
hands it the oldest of its unread messages that fit in what its host shows, and says how many are still
unread. What each reader has read is on the project's record, under that reader's own id.

Today an orchestrator's receipts are in a file of its clone. No other reader of the record can see them: the
console cannot show what is read and unread, and a sender cannot see that its message was read. And they belong
to a directory on one machine, not to the reader: two sessions open there share them, so each is given only part
of what was said, and a session taken up elsewhere has lost them.

Today rigger sends a notice for every pair of pieces whose criteria name a common file. Measured on a
record with three live runs:

- One start of a piece sent 5 to 17 notices at once, each with its own list of files. One orchestrator
  was given about 90 in six hours, about 5,000 tokens a batch. None changed what it did.
- The record held 324 such notices, of 46 pairs of runs. Replayed by the rule below they are 90, and the
  101 of the last six hours are 15.
- A batch that long is refused together with the tool call it came with, and the call is made twice.
  Messages that are no notice come to that length too: those of one half hour came to about 12,800
  characters, where the host shows 10,000 whole.

It serves "What is happening now, and does it need me?" in `docs/design/console-intent.md`: what an
orchestrator is handed unasked is what it can act on.

## What exists today

- A driver looks for meetings when it takes a run up and after each start and each radius of a piece
  (`owes_a_look`, `tell_of_meetings`, `crates/rigger-conductor/src/conductor.rs:3841`, `:4895`).
- `meetings` (`crates/rigger-domain/src/run/live.rs:221`) pairs every started piece of its run with every
  started piece of each other live run, landed or not, by the files their criteria name. It leaves out the
  files the driver's workflow lists (`list_files`).
- `tell_of_meetings` (`crates/rigger-persistence/src/message_store.rs:143`) sends one message for each
  pair of pieces no message on the record names (`told_to_meet`, `:209`). `say` (`:67`) asks that again as
  the message lands, by equality of the two pieces (`Act::repeats`,
  `crates/rigger-domain/src/messages.rs:150`), so two drivers send one. A pair that comes to share another
  file is not told of it.
- The notice is a `DecisionMade` in the group `messages`, marked rigger's own. Its `meets` holds the two
  pieces (`Sent`, `messages.rs:334`), and its labels are the two runs and each shared file (`Saying::of`,
  `:176`). A clone is given it by its labels, and so is an agent at work whose piece names one of the files.
- On a session's line a message's words are cut at 480 bytes (`one_line`,
  `crates/rigger-domain/src/reply.rs:23`), and its labels are not (`told`, `messages.rs:617`). An agent at
  work is told a message's words whole.
- `rigger hook tell` adds what is due beside a call, up to 10,000 UTF-16 units (`ADDED_CONTEXT_CAP`,
  `crates/rigger-agent-host/src/hooks.rs:336`): past that the host saves the text to a file and shows a
  preview. Where the words are longer, `tell_output` (`src/cli/guard.rs:1245`) refuses the call, with the
  words as the reason, since a refusal's reason is shown whole at any length.
- Each reader has receipts of what it was given, marked before it is printed. Every unread message is given and
  marked at once.
  - An agent's are on the record: entries on its run's log, each naming its session and the records told it, and a
    session counts those of each it continues (`told_to`, `entry`, `crates/rigger-domain/src/telling.rs`; `tell`,
    `crates/rigger-persistence/src/run_store.rs:721`, by `due_at_work`, `src/cli/guard.rs:1216`).
  - An orchestrator's are its clone's, in the clone's own `progress.db` (`Given`, `take`, `message_store.rs:266`,
    `:366`). The hook's payload names the session, and that is not read.

This replaces the notice for each pair of pieces that spec 222 gives, and the refusal by which a long
telling is given, under specs 211, 216, 225 and 227. What `list_files` leaves out (spec 314) stays.

## Constraints

**What was told is read from the record.** The files told of a pair of runs are those the `file:` labels
of every notice of those two runs name, whichever pieces or driver it came from. Every clone reads the same,
and a driver that died leaves nothing behind it. A set kept in the driver's memory is not an
implementation, and neither is one kept beside the clone.

- A pair is two run ids. A run taken up again or relaunched with `--adopt` is the same run and is told
  nothing again. A new run is a new pair, and is told once of all it shares, the same files or not.
- The notices on a record from before this hold their runs and their files, so they count as told, and
  the first look after an upgrade tells only of files none of them named.
- A file told stays told. One the runs stop sharing, as when a plan replaces a piece, and share again
  later is not told again. A shrinking overlap sends nothing.

**What is new is decided as the notice lands.** Two drivers can look at once and see different sets. Each
notice names the files that no notice before it on the record names, and one left with none is not sent.
So no two notices of a pair share a file, whatever the order. Comparing the two runs alone would drop files,
and comparing whole sets would repeat them.

**One look sends at most one notice for each other live run,** however many pieces share the files and
however many the look finds new.

**The notice** names the two runs, their orchestrators, how many files earlier notices told of, where there
are any, how many are new, and the new files. The files come last, so that on a session's line, cut at 480
bytes, the counts stand and as many files as fit; `rigger graph --show <id>` prints the notice with all of
them. It names no piece. Its labels are the two runs and the new files.

- No event type, command, flag or key is added.
- A clone of an older rigger on the same record still reads the notice as rigger's own message: what `meets`
  holds stays readable by it, which needs the two entries and their three names, whatever the piece's name
  is. Its own driver goes on sending a notice for each pair of pieces until it is upgraded, and those count.
- When a look is made, what it costs when no run is met, and that it holds nothing up stay as they are.

**An orchestrator's receipts are on the record, as an agent's are.** A receipt is the entry an agent's telling
already is, a `DecisionMade` with `told`, marked rigger's own and with its clone's stamp. It names the reader and
each message handed over.

- **Where.** Each reader has a group of its own on the shared log, named by its id. It cannot be the group
  `messages`, whose newest member is read as the newest message (`newest`).
- **Who.** The reader id is the session's id, which the agent-host crate hands in: from the hook's payload, and for
  a command and for the MCP server as `TypedInSession` finds it. Where the host names none, as in a bare terminal,
  the reader is the clone, by path and host: that is all such a caller is known by.
- **How far.** A receipt says, for each clone its reader has looked from, where the reader started there and how far
  it is. Messages are handed over oldest first, so for each clone all up to that place is read, and the newest
  receipt is enough. A look reads that receipt, then the group `messages` past the place. Where the message there is
  not at its recorded position, as after a move onto a server, it is found in the group by its id.
- **Where a reader starts.** In a clone it has not looked from, a session starts where the furthest reader of that
  clone stands. Its first look there enters a receipt of no message that says so, whether or not anything is unread.
  A hand-over that takes its reader past the clone's furthest also enters, in the same append, that reader in a
  group of the clone, unless it is the one named there.
- **Two sessions open at once** each have their own receipts, so from its first look on each is given every message.
- **A reader that is a clone** starts each look where the clone's furthest reader stands, so a terminal does not
  print again what the sessions were given.
- **A session that looks from two clones** passes over, in the one, what it was itself given in the other: each
  message for the other clone too, between where it started there and where it is. Its place moves past those with
  the messages it is handed. So it is with a session taken up under the same id on another machine.
- **Which clones a message is for** is unchanged. A receipt carries its clone's stamp, and does not make it a clone
  that has recorded: `note` (`crates/rigger-domain/src/messages.rs:66`) passes over receipts.
- **The upgrade.** Where the record names no furthest reader of the clone, a session's first look starts after the
  newest message its `progress.db` names as given, so it repeats nothing and loses nothing still unread. Starting
  from now would lose those. `rigger reset --onto`, which begins that file afresh, first enters this start, as the
  clone's own, on the record it moves to. Nothing writes those marks any more, and nothing else reads them.
- **A clone of an older rigger** on the same record keeps its own file, as now. It is given every message by that,
  and what it was given is not on the record. It lists the others' receipts among decisions until it is upgraded.
- **What a look costs.** Today one read of the clone's file and one of the group `messages`. Now two small reads
  more of the record, its newest receipt's head and that receipt, and none of the file. Each is of a group, so
  neither grows with the record or with the receipts, on a server either. A look with nothing unread writes nothing,
  but for a session's first in a clone. Each look reads again the messages for other clones sent since the reader's
  last receipt. A hand-over adds one append, and reads of the clone's group and of its furthest reader's receipt.

**A call hands over a page of unread messages.** A message here is anything a reader is told: for an agent, the
operator's rulings and answers and other agents' decisions too. The page is the oldest unread, in the order
recorded, as many as fit whole with rigger's own words around them. Those alone are marked given. The others
stay unread, and the next call hands over the next page. The call itself is never refused.

- Where any stay unread, the telling opens with how many, and that `rigger say --read` gives them all now. That
  stands ahead of every sender's words, since a sender can write a copy of it.
- A message that does not fit whole in a page by itself is not handed over by the hook. It stays unread and counted,
  and the messages behind it wait with it. Each call then says how many are unread, that the next one is longer than
  this host shows beside a call, and that `rigger say --read` gives them. It counts as read when that, or
  `rigger_messages`, gives it.
- The length of a page is the host's: `ADDED_CONTEXT_CAP` stays with that host's code in the agent-host crate, and
  the hook hands it to `take` and `tell` as an optional value. With none, every unread message is handed over at
  once. `rigger say --read` and `rigger_messages` have no page, and give and mark all, as today.
- Of two calls of one reader at once, the one whose mark lands second decides again on what is then unread, as
  today, so no message is in both. A call that ends between its mark and its printing loses that page, as today,
  though its receipt stands.
- An answer left unread is not entered as `left_out` (`entry`), which would lose it.
- On a session's line a message's labels are cut as its words are, to whole labels within 480 bytes and how many
  more there are. An agent is told rigger's own notice that two runs meet as that line. The record and `--json`
  hold all.

Hyphens, not em dashes. Every gate green. Otherwise the mechanism is the builder's.

## Done when

The first stands apart from the other two and can land before or after them. The third builds on the second, since
both change `take`.

- [ ] Two live runs that share files are told of each file once, in one notice for each look that finds new
  ones, whatever pieces name them (`meetings`, `tell_of_meetings`, `told_to_meet`, `Act::repeats`,
  `Saying::of`, `MESSAGE_MEETS`). This criterion owns when a notice is sent and what it says; how any
  message is handed over is the third's. Proved by tests at `tell_of_meetings` and through the built binary.
  - Several pieces of each of two runs name several common files: one notice, naming every file once. A later
    piece that names only those files sends none. One that names another sends one, with that file alone in
    its words and its labels, and the count of those told.
  - The run is taken up again by another process, and by `--adopt`: none. A new run of the same clone with
    the same files: one. With three live runs, each pair is told for itself.
  - A file told, dropped by a later radius and named again: none.
  - Two drivers look at once, one having seen a file the other has not, the one's look run whole between any
    two reads of the other's: the notices together name each file once, and both clones are given them.
  - A record holding a notice for a pair of pieces, as a rigger from before this writes it: its files are not
    told again, and another file is. The new record read with that rigger's shape of `Sent`, written out in the
    test, is a message of rigger's own.

- [ ] What an orchestrator's session was given is on the project's record under that session's id, and its looks
  read it there alone (`take`, `told`, `entry`, `is_a_telling`, `note`, `untold_messages`, `Bell`,
  `start_progress_afresh`, `TypedInSession`). `Given`, `heard_at`, `given_ids` and `keep_given` go, but for the one
  read of an old file's marks. This criterion owns where receipts are and whose they are; how much one call hands
  over is the third's. Proved at `take` on both kinds of store and through the built binary.
  - Two sessions of one clone, one of which has made a look and was given nothing when the other is handed a
    message: each is given it once.
  - A session ends with messages unread and a new one starts in the clone: it is given those and none before them.
  - A terminal's `rigger say --read`, with no session named, prints nothing a session of the clone was given, also
    where one session was handed up to message 10 and then another up to 5. A new session after it is given nothing
    it printed.
  - Two clones on one host, message 5 for clone B alone and message 9 for every clone. A session is handed 9 in clone A
    and then looks from B: it is given 5, and not 9 again. A new session in B is then given neither.
  - A clone whose only record is a receipt, and a message with no label sent after it: that clone is not sent it.
  - A clone whose `progress.db` holds marks and whose record holds no receipt: the first look gives what the marks
    do not name, and nothing else. So too where `rigger reset --onto` comes before that look, and where it comes
    after receipts were entered.
  - A second look with nothing unread appends nothing, and reads as many events with a thousand receipts on the record
    as with one.
  - A receipt is in no list of decisions, `rigger prime`'s and peers' included, and one sent by `rigger emit` counts
    for nothing. `say` finds the newest message with receipts after it.

- [ ] A call hands a reader the oldest of its unread messages that fit whole in the host's page, says first how
  many stay unread, and is never refused (`tell_output`, `what_is_due`, `due_at_work`, `take`, `tell`, `entry`,
  `told`, `ADDED_CONTEXT_CAP`). This criterion owns what one call hands over, what is marked given for it and how
  a line shows labels; what is for which reader is unchanged. Proved through `rigger hook tell`, in an
  orchestrator's session and in an agent's, and with no page length at `take` and `tell`.
  - Messages that come to 10,000 units exactly: all are handed over, with no count. At one unit more: a page
    within 10,000 that opens with how many stay unread, then the rest in order, each once, and then nothing.
    One sent between two calls comes in its turn. An answer to a question about the run's spec is among those
    that wait.
  - After the first page `rigger say --read` prints all that stayed unread, and the next call says nothing.
  - A message longer than 10,000, with others before and behind it: those before come, then each call says the count
    and names `rigger say --read`, and hands over nothing. No call is refused. After `rigger say --read` the next
    call says nothing.
  - With no page length, all of these come in one look, with no count.
  - Two calls at once, with more than a page unread: no message is in both, and none is missed.
  - A message whose labels come to more than 10,000 is one cut line to an orchestrator, and so is such a notice
    of rigger's own to both readers.

## Notes

- Two texts are new, in the domain's `prompt_surface`: how many stay unread, ahead of whichever lead-in comes first,
  and what a call says where the next message is longer than a page. Within a page the owner's and the operator's
  words still stand first, under their own lead-in. `TELLING_MESSAGES`
  (`crates/rigger-domain/src/prompt_surface.rs:1018`) says each is told "whole", and comes to except rigger's own
  notice, which it says is read whole with `rigger graph --show <id>`.
- The refusal's texts go, `TELL_HOOK_REFUSAL`, `TELL_HOOK_REFUSED` and the six phrases that fill it
  (`src/prompt_surface.rs:101` to `:133`), with `whose`, which picks a phrase, and the tests' `refused_to_give`.
- `told` (`telling.rs:154`) takes an entry only of a spawn. It comes to take one marked rigger's own too, a mark no
  emitted record can carry, and `is_listed` then leaves receipts out. Where a reader started and how far it is, for
  each clone, is in a field of its own.
- The bell of `rigger watch` and of `rigger mcp` (`Bell`, `src/cli/say.rs:347`) marks nothing, as today. It starts where
  its session's receipts stand, or the clone's furthest reader's where no session is named.
- An agent's `tell` reads every decision since its session began, so it passes over the receipts entered since.
- Tests that hold the receipts in a file: `message_store.rs:1091`, `:1116`, `:1170` and
  `tests/messages_between_clones_periphery.rs:2194`.
- `rigger status` (`live_elsewhere_lines`, `src/cli/observe.rs:720`) lists whole the files the pieces at work
  of each live run of another clone name. It leaves out landed pieces, which a notice counts, so the notice's own
  record is what holds the files it told of.
- Tests that hold today's behaviour and change with it: in `message_store.rs`
  `two_drivers_that_look_at_once_send_one_notice_of_a_pair` and
  `a_look_tells_of_each_pair_once_and_reads_no_message_where_none_meet`; in the conductor's tests
  `a_driver_tells_of_a_meeting_wherever_its_pieces_files_are_recorded` and
  `a_resumed_run_tells_of_a_meeting_no_process_looked_for_and_looks_once`; in `messages.rs`
  `a_notice_that_two_pieces_meet_is_riggers_own_and_for_the_clone_that_sent_it_too`; in
  `tests/messages_between_clones_periphery.rs` the five on meetings (`:1420` to `:1699`), `:383` and `:3945`; in
  `tests/telling_periphery.rs` `:697` and `:1643`.
- Texts that describe any of these and change with it: `docs/architecture.md:1207`, `:1214`;
  `docs/architecture-addendum-claude-code-integration.md:168`, `:175`; `docs/handbook/tools-and-context.md:76`;
  `MESSAGES` (`crates/rigger-domain/src/prompt_surface.rs:1038`), which says that pieces meet, and that a line
  ending in `...` is read whole by its id, now true of one whose labels are cut too; `OWNERS_WORDS` (`:1054`);
  `crates/rigger-domain/src/docs.rs:460`, from which the handbook page and the skill are rendered, and its `:1339`
  and `:1403`, on what `progress.db` holds. Where they say a message is given to a clone once, it is to each session
  once.

## Out

- Telling an agent whose session began after a notice of the files that notice told. An agent at work is
  given the notices sent while it works, as today, and there are fewer.
- Which clones a notice goes to: one of a third run that listens to a shared file is given it, as today.
- Telling that an overlap ended, or that a file left it.
- Showing what is read and unread in the console, or to a sender. The receipts are what either would read.
- Messages by `rigger say`, their number and their length.
- A telling hook for a second host.
- Stopping, holding or reordering a run that meets another.
