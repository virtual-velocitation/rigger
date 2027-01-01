# 243: A read by type costs what it hands back

## Goal

On a record server, a read of a project's records by type passes over everything on the server to hand
back a few. In the three days a server with three live clones had been up, 130,211 records were written
to it and 37.5 billion read from it.

- `read_stream_typed` (`crates/rigger-store-sqlite/src/eventstore/kurrentdb.rs:1150`) is a read of the
  whole log that the server filters by type. From revision 0 it is one pass: 987 MB, about 132,000
  records, over a second.
- From a later revision it passes over all that any project on the server recorded since.
- A read by record id (`read_by_record_id`, `:1211`) is that read, then a look inside each record.
- `last_position` (`:1137`) reads the project's stream newest first until it meets the type. For a type
  that is old or was never recorded, that is the whole stream.

Spec 242 ends the two reads that carried most of the load and lists every reader it leaves. This spec
mends their one cause, where the server is read, so none of them changes. On a server, any read by type, or lookup of a type's
newest record, passes over fewer than 100 records it does not hand back, or it is the one that links that
stretch for all that follow: however long the log is, whatever else is on the server and whoever else reads.

It serves "What is happening now, and does it need me?" in `docs/design/console-intent.md`: a page, a
command and a hook are as quick on an old record as on a new one.

"Reads" means what the server passes over, not what it hands back.

## What exists today

- The records of a group are found by a stream of links on the server, `rigger-group/<stream>/<group>`
  (`group_stream`, `link_event`, `kurrentdb.rs:398`, `:407`). `newest_first` (`:646`) reads such a stream
  from its end and the server puts the record in each link's place.
- A link's own type is `$>`, and every read and subscription leaves out a record of a `$` type
  (`delivered`, `:293`), so no caller sees a link, an older rigger included.
- A grouped append reads the stream's last revision, writes each link and then the records, pinned to that
  revision (`append_linked`, `:452`). Any other append is one write.
- All of a project's run records are in one stream, and the project is in the stream's name
  (`crates/rigger-store-sqlite/src/eventstore/namespace.rs`).
- Most reads from a run's start ask for every type except `PERCEPTION_TYPES`
  (`crates/rigger-domain/src/retention.rs:81`). Both backends now refuse to append those types.
- A local file reads by type from an index, `idx_events_stream_type` (`typed_read_sql`, `sqlite.rs:337`),
  and the newest of a type too. Nothing changes there.

## Design

**The adapter keeps an index by type on the server, and the reader brings it up to date.** For each type of
a stream there is a stream of links, `rigger-type/<stream>/<type>`, one link for each record of the type, in
order. One more stream for the project's, `rigger-typed/<stream>`, holds links too, and its newest names
the revision up to which every record has its link: the **mark**. A stream with no mark has it before its
first record, so a read from revision 0 is there a read from right after the mark.

A read of named types from a revision takes three steps.

1. It reads the mark.
2. It reads the project's own stream from after the mark, or from the revision asked where that is later,
   and keeps the records of the types asked.
3. Where the revision asked is not past the mark, it reads each asked type's links, newest first, back to
   that revision, and leaves out links past the mark, whose records step 2 gave. The records of several
   types are put in order by revision.

**The newest of a type** is looked for in the project's own stream, newest first as today, but only back to
the mark, and then it is the newest link of that type at or before the mark.

**Either one links when it has passed over 100 records or more after the mark,** those it hands back
included. It links every type and not only those asked, always from right after the mark, and then moves the
mark. A read from the mark, from before it or from right after it links what step 2 passed over. One from
later, and a lookup, read on from the mark itself, so the stretch is passed over once more and later reads
are short. What lies between the mark and the revision asked is linked and not handed back.

**A read of every type except some** reads the project's own stream from the revision asked and drops the
types refused. It hands back nearly all it passes over, and the types refused are ones no longer appended.

Why not otherwise:

- *Each append links its record by type, as a grouped append does.* A record an older rigger appends, or any
  record from before the change, has no link and nothing says so, and a read by links alone would leave it
  out in silence. Each of an append's types would also be one more write in its path, and a crash would
  leave links to records never written. An index filled from what is on the log has none of these.
- *The server's own index by type.* KurrentDB keeps one from version 25.1, on by default. It is read only by
  a user in the server's `$admins` group, it is filled after the write, so a record just appended can be
  missing from a read with nothing to say so, it holds every project's records together, and a server that is
  older or has it switched off answers as if there were none.
- *The server's projection by type* (`$et-<type>`). It needs a setting rigger cannot make on a server it
  does not administer, and it is off on the server measured.
- *Reading the project's stream and filtering here.* On a server with one project that is the whole log, and
  all of it sent.
- *A stream per type in place of one per project.* It changes every position and revision on the record.

## Constraints

**The same answers.** Every read hands back the records it hands back today, with the same revisions,
positions, data and times, in the same order, the ones appended just before it included. `assert_contract`
(`crates/rigger-store-sqlite/src/eventstore/contract.rs`) holds that for both stores. Its streams are
shorter than 100 records, so it runs a second time, on a server of its own, over a store that links from
the first record: the number is handed to the adapter's code, and only its tests hand it another. Errors name
the same steps (`read typed`, `last position`). A record that does not open fails the reads that hand it over
and no other: one pulled only to be linked, or to find where a read of links ends, is not opened.

**Records already on the log** are linked by the first read by type or lookup that passes over 100 of them:
one pass over the project's own stream and no other project's.
- It links as it goes, at most 1,000 records at a time, and moves the mark after each. Ended halfway, by a
  hook's time limit or a closed terminal, it loses at most the last step, and the next read goes on from the
  mark.
- The mark is on the server beside the links, so every clone has it, and a restored copy of the log holds
  the links and the mark of that moment.
- It is no command. `rigger status` does it, as any reader does.

**Several readers at once.** A type's links stand in the order of the log and none stands twice. A reader
adds only records past the newest link that is there, on the condition that it still is the newest. Where
another was quicker, it stops linking and answers from what it read. The mark is moved only once every link
up to it is written. A mark that two readers move out of turn says less than is true, never more, so it
costs a longer step 2 and nothing else.

**A linking that fails never fails the read** or the lookup, which has its answer without it. The next one
links.

**Appends are as they are:** the same writes, the same conflicts, the same order of a group's links. An older
rigger beside a newer one appends and reads as today, and what it appends stands after the mark until a read
links it.

**It works on a server rigger does not administer,** with the rights that appending a grouped record needs
today. No command, flag, setting, event type or method of `EventStore` is added, and no code above the
server's adapter changes.

**The proof on a server** is its own count of records read, by the helper spec 242 adds
(`records_the_server_read`, `tests/common/fixtures/kurrentdb.rs`), on a server the fixture `with_kurrentdb`
starts. The count rises by what a filtered read passes over: 50 such reads over 5,000 records raised it by
265,562. Each such test is first seen to fail on today's read, and none is a test of time. A hand-back says
these tests ran and were not skipped.

Otherwise the mechanism is the builder's.

## Done when

This is built after spec 242 has landed. They land in this order. The third needs the second's mark.

- [ ] On a server, a read of every type except some passes over the project's own stream from the revision
  asked and nothing else (`read_stream_typed` with `TypeSelection::Except`). This criterion owns that read.
  Proved by `passes_the_contract` and a test beside it in `kurrentdb.rs`.
  - After a record of the project, 20,000 land on another project's stream, and then three of the project's.
    20 reads from the first record each hand back the four and together raise the server's count by fewer
    than 20,000.
  - A revision past the end and a stream that does not exist read empty, and a damaged record of a refused
    type fails no read.
- [ ] On a server, a read of named types passes over fewer than 100 records it does not hand back, or it is
  the one that links that stretch (`read_stream_typed` with `TypeSelection::Only`, and through it
  `read_by_record_id` and `read_question_records`, which look inside what it hands back). This criterion owns
  the links by type, the mark, when and from where a read links, and the linking of what is already on the
  log. Proved by `passes_the_contract`, run twice, by tests of the steps beside `append_linked`'s, without a
  server, and by tests in `kurrentdb.rs` on one.
  - A log of 10,000 records of other types on the project's stream and 10,000 on another project's, with five
    records of two types among the first, is written as an older rigger leaves it, with no links. One read is
    made and not counted. Then 20 reads, each through a store opened for it, of one type, of both, of a type
    never recorded and by a record's id, together raise the server's count by fewer than 20,000.
  - That log then grows by 10,000 records of other types past the mark and one of a rare type, with no read from
    revision 0 in between. 20 reads of the rare type from a revision 1,000 past the mark, the first included,
    together raise the count by fewer than 50,000.
  - In the tests of the steps, a stretch of 99 records after the mark links nothing. One of 100 is linked whole
    and the next read passes over none of it, and so is a second stretch of 100 after that. With 100 after the
    mark, a read from the mark and one from right after it link, and one from the revision after that, which
    passes over 99, does not. With 101 that one links all 101.
  - On each of these logs, a read from each revision, of one type, of two and of one never recorded, equals
    the project's stream from that revision cut to those types, by revision, position and data: an empty one;
    one with no links; one linked in part, with the revision asked before, at, right after and long after the
    mark; one linked in part, to which an older rigger's records were then added; one where another project holds
    the same types.
  - Stopped after each single write of the linking, the record reads the same, and the next read finishes it.
    Two readers that link the same records at once, one of them from a later revision, taken through each order
    of their writes, both answer rightly and leave each link once and in order. A linking whose writes the
    server refuses leaves the read's answer as it is.
  - A test of its own beside `a_start_is_stored_compressed_and_a_damaged_one_fails_each_read_of_it`, over the
    store that links from the first record, holds a damaged start with a sound one after it. A read of another
    type links past it and succeeds. Then a read of starts that reaches it fails as `read typed`, naming the
    record, and one from the revision right after it succeeds.
- [ ] On a server, a lookup of a type's newest record passes over fewer than 100 records, or it is the one that
  links that stretch (`last_position`). This criterion owns that lookup and that it links, by the second's
  linking. Proved by tests in `kurrentdb.rs`, which hold what follows, and by `passes_the_contract`, whose
  second run reaches a mark here because the lookup itself links.
  - A linked log grows by 10,000 records of other types past the mark, with no read from revision 0 in between.
    20 lookups of a type recorded only at its start and 20 of one never recorded, the first included, together
    raise the server's count by fewer than 50,000.
  - The answer is the newest where that stands before the mark, after it, and where its link stands past a
    mark not yet moved. A damaged start that is linked is still found at its revision.

## Out

What still costs more as the log grows:

- The first read by type or lookup to pass over 100 records of a log with no links is sent the project's whole
  stream, once: up to 987 MB here. Several readers that start together each do it until the mark moves. It adds a link for
  each record, about 0.2 KB each by estimate against a mean record of 7.5 KB: some 26 MB on this log, and 3 %
  of what it grows by after.
- A reader that asks for every decision, lesson or finding is handed every one: the memory list, the
  Briefing's lists, `rigger critique`'s whole meeting, a hook look that has something to tell. That grows with
  what was decided and not with the log: about 65 MB for the decisions here.
- A read by record id still looks in each record of the types it names, for the same cost. A link by id would
  be one more stream for each id.
- A read of every type except some, from a run's own start, is handed the run and grows with it. One of a few
  named types, as the look for a hold is, does not.
- Reads of the whole log that name no type: the graph's catch-up, which goes on from where it was, the pages of
  a run opened in the Briefing, the move of a record onto a server and `rigger validate`. The links make the
  log they pass over longer in records, not much in bytes.

Left as it is:

- The mechanisms of spec 242. They save sending the same records again, which this does not.
- The links by group, and the order in which an append writes them.
- The server's own index, should it one day be open to every user and say how far it has come.
- Removing links, which nothing on a server needs: a record there is never removed from the middle.
