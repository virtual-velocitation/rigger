# 245: Two runs that meet are told once, and a batch of messages costs no tool call

## Goal

An orchestrator is told that its run overlaps another live run once, when the overlap begins, and again
only for the files the overlap gains. And however many messages wait for a session, their number never
costs it a tool call: each call carries as many as fit whole, and the next ones bring the rest. One record
that is by itself longer than the host shows whole beside a call still costs one, once, because a refusal is
the only way the host shows it whole, and it reaches the session whatever the session does next. That one
case is accepted by the orchestrator who asked, in place of "never". Nothing a session is given of its
owner's, its operator's or, at work, another's words is cut for this. Rigger's own notice that two runs meet
is no such words: it is given as its line, cut, in every session, and costs no session a call.

Today rigger sends a notice for every pair of pieces whose criteria name a common file. Measured on a
record with three live runs:

- One start of a piece sent 5 to 17 notices at once, each with its own list of files. One orchestrator
  was given about 90 in six hours, about 5,000 tokens a batch. None changed what it did.
- The record held 324 such notices, of 46 pairs of runs. Replayed by the rule below they are 90, and the
  101 of the last six hours are 15.
- A batch that long is refused together with the tool call it came with, and the call is made twice.
  Messages that are no notice come to that length too: those of one half hour came to about 12,800
  characters, where a call carries 10,000.

It serves "What is happening now, and does it need me?" in `docs/design/console-intent.md`: what an
orchestrator is handed unasked is what it can act on.

## What exists today

- A driver looks for meetings when it takes a run up and after each start and each radius of a piece
  (`owes_a_look`, `tell_of_meetings`, `crates/rigger-conductor/src/conductor.rs:3806`, `:4806`).
- `meetings` (`crates/rigger-domain/src/run/live.rs:208`) pairs every started piece of its run with every
  started piece of each other live run, landed or not, by the files their criteria name. It leaves out the
  files the driver's workflow lists (`list_files`).
- `tell_of_meetings` (`crates/rigger-store-sqlite/src/message_store.rs:143`) sends one message for each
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
  `crates/rigger-driver/src/hooks.rs:336`): past that the host saves the text to a file and shows a
  preview. Where the words are longer, `tell_output` (`src/cli/guard.rs:1245`) refuses the call, with the
  words as the reason, since a refusal's reason is shown whole at any length.
- Everything due is marked given before it is printed: for a clone by `take` (`message_store.rs:366`), for
  an agent by an entry on its run's log (`tell`, `crates/rigger-store-sqlite/src/run_store.rs:721`).

This replaces the notice for each pair of pieces that spec 222 gives, and the refusal of a call for what is
long only in sum, under specs 211, 216, 225 and 227. What `list_files` leaves out (spec 314) stays.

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

**A call carries what fits whole.** The hook adds the records due in the order they are told today, the
owner's or the operator's words first, up to the first that does not fit whole in what the host shows whole.
The rest stay due, are marked given to nobody, and come with the next calls, or at once with
`rigger say --read`. No record is cut to fit.

**How many wait is said first.** Where any are left, the telling opens with rigger's own words: how many
wait, and the two ways they come. They stand ahead of every lead-in and every sender's words, since a sender
can write a copy of them and `TELLING_MESSAGES` gives all that follows it, to the end, to the senders. A
telling that leaves none says nothing of it.

**A record is measured with all that must stand with it:** the lead-ins owed by then and, where others wait,
the words that say how many. They all count toward the 10,000 units.

**One call is refused for one record alone.** Where the first record due does not fit by that measure, the
call is refused, as today, with that record whole as the reason. It alone is marked given and nothing else is
given by that call. Where others wait the reason opens with how many, as any telling does. The call made
again is not refused for that record, and goes on with the rest.

- What is marked given is what was given and nothing else. It is marked whether or not the place the clone has
  read to moves, and that place never passes a message left for later. An agent's entry names no answer left
  for later as `left_out`: that would lose it.
- On a session's line a message's labels are cut as its words are: as many whole labels as fit in 480 bytes,
  then how many more there are. So nothing a peer or rigger sends an orchestrator is long by its labels. The
  record, `--json` and what an agent at work is told of a peer's message hold every label, and
  `rigger graph --show <id>` prints them.
- An agent at work is told rigger's own notice that two runs meet as that line, its words and its labels cut
  as an orchestrator's are, and not whole: its list of files is rigger's, which the record holds, and no
  person's words. So no such notice refuses an agent's call either.
- `rigger say --read` and `rigger_messages` give all that is due at once, as today, and `rigger watch` prints
  each message as it comes. Their lines are the same lines, so their labels are cut alike.
- A call with nothing due, a helper's call and a look that fails leave the call as today.

Hyphens, not em dashes. Every gate green. Otherwise the mechanism is the builder's.

## Done when

The two can be built side by side, and either can land first.

- [ ] Two live runs that share files are told of each file once, in one notice for each look that finds new
  ones, whatever pieces name them (`meetings`, `tell_of_meetings`, `told_to_meet`, `Act::repeats`,
  `Saying::of`, `MESSAGE_MEETS`). This criterion owns when a notice is sent and what it says; how any
  message is handed over is the other's. Proved by tests at `tell_of_meetings` and through the built binary.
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

- [ ] A session is given every record due whole and once, and its call is refused only for a first record that
  does not fit whole by itself (`tell_output`, `what_is_due`, `take`, `tell`, `entry`, `told`). This criterion
  owns what one call carries, what is marked given for it, and how a message's line shows its labels; what is
  due, and to whom, is unchanged. Proved by tests through `rigger hook tell`, in an orchestrator's session and
  in an agent's.
  - Several records that come to 10,000 units exactly with their lead-ins: all are added, with no count. At one
    unit more the call is not refused, what is added is within 10,000 and opens with how many wait, and the
    next calls bring the rest in order, each once, until a call is told nothing.
  - After such a call `rigger say --read` prints exactly what was left, and the next call is told nothing.
  - A first record with others behind it that comes to 10,000 exactly with its lead-in and the count is added
    with them. At one unit more, still short enough to fit without the count, the call is refused with it
    alone, and the next call brings what waited.
  - A single record longer than 10,000: the call is refused with the whole of it, and the next is not refused
    and is told nothing. So for the owner's word; the operator's ruling and another agent's decision, each long
    in a field other than `summary`; and, in an agent's session, a message with long words.
  - In an orchestrator's session, a message and a notice with labels that come to more than 10,000: the call is
    not refused, and the line holds whole labels within 480 bytes and how many more there are. The record still
    holds them all.
  - In an agent's session, a notice of rigger's own that names more new files than 10,000 units hold: the
    call is not refused, and the agent is told the notice's line, cut, with how many more files there are.
  - In an agent's session, a message that ends in a copy of the words that say how many wait, with more behind
    it: the telling opens with rigger's own count, ahead of the senders' part, and the copy stands inside it.
  - More peers' messages wait than one call carries, and the owner's word is sent after them: his word is given
    first and once, and then each older message once.
  - A message sent between two such calls is given once, and none left before it is lost.
  - An answer to a question about the run's spec that did not fit is given whole by a later call.
  - Two calls at once, with more due than one carries: no record is given by both, and each is given.

## Notes

- The words that say how many wait are one new text of rigger's own, in the domain's `prompt_surface`, ahead of
  whichever lead-in comes first: `OWNERS_WORDS` or `MESSAGES` in an orchestrator's session, `TELLING` or
  `TELLING_MESSAGES` in an agent's. None of the four carries the count. `OWNERS_WORDS` ("whole and
  unchanged") stays true as it is, and so does "to the end" in `TELLING_MESSAGES`. Its "whole" does not:
  `TELLING_MESSAGES` changes to except rigger's own notice that two runs meet, which is given as its line,
  and to say that such a line is read whole with `rigger graph --show <id>`, as `MESSAGES` says to an
  orchestrator. They are put there and
  not in the four, so that a telling of both kinds says it once.
- The refusal's texts stay (`TELL_HOOK_REFUSAL`, `TELL_HOOK_REFUSED`), for the one record. The two phrases for a
  refusal that holds both kinds (`TELL_HOOK_OPERATOR_AND_MESSAGES`, `TELL_HOOK_OWNER_AND_ORCHESTRATORS`) have
  no use left and go.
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
  `tests/telling_periphery.rs` `:1643`. `:697` holds the refusal for one record and stays.
- Texts that describe either and change with it: `docs/architecture.md:1105`, `:1113`;
  `docs/architecture-addendum-claude-code-integration.md:167`; `docs/handbook/tools-and-context.md:76`;
  `MESSAGES` (`crates/rigger-domain/src/prompt_surface.rs:835`), which says that pieces meet, and that a line
  ending in `...` is read whole by its id, now true of one whose labels are cut too; `crates/rigger-domain/src/docs.rs:460`, from
  which the handbook page and the skill are rendered.
- Giving a long record in parts over several calls was not taken: a session would work for a call or more on
  part of an instruction, and the mark of what was given would have to say how far into a record it had read.
  Nor was a call let through with rigger's words alone that a long record waits for `rigger say --read`: the
  record would then reach the session only if it ran the command, where a refusal reaches it whatever it does.
- Giving a record cut, with a command for the rest, was not taken: no command prints a decision's data whole,
  since `rigger graph --show` prints of its words the `summary` alone, so the rest of a ruling marked given
  would be lost. Nor was marking given what is only named: `rigger say --read` prints what was not given.

## Out

- Telling an agent whose session began after a notice of the files that notice told. An agent at work is
  given the notices sent while it works, as today, and there are fewer.
- Which clones a notice goes to: one of a third run that listens to a shared file is given it, as today.
- Telling that an overlap ended, or that a file left it.
- Messages by `rigger say`, their number and their length.
- What a session is shown where another hook refuses the same call, when this one refuses it too.
- Stopping, holding or reordering a run that meets another.
