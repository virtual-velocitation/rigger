# 245: Two runs that meet are told once, and no message costs a tool call

## Goal

An orchestrator is told that its run overlaps another live run once, when the overlap begins, and again
only for the files the overlap gains. And a message waiting for a session never costs that session the
tool call it comes with.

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
  `crates/rigger-domain/src/reply.rs:23`), and its labels are not.
- `rigger hook tell` adds what is due beside a call, up to 10,000 UTF-16 units (`ADDED_CONTEXT_CAP`,
  `crates/rigger-driver/src/hooks.rs:336`): past that the host saves the text to a file and shows a
  preview. Where the words are longer, `tell_output` (`src/cli/guard.rs:1245`) refuses the call, with the
  words as the reason, since a refusal's reason is shown whole at any length.
- Everything due is marked given before it is printed: for a clone by `take` (`message_store.rs:366`), for
  an agent by an entry on its run's log (`tell`, `crates/rigger-store-sqlite/src/run_store.rs:721`).

This replaces the notice for each pair of pieces that spec 222 gives, and the refusal by which a long
telling is given under specs 211, 216, 225 and 227. What `list_files` leaves out (spec 314) stays.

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
are any, and the new files. The files come last, since the line is cut at 480 bytes; the labels hold them
all. It names no piece. Its labels are the two runs and the new files.

- No event type, command, flag or key is added.
- A clone of an older rigger on the same record still reads the notice as rigger's own message: what `meets`
  holds stays readable by it, which needs the two entries and their three names, whatever the piece's name
  is. Its own driver goes on sending a notice for each pair of pieces until it is upgraded, and those count.
- When a look is made, what it costs when no run is met, and that it holds nothing up stay as they are.

**A telling never refuses a call.** The hook adds the records due in the order they are told today, the
owner's or the operator's words first, as many as fit whole in what the host shows whole. The rest stay due
and are marked given to nobody. Where any are left, the last line says how many, and that they come with the
next calls or at once with `rigger say --read`. That line counts toward the length.

- What is marked given is what was added and nothing else. The place a clone has read to never passes a
  message left for later. An agent's entry names no answer left for later as `left_out`: that would lose it.
- A record too long to fit alone is given cut, as a long message's line is today, with the command that
  prints it whole (`rigger graph --show <id>`), and is then given. Nothing waits behind it for ever.
- `rigger say --read`, `rigger_messages` and `rigger watch` give what they give today.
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

- [ ] No telling refuses a tool call, and every record due is given once (`tell_output`, `what_is_due`,
  `take`, `tell`, `entry`). This criterion owns what one call carries and what is marked given for it; what is
  due, and to whom, is unchanged. Proved by tests through `rigger hook tell`, in an orchestrator's session and
  in an agent's.
  - Words that come to 10,000 units exactly are added whole. At one more, the call is not refused, what is
    added is within 10,000, its last line says how many wait, and the next calls bring each of the rest
    once, in order, until a call is told nothing.
  - After such a call `rigger say --read` prints exactly what was left, and the next call is told nothing.
  - A record longer than 10,000 alone is given cut with the command for the whole, as a message, as the
    owner's word, as the operator's ruling and as another agent's decision.
  - An answer to a question about the run's spec that did not fit is given by a later call.
  - Two calls at once, with more due than one carries: no record is given by both.
  - A message sent between two such calls is given once, and none left before it is lost.

## Notes

- The refusal's texts (`TELL_HOOK_REFUSAL`, `TELL_HOOK_REFUSED` and the phrases that fill it) have no use
  left and go, with the tests' `refused_to_give`.
- Tests that hold today's behaviour and change with it: in `message_store.rs`
  `two_drivers_that_look_at_once_send_one_notice_of_a_pair` and
  `a_look_tells_of_each_pair_once_and_reads_no_message_where_none_meet`; in the conductor's tests
  `a_driver_tells_of_a_meeting_wherever_its_pieces_files_are_recorded` and
  `a_resumed_run_tells_of_a_meeting_no_process_looked_for_and_looks_once`; in `messages.rs`
  `a_notice_that_two_pieces_meet_is_riggers_own_and_for_the_clone_that_sent_it_too`; in
  `tests/messages_between_clones_periphery.rs` the five on meetings (`:1420` to `:1699`), `:383` and `:3945`; in
  `tests/telling_periphery.rs` `:697` and `:1643`.
- Texts that describe either and change with it: `docs/architecture.md:1105`, `:1113`;
  `docs/architecture-addendum-claude-code-integration.md:167`; `docs/handbook/tools-and-context.md:76`;
  `MESSAGES` (`crates/rigger-domain/src/prompt_surface.rs:835`); `crates/rigger-domain/src/docs.rs:460`, from
  which the handbook page and the skill are rendered.
- Giving each waiting record's id and first line and marking it given, in place of leaving it due, was not
  taken: `rigger say --read` prints only what was not given, so it could not give the rest, and a long
  enough list of lines passes the bound again.

## Out

- Telling an agent whose session began after a notice of the files that notice told. An agent at work is
  given the notices sent while it works, as today, and there are fewer.
- Which clones a notice goes to: one of a third run that listens to a shared file is given it, as today.
- Telling that an overlap ended, or that a file left it.
- Messages by `rigger say`, their number and their length.
- Stopping, holding or reordering a run that meets another.
