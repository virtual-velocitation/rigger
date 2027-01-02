//! BLOCKS (spec 237): the records of ended runs, sealed many to a compressed block in a sqlite file
//! that holds nothing else of them but each block's index entry ([`Block`]) and the position and id of
//! each sealed record. An agent's starts are in blocks of their own and every other record in others,
//! so a read that wants no start opens none.
//!
//! Every block but the newest of its kind has reached the limit it was sealed under, and is never
//! written again. [`seal`] takes the newest in while it has not, so the number of blocks and their size
//! are the same however often a person resets. What reads the records through the event interface reads
//! a sealed file through [`Sealed`].

use std::collections::{BTreeMap, BTreeSet};
use std::iter::Peekable;
use std::sync::Mutex;
use std::vec::IntoIter;

use rigger_domain::eventstore::{
    from_nanos, record_id_of, to_nanos, Appended, Direction, Error, Event, EventBatchSink,
    EventStore, ExpectedRevision, Filter, GroupHead, Position, Revision, Subscription,
    TypeSelection, META_GROUP,
};
use rigger_domain::questions::question_records_by_type;
use rigger_domain::run::live::said_run;
use rigger_domain::run::stamp::Stamp;
use rigger_domain::spawn::TYPE_SPAWN_REQUESTED;
use rusqlite::{params, Connection, Row, Transaction};

use super::frame::{framed_long, opened};
use super::sqlite::{be, holds};

/// The format of the blocks this rigger writes, and the one it reads: a zstd frame over each record's
/// JSON line ([`encode`]) and, after the line, its data.
const FORMAT: i64 = 1;

/// The frame is the last column, so a read of the entries alone reads none of it.
///
/// A rigger from before the blocks reads the table `events` first, and takes a file without one for an
/// archive with no record. So `events` is a view of a table that is not there, whose name is what that
/// rigger's read then fails with. It is not made while the file still holds that table.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS blocks (
  id           INTEGER PRIMARY KEY,
  format       INTEGER NOT NULL,
  runs         TEXT NOT NULL,
  types        TEXT NOT NULL,
  first        INTEGER NOT NULL,
  last         INTEGER NOT NULL,
  records      INTEGER NOT NULL,
  bytes_before INTEGER NOT NULL,
  bytes_after  INTEGER NOT NULL,
  frame        BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS sealed (
  position INTEGER PRIMARY KEY,
  id       TEXT NOT NULL
);
CREATE VIEW IF NOT EXISTS events AS SELECT * FROM \"a newer rigger sealed this file\";
";

/// The table of the position and id of each sealed record.
pub(super) const SEALED: &str = "sealed";

/// Whether `archive` is a sealed file: one that holds the [`TABLES`], which one commit makes together.
pub(super) fn is_sealed(archive: &Connection) -> Result<bool, Error> {
    holds(archive, "blocks")
}

/// The SQL of whether the record `id` is sealed at `position` in the sealed file attached as `file`, both
/// of them SQL themselves: what says that the log's row there is the sealed record and no other.
pub(super) fn sealed_at(file: &str, position: &str, id: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM {file}.{SEALED} s WHERE s.position = {position} AND s.id = {id})"
    )
}

/// Every type there is.
const ALL: TypeSelection = TypeSelection::Except(&[]);

/// A block's index entry: what a read picks the block by, and what the block must hold to be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// Its place among the blocks: a later one is a higher number.
    pub id: i64,
    /// The runs its records name, an empty one among them where a record names none.
    pub runs: BTreeSet<String>,
    pub types: BTreeSet<String>,
    /// The positions of its first and its last record. Those of two blocks may overlap.
    pub first: Position,
    pub last: Position,
    pub records: usize,
    /// Its size before compression and after it.
    pub bytes_before: usize,
    pub bytes_after: usize,
}

impl Block {
    /// The entry of a block of `records`, in log order, of these sizes.
    fn of(id: i64, records: &[Event], bytes_before: usize, bytes_after: usize) -> Self {
        let each = || records.iter();
        Block {
            id,
            runs: each().map(|record| named_run(record).into()).collect(),
            types: each().map(|record| record.type_.clone()).collect(),
            first: records.first().map_or(0, |record| record.position),
            last: records.last().map_or(0, |record| record.position),
            records: records.len(),
            bytes_before,
            bytes_after,
        }
    }

    /// Whether it may hold a record [`read`] hands over for `run` and `types`.
    pub fn may_hold(&self, run: Option<&str>, types: TypeSelection) -> bool {
        self.runs.iter().any(|named| may_be_of(named, run))
            && self.types.iter().any(|type_| types.admits(type_))
    }

    /// Whether it is a block of starts.
    fn of_starts(&self) -> bool {
        self.types.contains(TYPE_SPAWN_REQUESTED)
    }

    /// The error that it does not open, for `why`.
    fn does_not_open(&self, why: impl std::fmt::Display) -> Error {
        be(format!("block {} does not open: {why}", self.id))
    }
}

/// The run `record` names, empty where it names none.
fn named_run(record: &Event) -> &str {
    said_run(record).flatten().unwrap_or_default()
}

/// Whether a record that names the run `named` may be of `run`, any run where that is `None`. One that
/// names none is the project's own where it names its clone, and else of the run it stands in
/// ([`run_of_each`](rigger_domain::run::live::run_of_each)), which no block says: it may be of any, and
/// who asked for a run tells them apart.
fn may_be_of(named: &str, run: Option<&str>) -> bool {
    run.is_none_or(|run| named.is_empty() || named == run)
}

/// Seal `rows`, handed in log order, into the blocks of the file `archive` writes to, making the tables
/// where there are none. A row whose position is sealed already is passed over, whatever its id: the log's
/// row at a sealed position is the sealed record only where `sealed` holds its id there, and then it is
/// passed over only once the block that holds it has opened and been found to hold it still
/// ([`still_holds`]). So each row handed in whose position and id are in `sealed` afterwards reads from a
/// block, and its log may let it go.
///
/// A block takes records until its bytes before compression reach `limit`, which the last of them may
/// pass, and the next begins. The newest block of a kind, where it has not reached `limit`, is taken into
/// the first block written of that kind, its records among the rows in log order. Each block is read back
/// and found equal to the records it was made of before the block it takes the place of is removed.
///
/// Nothing stands until the caller commits. On an error, a block to take in that does not open and a row
/// sealed earlier that no longer reads among them, the caller lets the transaction go, and the file is as
/// it was.
pub fn seal(
    archive: &Transaction,
    rows: impl IntoIterator<Item = Result<Event, Error>>,
    limit: usize,
) -> Result<(), Error> {
    archive.execute_batch(TABLES).map_err(be)?;
    let mut standing: Vec<Standing> = blocks(archive)?.into_iter().map(|b| (b, None)).collect();
    let mut of_starts = None;
    let mut of_others = None;
    for row in rows {
        let row = row?;
        let sql = "INSERT OR IGNORE INTO sealed (position, id) VALUES (?1, ?2)";
        let place = params![row.position, row.id];
        if archive.execute(sql, place).map_err(be)? == 0 {
            let sql = format!("SELECT {}", sealed_at("main", "?1", "?2"));
            if archive.query_row(&sql, place, |r| r.get(0)).map_err(be)? {
                still_holds(archive, &mut standing, &row)?;
            }
            continue;
        }
        let starts = row.type_ == TYPE_SPAWN_REQUESTED;
        let kind = if starts {
            &mut of_starts
        } else {
            &mut of_others
        };
        let filling = match kind {
            Some(filling) => filling,
            None => kind.insert(Filling::newest(archive, starts, limit)?),
        };
        filling.take(row)?;
    }
    for filling in [of_others, of_starts].into_iter().flatten() {
        filling.finish()?;
    }
    Ok(())
}

/// A block the file held before a sealing and, once a row was looked for in it, its records or why it
/// does not open.
type Standing = (Block, Option<Result<Vec<Event>, Error>>);

/// That a block of `standing` opens and holds `row`, which an earlier sealing sealed, as the log does. A
/// block that does not open refuses the row only where no other holds it. The rows are asked about in log
/// order, and a block whose last record is before `row` is let go. An error ends the sealing.
fn still_holds(
    archive: &Connection,
    standing: &mut Vec<Standing>,
    row: &Event,
) -> Result<(), Error> {
    let at = row.position;
    standing.retain(|(block, _)| block.last >= at);
    for (block, opened) in standing.iter_mut().filter(|(block, _)| block.first <= at) {
        opened.get_or_insert_with(|| records(archive, block));
    }
    let held = standing.iter().find_map(|(block, opened)| {
        let records = opened.as_ref()?.as_ref().ok()?;
        let found = records.binary_search_by_key(&at, |record| record.position);
        Some((block, &records[found.ok()?]))
    });
    match held {
        Some((_, record)) if record == row => Ok(()),
        Some((Block { id, .. }, _)) => Err(be(format!(
            "block {id} does not hold the record at {at} as the log does"
        ))),
        None => {
            let unread = standing.drain(..).find_map(|(_, opened)| opened?.err());
            Err(unread.unwrap_or_else(|| be(format!("no block holds the record sealed at {at}"))))
        }
    }
}

/// The block of one kind that is being filled.
struct Filling<'a> {
    archive: &'a Transaction<'a>,
    limit: usize,
    /// The block whose place the written ones take, and its records not yet among `records`.
    earlier: Option<Block>,
    of_earlier: Peekable<IntoIter<Event>>,
    records: Vec<Event>,
    /// `records`, encoded.
    bytes: Vec<u8>,
}

impl<'a> Filling<'a> {
    /// One that takes in the newest block of its kind where that has not reached `limit`.
    fn newest(archive: &'a Transaction<'a>, starts: bool, limit: usize) -> Result<Self, Error> {
        let newest = blocks(archive)?
            .into_iter()
            .rfind(|b| b.of_starts() == starts);
        let earlier = newest.filter(|block| block.bytes_before < limit);
        let of_earlier = match &earlier {
            Some(block) => records(archive, block)?,
            None => Vec::new(),
        };
        Ok(Filling {
            archive,
            limit,
            earlier,
            of_earlier: of_earlier.into_iter().peekable(),
            records: Vec::new(),
            bytes: Vec::new(),
        })
    }

    /// Take `row`, after every record of the earlier block the log holds before it.
    fn take(&mut self, row: Event) -> Result<(), Error> {
        let before = |record: &Event| record.position < row.position;
        while let Some(record) = self.of_earlier.next_if(before) {
            self.add(record)?;
        }
        self.add(row)
    }

    fn add(&mut self, record: Event) -> Result<(), Error> {
        encode(&record, &mut self.bytes)?;
        self.records.push(record);
        if self.bytes.len() >= self.limit {
            self.write()?;
        }
        Ok(())
    }

    /// Write what was taken as one block, read it back as the file holds it, and begin the next.
    fn write(&mut self) -> Result<(), Error> {
        let bytes = std::mem::take(&mut self.bytes);
        let taken = std::mem::take(&mut self.records);
        let frame = framed_long(&bytes).map_err(be)?;
        let block = Block::of(0, &taken, bytes.len(), frame.len());
        drop(bytes);
        let sql = "INSERT INTO blocks
                   (format, runs, types, first, last, records, bytes_before, bytes_after, frame)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
        let row = params![
            FORMAT,
            serde_json::to_string(&block.runs).map_err(be)?,
            serde_json::to_string(&block.types).map_err(be)?,
            block.first,
            block.last,
            block.records,
            block.bytes_before,
            block.bytes_after,
            frame,
        ];
        self.archive.execute(sql, row).map_err(be)?;
        drop(frame);
        let written = blocks(self.archive)?.pop();
        let written = written.ok_or_else(|| be("a block that was written is not there"))?;
        if records(self.archive, &written)? != taken {
            return Err(be(format!(
                "block {} does not read back as the records it was made of",
                written.id
            )));
        }
        Ok(())
    }

    /// Write what is left, and remove the block the written ones hold the records of.
    fn finish(mut self) -> Result<(), Error> {
        while let Some(record) = self.of_earlier.next() {
            self.add(record)?;
        }
        if !self.records.is_empty() {
            self.write()?;
        }
        if let Some(earlier) = self.earlier {
            let sql = "DELETE FROM blocks WHERE id = ?1";
            self.archive.execute(sql, [earlier.id]).map_err(be)?;
        }
        Ok(())
    }
}

/// The entry of every block of the sealed file `archive`, in the order they were written, reading no
/// block; none where the file holds no table of them, as one does whose first sealing stopped. One of a
/// format this rigger does not know is refused: what its entry says cannot be trusted either.
pub fn blocks(archive: &Connection) -> Result<Vec<Block>, Error> {
    if !is_sealed(archive)? {
        return Ok(Vec::new());
    }
    let sql = "SELECT id, format, runs, types, first, last, records, bytes_before, bytes_after
               FROM blocks ORDER BY id";
    let mut stmt = archive.prepare(sql).map_err(be)?;
    let mut rows = stmt.query([]).map_err(be)?;
    let mut blocks = Vec::new();
    while let Some(row) = rows.next().map_err(be)? {
        blocks.push(entry(row)?);
    }
    Ok(blocks)
}

/// The entry in `row`, its format read before anything else of it.
fn entry(row: &Row) -> Result<Block, Error> {
    let id = row.get(0).map_err(be)?;
    let format: i64 = row.get(1).map_err(be)?;
    if format != FORMAT {
        return Err(be(format!(
            "a newer rigger sealed block {id}: its format is {format}, and this rigger reads format \
             {FORMAT}"
        )));
    }
    let names = |column| -> Result<BTreeSet<String>, Error> {
        let names: String = row.get(column).map_err(be)?;
        serde_json::from_str(&names).map_err(be)
    };
    Ok(Block {
        id,
        runs: names(2)?,
        types: names(3)?,
        first: row.get(4).map_err(be)?,
        last: row.get(5).map_err(be)?,
        records: row.get(6).map_err(be)?,
        bytes_before: row.get(7).map_err(be)?,
        bytes_after: row.get(8).map_err(be)?,
    })
}

/// Every record of `block`, in log order, each as it was first read from the log. A block whose checksum
/// does not hold, or that holds other than its entry says, is refused, named.
pub fn records(archive: &Connection, block: &Block) -> Result<Vec<Event>, Error> {
    let sql = "SELECT frame FROM blocks WHERE id = ?1";
    let frame: Vec<u8> = archive
        .query_row(sql, [block.id], |r| r.get(0))
        .map_err(|e| block.does_not_open(e))?;
    let bytes = opened(&frame).map_err(|e| block.does_not_open(e))?;
    let records = decoded(&bytes).ok_or_else(|| block.does_not_open("its records do not read"))?;
    if Block::of(block.id, &records, bytes.len(), frame.len()) != *block {
        return Err(block.does_not_open("it does not hold what its entry says"));
    }
    Ok(records)
}

/// The sealed records of `run`, and those that name none, which may be of another run or of none
/// ([`may_be_of`]), or of every run where that is `None`, of `types`, in log order. It opens the blocks
/// that may hold one ([`Block::may_hold`]) and no other, all as one state of the file, which the
/// transaction `archive` is in holds.
pub fn read(
    archive: &Connection,
    run: Option<&str>,
    types: TypeSelection,
) -> Result<Vec<Event>, Error> {
    let mut read = Vec::new();
    for block in blocks(archive)? {
        if block.may_hold(run, types) {
            let held = records(archive, &block)?.into_iter();
            read.extend(held.filter(|e| may_be_of(named_run(e), run) && types.admits(&e.type_)));
        }
    }
    read.sort_by_key(|record| record.position);
    Ok(read)
}

/// A sealed file as the event store its records were read from before: each read answers what a store
/// with a row for each of them does. It takes no record, and every read is of the file as it stood when
/// this was opened, whatever a reset writes there meanwhile.
pub(super) struct Sealed {
    /// In one read transaction, which is over when this is dropped.
    archive: Mutex<Connection>,
    /// The run whose records are wanted, with those that name none ([`read`]); `None` for every run.
    run: Option<String>,
    /// The last page, for the next to go on from.
    paged: Mutex<Option<Paged>>,
}

/// Where a page of a [`Sealed`] ended. The walk may be past that place, over records the page did not hand
/// over: those of another run, which no page does, and those its filter refuses, which only a page under
/// the same filter does not either.
struct Paged {
    /// The place of the last record handed over, or the one the page was asked from where it held none.
    end: Position,
    filter: Filter,
    walk: Walk,
}

impl Sealed {
    /// The sealed file `archive` is open on, a block of an unknown format refused ([`blocks`]).
    pub(super) fn of(archive: Connection, run: Option<&str>) -> Result<Self, Error> {
        archive.execute_batch("BEGIN").map_err(be)?;
        blocks(&archive)?;
        Ok(Sealed {
            archive: Mutex::new(archive),
            run: run.map(String::from),
            paged: Mutex::new(None),
        })
    }

    /// The records of `types` whose stream `of` admits, in log order.
    fn read(&self, types: TypeSelection, of: impl Fn(&str) -> bool) -> Result<Vec<Event>, Error> {
        let mut records = read(&self.archive.lock().unwrap(), self.run.as_deref(), types)?;
        records.retain(|record| of(&record.stream));
        Ok(records)
    }

    fn of_stream(&self, stream: &str, types: TypeSelection) -> Result<Vec<Event>, Error> {
        self.read(types, |named| named == stream)
    }
}

/// Why a sealed file refuses an append, and a subscription, which delivers what is appended.
fn takes_no_more<T>() -> Result<T, Error> {
    Err(be("a sealed archive takes no more records"))
}

/// `events`, which are in their forward order, in the order `dir` reads them.
fn directed(mut events: Vec<Event>, dir: Direction) -> Vec<Event> {
    if matches!(dir, Direction::Backward) {
        events.reverse();
    }
    events
}

impl EventStore for Sealed {
    fn append(&self, _: &str, _: ExpectedRevision, _: &[Event]) -> Result<Appended, Error> {
        takes_no_more()
    }

    fn read_stream(
        &self,
        stream: &str,
        from: Revision,
        dir: Direction,
    ) -> Result<Vec<Event>, Error> {
        let mut events = self.of_stream(stream, ALL)?;
        events.retain(|event| event.revision >= from);
        events.sort_by_key(|event| event.revision);
        Ok(directed(events, dir))
    }

    fn read_all(
        &self,
        from: Position,
        dir: Direction,
        filter: &Filter,
    ) -> Result<Vec<Event>, Error> {
        let mut events = self.read(ALL, |stream| filter.admits(stream))?;
        events.retain(|event| event.position > from);
        Ok(directed(events, dir))
    }

    /// A page asked from where the last one ended, under the same filter, goes on in the blocks that one
    /// had open ([`Paged`]), so a file read by pages is opened a block at a time and each block once.
    fn read_all_page(
        &self,
        from: Position,
        filter: &Filter,
        max: usize,
    ) -> Result<Vec<Event>, Error> {
        let archive = self.archive.lock().unwrap();
        let run = self.run.as_deref();
        let mut paged = self.paged.lock().unwrap();
        let mut walk = match paged.take_if(|last| last.end == from && last.filter == *filter) {
            Some(last) => last.walk,
            None => Walk::from(&archive, from, run)?,
        };
        let mut page = Vec::new();
        while page.len() < max {
            let Some(event) = walk.next(&archive)? else {
                break;
            };
            if may_be_of(named_run(&event), run) && filter.admits(&event.stream) {
                page.push(event);
            }
        }
        *paged = Some(Paged {
            end: page.last().map_or(from, |event| event.position),
            filter: filter.clone(),
            walk,
        });
        Ok(page)
    }

    fn log_head(&self) -> Result<Option<Position>, Error> {
        let blocks = blocks(&self.archive.lock().unwrap())?;
        Ok(blocks.iter().map(|block| block.last).max())
    }

    fn subscribe_all(&self, _: Position, _: &Filter) -> Result<Subscription, Error> {
        takes_no_more()
    }

    fn subscribe_stream(&self, _: &str, _: Revision) -> Result<Subscription, Error> {
        takes_no_more()
    }

    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        let events = self.of_stream(stream, TypeSelection::Only(&[event_type]))?;
        Ok(events.last().map(|event| event.revision))
    }

    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        if from <= 0 {
            return self.of_stream(stream, selection);
        }
        // The event the read starts at may be of a type it does not hand back.
        let Some(start) = (self.read_stream(stream, from, Direction::Forward)?.first())
            .map(|event| event.position)
        else {
            return Ok(Vec::new());
        };
        let mut events = self.of_stream(stream, selection)?;
        events.retain(|event| event.position >= start);
        Ok(events)
    }

    fn read_stream_positions(
        &self,
        stream: &str,
        batch: usize,
        sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let events = self.of_stream(stream, ALL)?;
        super::in_batches(events.iter().map(|event| Ok(event.position)), batch, sink)
    }

    fn read_stream_batched(
        &self,
        stream: &str,
        from: Revision,
        batch: usize,
        sink: &mut EventBatchSink,
    ) -> Result<(), Error> {
        let Some(head) = (self.of_stream(stream, ALL)?.last()).map(|event| event.position) else {
            return Ok(());
        };
        let events = self.read_stream(stream, from, Direction::Forward)?;
        super::in_batches(events.into_iter().map(Ok), batch, &mut |events| {
            sink(events, head)
        })
    }

    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        let newest = self.read_group(stream, group, 0)?.pop();
        Ok(newest.map(|event| GroupHead {
            position: event.position,
            type_: event.type_,
            meta: event.meta,
        }))
    }

    fn read_group(&self, stream: &str, group: &str, after: Position) -> Result<Vec<Event>, Error> {
        let mut events = self.of_stream(stream, ALL)?;
        events.retain(|event| {
            event.position > after && event.meta.get(META_GROUP).is_some_and(|of| of == group)
        });
        Ok(events)
    }

    fn read_by_record_id(
        &self,
        stream: &str,
        types: &[&str],
        id: &str,
    ) -> Result<Vec<Event>, Error> {
        let mut events = self.of_stream(stream, TypeSelection::Only(types))?;
        events.retain(|event| record_id_of(&event.data).as_deref() == Some(id));
        Ok(events)
    }

    fn read_question_records(&self, stream: &str) -> Result<Vec<Event>, Error> {
        question_records_by_type(self, stream)
    }

    fn whose(&self) -> Option<&Stamp> {
        None
    }
    fn new_id(&self) -> String {
        super::ids::new_id()
    }
}

/// A read of a sealed file a record at a time, in log order. It opens a block when it comes to the
/// block's first record and lets each record go as it hands it over, so it holds no more than the
/// blocks whose places overlap.
struct Walk {
    /// The blocks it has not come to, the next one last.
    ahead: Vec<Block>,
    /// What is still to hand over of the blocks it has come to.
    held: BTreeMap<Position, Event>,
    /// The place of the last record it handed over, or the one it began past.
    past: Position,
}

impl Walk {
    /// One over every record past `past` in the blocks that may hold one of `run`, where one is given.
    fn from(archive: &Connection, past: Position, run: Option<&str>) -> Result<Self, Error> {
        let mut ahead = blocks(archive)?;
        ahead.retain(|block| block.last > past && block.may_hold(run, ALL));
        ahead.sort_by_key(|block| std::cmp::Reverse(block.first));
        Ok(Walk {
            ahead,
            held: BTreeMap::new(),
            past,
        })
    }

    fn next(&mut self, archive: &Connection) -> Result<Option<Event>, Error> {
        let (held, past) = (&mut self.held, self.past);
        let comes_to = |held: &BTreeMap<Position, Event>, block: &Block| {
            held.keys().next().is_none_or(|next| block.first < *next)
        };
        while let Some(block) = self.ahead.pop_if(|block| comes_to(held, block)) {
            let to_come = records(archive, &block)?.into_iter();
            held.extend(
                to_come
                    .filter(|event| event.position > past)
                    .map(|event| (event.position, event)),
            );
        }
        let next = held.pop_first().map(|(_, event)| event);
        self.past = next.as_ref().map_or(past, |event| event.position);
        Ok(next)
    }
}

/// What a record's line says of it: its position, revision, stream, type, id, valid and recorded time
/// in nanoseconds, stamps, and the bytes of data that follow the line.
type Line = (
    Position,
    Revision,
    String,
    String,
    String,
    i64,
    i64,
    BTreeMap<String, String>,
    usize,
);

/// Append `record` to `bytes`: its [`Line`] as JSON, which holds no line break, then its data.
fn encode(record: &Event, bytes: &mut Vec<u8>) -> Result<(), Error> {
    let line = (
        record.position,
        record.revision,
        &record.stream,
        &record.type_,
        &record.id,
        to_nanos(record.valid_from),
        to_nanos(record.recorded_at),
        &record.meta,
        record.data.len(),
    );
    serde_json::to_writer(&mut *bytes, &line).map_err(be)?;
    bytes.push(b'\n');
    bytes.extend_from_slice(&record.data);
    Ok(())
}

/// The records [`encode`] made `bytes` of, or `None` where it made no such bytes.
fn decoded(mut bytes: &[u8]) -> Option<Vec<Event>> {
    let mut records = Vec::new();
    while !bytes.is_empty() {
        let end = bytes.iter().position(|byte| *byte == b'\n')?;
        let (line, rest) = (&bytes[..end], &bytes[end + 1..]);
        let (position, revision, stream, type_, id, valid_from, recorded_at, meta, size): Line =
            serde_json::from_slice(line).ok()?;
        let (data, rest) = rest.split_at_checked(size)?;
        records.push(Event {
            id,
            stream,
            type_,
            data: data.to_vec(),
            meta,
            valid_from: from_nanos(valid_from),
            recorded_at: from_nanos(recorded_at),
            position,
            revision,
        });
        bytes = rest;
    }
    Some(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
    use crate::run::META_RUN_ID;
    use crate::spawn::TYPE_SPAWN_REQUESTED;
    use crate::test_support::{at, ev, positions_of, prose};
    use rusqlite::types::Value;
    use std::time::Duration;

    /// A limit no block of these tests reaches.
    const ROOMY: usize = 128 << 20;

    /// The record the log holds at `position`, of the run `run`, or naming none where that is empty.
    fn record(position: Position, type_: &str, run: &str, data: &str) -> Event {
        let mut event = ev(type_, data);
        event.stream = "run".into();
        event.position = position;
        event.revision = position as i64 + 3;
        event.valid_from = at(position) + Duration::from_nanos(1);
        event.recorded_at = at(position + 100) + Duration::from_nanos(2);
        match run {
            "" => event,
            run => event.with_meta(META_RUN_ID, run),
        }
    }

    /// An agent's start of `run` at `position`, saying what no other does.
    fn start(position: Position, run: &str) -> Event {
        record(position, TYPE_SPAWN_REQUESTED, run, &prose(position))
    }

    fn verdict(position: Position, run: &str) -> Event {
        record(position, TYPE_GATE_VERDICT, run, "{}")
    }

    fn empty() -> Connection {
        Connection::open_in_memory().unwrap()
    }

    /// One reset's sealing of `rows`, committed where it is not refused.
    fn reset(archive: &mut Connection, rows: &[Event], limit: usize) -> Result<(), String> {
        let tx = archive.transaction().unwrap();
        seal(&tx, rows.iter().cloned().map(Ok), limit).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    fn read_of(
        archive: &mut Connection,
        run: Option<&str>,
        types: TypeSelection,
    ) -> Result<Vec<Event>, String> {
        let tx = archive.transaction().unwrap();
        read(&tx, run, types).map_err(|e| e.to_string())
    }

    /// Every row of both tables as the file holds it, a block's first and in the order they were
    /// written.
    fn as_stored(archive: &Connection) -> Vec<Vec<Value>> {
        let rows = |table: &str| -> Vec<Vec<Value>> {
            let sql = format!("SELECT * FROM {table} ORDER BY 1");
            let mut stmt = archive.prepare(&sql).unwrap();
            let columns = stmt.column_count();
            let rows = stmt.query_map([], |r| (0..columns).map(|c| r.get(c)).collect());
            rows.unwrap().collect::<Result<_, _>>().unwrap()
        };
        [rows("blocks"), rows("sealed")].concat()
    }

    /// The runs, the first and last position and the number of records of each block that holds
    /// `type_`, in the order they were written.
    fn entries(archive: &Connection, type_: &str) -> Vec<(String, Position, Position, usize)> {
        let mut blocks = blocks(archive).unwrap();
        blocks.retain(|block| block.types == BTreeSet::from([type_.to_string()]));
        let said = |block: Block| {
            let runs = Vec::from_iter(block.runs).join(" ");
            (runs, block.first, block.last, block.records)
        };
        blocks.into_iter().map(said).collect()
    }

    /// BLOCKS FILL: given a limit two starts reach, a reset takes the newest block in, fills it and
    /// begins the next; a later one leaves the full blocks byte for byte, a start recorded late for a
    /// sealed run is sealed with what is due beside it, and a run with starts in several blocks reads
    /// whole and in order. Sealing what is sealed again changes nothing, and neither does another
    /// record at a sealed one's position.
    #[test]
    fn a_reset_fills_the_newest_block_and_leaves_the_full_ones() {
        const LIMIT: usize = 2000;
        let entry = |runs: &str, first, last, records| (runs.to_string(), first, last, records);
        let first = [start(1, "a"), verdict(2, "a")];
        let second = [start(3, "b"), start(5, "a"), start(6, "a"), start(7, "b")];
        let third = [start(4, "a"), start(8, "b"), verdict(9, "b")];
        let mut archive = empty();

        reset(&mut archive, &first, LIMIT).unwrap();
        assert_eq!(
            entries(&archive, TYPE_SPAWN_REQUESTED),
            [entry("a", 1, 1, 1)]
        );

        reset(&mut archive, &second, LIMIT).unwrap();
        let full = [entry("a b", 1, 3, 2), entry("a", 5, 6, 2)];
        assert_eq!(
            entries(&archive, TYPE_SPAWN_REQUESTED),
            [&full[..], &[entry("b", 7, 7, 1)]].concat()
        );
        let holds_the_full = |row: &Vec<Value>| [row[4].clone(), row[5].clone()];
        let full_rows = |archive: &Connection| {
            let mut rows = as_stored(archive);
            let full = [[1, 3], [5, 6]].map(|places| places.map(Value::Integer));
            rows.retain(|row| row.len() > 2 && full.contains(&holds_the_full(row)));
            rows
        };
        let before = full_rows(&archive);
        assert_eq!(before.len(), 2);

        reset(&mut archive, &third, LIMIT).unwrap();
        assert_eq!(
            entries(&archive, TYPE_SPAWN_REQUESTED),
            [&full[..], &[entry("a b", 4, 7, 2), entry("b", 8, 8, 1)]].concat()
        );
        assert_eq!(
            entries(&archive, TYPE_GATE_VERDICT),
            [entry("a b", 2, 9, 2)]
        );
        assert_eq!(full_rows(&archive), before);

        let mut all = [&first[..], &second, &third].concat();
        all.sort_by_key(|record| record.position);
        let of = |run: &str| -> Vec<Event> {
            let its = |record: &&Event| record.meta[META_RUN_ID] == run;
            all.iter().filter(its).cloned().collect()
        };
        assert_eq!(read_of(&mut archive, None, ALL), Ok(all.clone()));
        assert_eq!(positions_of(&of("a")), [1, 2, 4, 5, 6]);
        assert_eq!(read_of(&mut archive, Some("a"), ALL), Ok(of("a")));
        assert_eq!(read_of(&mut archive, Some("b"), ALL), Ok(of("b")));

        let stood = as_stored(&archive);
        reset(&mut archive, &all, LIMIT).unwrap();
        reset(&mut archive, &[start(5, "a")], LIMIT).unwrap();
        assert_eq!(as_stored(&archive), stood);
    }

    /// A ROW SEALED EARLIER IS PASSED OVER ONLY WHERE IT STILL READS, since its place in `sealed` says that
    /// it was sealed once: the block that holds it, a full one too, opens and holds a record equal to it,
    /// or the sealing is refused and nothing changed. A damaged block that holds none of the rows refuses
    /// nothing, though their places lie among its own.
    #[test]
    fn a_row_sealed_earlier_is_passed_over_only_where_its_block_still_holds_it() {
        const LIMIT: usize = 2000;
        let [one, two, three, five, seven] = [1, 2, 3, 5, 7].map(|at| start(at, "a"));
        let four = verdict(4, "a");
        let mut differing = three.clone();
        differing.data = b"{}".to_vec();
        let mut foreign = differing.clone();
        foreign.id = "of another log".into();
        let damage =
            |id| format!("UPDATE blocks SET frame = zeroblob(bytes_after) WHERE id = {id}");
        let broken =
            |id| format!("event store: block {id} does not open: Unknown frame descriptor");
        // (what was done to the blocks, the rows handed in again, why they are refused)
        let cases: [(String, Vec<&Event>, Option<String>); 10] = [
            (
                String::new(),
                vec![&one, &two, &three, &four, &five, &seven],
                None,
            ),
            (String::new(), vec![&foreign], None),
            (
                String::new(),
                vec![&differing],
                Some("event store: block 2 does not hold the record at 3 as the log does".into()),
            ),
            (damage(1), vec![&one], Some(broken(1))),
            (damage(1), vec![&two, &five], Some(broken(1))),
            (damage(1), vec![&two, &three, &four, &seven], None),
            (damage(2), vec![&one, &three], Some(broken(2))),
            (damage(2), vec![&one, &four, &five, &seven], None),
            (damage(3), vec![&one, &seven], Some(broken(3))),
            (
                "DELETE FROM blocks WHERE id = 2".into(),
                vec![&three],
                Some("event store: no block holds the record sealed at 3".into()),
            ),
        ];
        for (done, rows, refused) in cases {
            let mut archive = empty();
            for sealed in [&[&one, &five][..], &[&two, &three], &[&seven], &[&four]] {
                let sealed: Vec<Event> = sealed.iter().copied().cloned().collect();
                reset(&mut archive, &sealed, LIMIT).unwrap();
            }
            // The first two are full, and the places of the second lie among the first's.
            let entry = |first, last, records| ("a".to_string(), first, last, records);
            assert_eq!(
                entries(&archive, TYPE_SPAWN_REQUESTED),
                [entry(1, 5, 2), entry(2, 3, 2), entry(7, 7, 1)]
            );
            archive.execute_batch(&done).unwrap();
            let stood = as_stored(&archive);

            let again: Vec<Event> = rows.into_iter().cloned().collect();
            let answer = reset(&mut archive, &again, LIMIT);

            let case = format!("{done:?}, {:?}", positions_of(&again));
            assert_eq!(answer, refused.map_or(Ok(()), Err), "{case}");
            assert_eq!(as_stored(&archive), stood, "{case}");
        }
    }

    /// A block takes the next record while its bytes are under the limit and none once they reach it,
    /// and how many blocks there are is the same whether the records come in one reset or in one each. A
    /// full one is never written again.
    #[test]
    fn a_block_is_full_at_its_limit_however_many_resets_fill_it() {
        let starts = [1, 2, 3].map(|position| start(position, "a"));
        let mut alone = empty();
        reset(&mut alone, &starts[..1], ROOMY).unwrap();
        let n = blocks(&alone).unwrap()[0].bytes_before;
        // (the limit, the bytes before compression of each block)
        let cases = [
            (1, vec![n, n, n]),
            (n, vec![n, n, n]),
            (n + 1, vec![2 * n, n]),
            (2 * n, vec![2 * n, n]),
            (2 * n + 1, vec![3 * n]),
        ];
        for (limit, sizes) in cases {
            for at_once in [3, 1] {
                let mut archive = empty();
                let mut full: Vec<Block> = Vec::new();
                for due in starts.chunks(at_once) {
                    reset(&mut archive, due, limit).unwrap();
                    let mut now = blocks(&archive).unwrap();
                    now.retain(|block| block.bytes_before >= limit);
                    assert!(
                        now.starts_with(&full),
                        "limit {limit}: a full block is left"
                    );
                    full = now;
                }
                let blocks = blocks(&archive).unwrap();
                let found: Vec<usize> = blocks.iter().map(|block| block.bytes_before).collect();
                assert_eq!(found, sizes, "limit {limit}, {at_once} to a reset");
                assert_eq!(read_of(&mut archive, None, ALL), Ok(starts.to_vec()));
            }
        }
    }

    /// The records of a block taken in are carried over wherever they lie among the due rows, as two
    /// clones' runs interleave them: one the log holds after the last due row too, whether it stays in
    /// the block being written or goes to the next.
    #[test]
    fn a_block_taken_in_keeps_its_records_past_the_last_due_row() {
        let sealed = [start(2, "a"), start(5, "a")];
        let due = [start(1, "b"), start(3, "b")];
        let all = [&due[0], &sealed[0], &due[1], &sealed[1]].map(Event::clone);
        let mut alone = empty();
        reset(&mut alone, &sealed, ROOMY).unwrap();
        let two = blocks(&alone).unwrap()[0].bytes_before;
        // (the limit, the first and last position and the number of records of each block)
        let cases = [
            (ROOMY, vec![(1, 5, 4)]),
            (two + 1, vec![(1, 3, 3), (5, 5, 1)]),
        ];
        for (limit, written) in cases {
            let mut archive = empty();
            reset(&mut archive, &sealed, limit).unwrap();
            reset(&mut archive, &due, limit).unwrap();
            let blocks = blocks(&archive).unwrap();
            let found: Vec<_> = (blocks.iter())
                .map(|block| (block.first, block.last, block.records))
                .collect();
            assert_eq!(found, written, "limit {limit}");
            assert_eq!(read_of(&mut archive, None, ALL), Ok(all.to_vec()));
            assert_eq!(read_of(&mut archive, Some("a"), ALL), Ok(sealed.to_vec()));
        }
    }

    /// A read opens the blocks their entries say may hold what it asks for, and no other: with every
    /// other block damaged it answers, and with one of them damaged it is refused, naming the block. A
    /// block that holds a record naming no run is among those of every run, since no block says whose
    /// that record is.
    #[test]
    fn a_read_opens_the_blocks_it_picks_by_run_and_type_alone() {
        let records = [
            start(1, "a"),
            verdict(2, "a"),
            start(3, "b"),
            verdict(4, ""),
            record(5, TYPE_DECISION_MADE, "b", "{}"),
        ];
        let damage = |archive: &Connection, block: &Block| {
            let sql = "UPDATE blocks SET frame = zeroblob(bytes_after) WHERE id = ?1";
            assert_eq!(archive.execute(sql, [block.id]).unwrap(), 1);
        };
        let starts = &[TYPE_SPAWN_REQUESTED][..];
        // (the run asked for, the types asked for, the positions of what is read)
        let cases: [(Option<&str>, TypeSelection, &[Position]); 8] = [
            (None, ALL, &[1, 2, 3, 4, 5]),
            (None, TypeSelection::Only(starts), &[1, 3]),
            (None, TypeSelection::Except(starts), &[2, 4, 5]),
            (None, TypeSelection::Only(&[]), &[]),
            (Some("a"), ALL, &[1, 2, 4]),
            (Some("a"), TypeSelection::Only(starts), &[1]),
            (Some("b"), TypeSelection::Except(starts), &[4, 5]),
            (Some("c"), ALL, &[4]),
        ];
        for (run, types, read) in cases {
            let case = format!("{run:?} {types:?}");
            let mut archive = empty();
            // A limit of one byte: each record is a block of its own.
            reset(&mut archive, &records, 1).unwrap();
            let blocks = blocks(&archive).unwrap();
            assert_eq!(blocks.len(), records.len());
            let (picked, others): (Vec<_>, Vec<_>) =
                blocks.iter().partition(|block| read.contains(&block.first));
            others.iter().for_each(|block| damage(&archive, block));
            let mut asked = records.to_vec();
            asked.retain(|record| read.contains(&record.position));
            assert_eq!(read_of(&mut archive, run, types), Ok(asked), "{case}");
            if let Some(block) = picked.first() {
                damage(&archive, block);
                let refused = format!(
                    "event store: block {} does not open: Unknown frame descriptor",
                    block.id
                );
                assert_eq!(read_of(&mut archive, run, types), Err(refused), "{case}");
            }
        }
    }

    /// NOTHING DAMAGED IS PASSED OVER: a block of a format this rigger does not know, or whose frame
    /// or entry does not hold, refuses a read and the reset that would take it in, and that reset
    /// leaves it and the record of what is sealed as they were.
    #[test]
    fn a_block_that_does_not_hold_refuses_the_read_and_the_reset() {
        fn set(archive: &Connection, what: &str, to: impl rusqlite::ToSql) {
            let changed = archive.execute(&format!("UPDATE blocks SET {what} = ?1"), [to]);
            assert_eq!(changed.unwrap(), 1);
        }
        const OPENS_NOT: &str = "event store: block 1 does not open: ";
        const NOT_AS_SAID: &str = "it does not hold what its entry says";
        // (what was done to the block, what rigger says of it)
        type Damage = fn(&Connection);
        let cases: [(Damage, String); 7] = [
            (
                |archive| set(archive, "format", 2),
                "event store: a newer rigger sealed block 1: its format is 2, and this rigger reads \
                 format 1"
                    .into(),
            ),
            (
                // The checksum is the frame's last four bytes.
                |archive| {
                    let frame = archive.query_row("SELECT frame FROM blocks", [], |r| r.get(0));
                    let mut frame: Vec<u8> = frame.unwrap();
                    *frame.last_mut().unwrap() ^= 1;
                    set(archive, "frame", frame);
                },
                format!("{OPENS_NOT}Restored data doesn't match checksum"),
            ),
            (
                |archive| set(archive, "records", 3),
                format!("{OPENS_NOT}{NOT_AS_SAID}"),
            ),
            (
                |archive| set(archive, "records", 1),
                format!("{OPENS_NOT}{NOT_AS_SAID}"),
            ),
            (
                |archive| set(archive, "runs", r#"["a"]"#),
                format!("{OPENS_NOT}{NOT_AS_SAID}"),
            ),
            (
                |archive| set(archive, "bytes_after", 1),
                format!("{OPENS_NOT}{NOT_AS_SAID}"),
            ),
            (
                |archive| set(archive, "frame", zstd::bulk::compress(b"none", 3).unwrap()),
                format!("{OPENS_NOT}its records do not read"),
            ),
        ];
        for (damage, refused) in cases {
            let mut archive = empty();
            reset(&mut archive, &[start(1, "a"), start(2, "b")], ROOMY).unwrap();
            damage(&archive);
            let stood = as_stored(&archive);
            assert_eq!(read_of(&mut archive, None, ALL).as_ref(), Err(&refused));
            assert_eq!(
                reset(&mut archive, &[start(3, "b")], ROOMY),
                Err(refused.clone())
            );
            assert_eq!(as_stored(&archive), stood, "{refused}");
        }
    }

    /// THE EARLIER BLOCK IS THE ONLY COPY OF ITS RECORDS: where the block a reset writes in its place
    /// does not read back as what it was made of, the reset is refused and the earlier block stands.
    #[test]
    fn a_block_taken_in_stays_until_the_new_one_reads_back_as_its_records() {
        let written = |data: &str| record(1, TYPE_SPAWN_REQUESTED, "a", data);
        let due = record(2, TYPE_SPAWN_REQUESTED, "a", "{}");
        // A block whose entry says what the one under test says and whose first record differs.
        let mut other = empty();
        reset(&mut other, &[written("other"), due.clone()], ROOMY).unwrap();
        let sql = "SELECT 'bytes_after = ' || bytes_after || ', frame = X''' || hex(frame) || ''''
                   FROM blocks";
        let of_the_other: String = other.query_row(sql, [], |r| r.get(0)).unwrap();
        // (what the file holds in place of what is written to it, what rigger says of it)
        let cases = [
            (
                "frame = zeroblob(length(frame))".to_string(),
                "event store: block 2 does not open: Unknown frame descriptor",
            ),
            (
                of_the_other,
                "event store: block 2 does not read back as the records it was made of",
            ),
        ];
        for (held, refused) in cases {
            let mut archive = empty();
            reset(&mut archive, &[written("first")], ROOMY).unwrap();
            let stood = as_stored(&archive);
            let faulty = format!(
                "CREATE TEMP TRIGGER faulty AFTER INSERT ON main.blocks
                 BEGIN UPDATE blocks SET {held} WHERE id = NEW.id; END"
            );
            archive.execute_batch(&faulty).unwrap();
            assert_eq!(
                reset(&mut archive, std::slice::from_ref(&due), ROOMY),
                Err(refused.to_string())
            );
            assert_eq!(as_stored(&archive), stood, "{refused}");
        }
    }

    /// A PAGE GOES ON WHERE THE LAST ONE ENDED: read by pages of any size, a sealed file hands each
    /// record once, in order, and holds between two of them what is still to come of the blocks it has
    /// reached and nothing of any other, so no more than the blocks whose places overlap.
    #[test]
    fn a_sealed_file_read_by_pages_holds_only_the_blocks_it_is_among() {
        // Two starts to a block, and the verdicts in one that lies over the first two.
        let records: Vec<Event> = (1..=9)
            .map(|at| match at {
                2 | 4 => verdict(at, "a"),
                _ => start(at, "a"),
            })
            .collect();
        let holds = |block: &Block, place: Position| {
            let of_verdicts = block.types.contains(TYPE_GATE_VERDICT);
            (block.first..=block.last).contains(&place) && of_verdicts == [2, 4].contains(&place)
        };
        for size in 1..=10 {
            let mut archive = empty();
            reset(&mut archive, &records, 2000).unwrap();
            let blocks = blocks(&archive).unwrap();
            assert_eq!(blocks.len(), 5);
            let sealed = Sealed::of(archive, None).unwrap();
            let mut read = Vec::new();
            let mut last = 0;
            loop {
                let page = sealed.read_all_page(last, &Filter::default(), size);
                let page = page.unwrap();
                let Some(end) = page.last() else { break };
                assert!(page.len() <= size, "{} for {size}", page.len());
                last = end.position;
                read.extend(page);
                let reached =
                    |place: &Position| blocks.iter().any(|b| b.first <= last && holds(b, *place));
                let to_come = (last + 1..=9).filter(reached);
                let held = sealed.paged.lock().unwrap();
                let held = held.as_ref().unwrap().walk.held.keys().copied();
                assert_eq!(
                    held.collect::<Vec<_>>(),
                    to_come.collect::<Vec<_>>(),
                    "held past {last}, {size} to a page"
                );
            }
            assert_eq!(read, records, "{size} to a page");
        }
    }

    /// A page asked from another place than the last one ended at is read from there; and one that meets
    /// a block that does not open fails however often it is asked, where the pages before it do not.
    #[test]
    fn a_page_is_read_from_the_place_it_is_asked_from() {
        let records: Vec<Event> = (1..=6).map(|at| start(at, "a")).collect();
        let mut archive = empty();
        reset(&mut archive, &records, 2000).unwrap();
        let third = blocks(&archive).unwrap().pop().unwrap();
        assert_eq!((third.id, third.first), (3, 5));
        let damage = "UPDATE blocks SET frame = zeroblob(bytes_after) WHERE id = 3";
        archive.execute_batch(damage).unwrap();
        let sealed = Sealed::of(archive, None).unwrap();
        let page = |from, max| {
            let page = sealed.read_all_page(from, &Filter::default(), max);
            page.map(|page| positions_of(&page))
                .map_err(|e| e.to_string())
        };
        let refused = "event store: block 3 does not open: Unknown frame descriptor";
        // (the place a page is asked from, how many records, what it answers)
        type Asked<'a> = (Position, usize, Result<Vec<Position>, &'a str>);
        let cases: [Asked; 9] = [
            (0, 2, Ok(vec![1, 2])),
            (2, 1, Ok(vec![3])),
            (1, 2, Ok(vec![2, 3])),
            (1, 0, Ok(vec![])),
            (3, 1, Ok(vec![4])),
            (4, 1, Err(refused)),
            (4, 1, Err(refused)),
            (3, 2, Err(refused)),
            (6, 1, Ok(vec![])),
        ];
        for (from, max, answer) in cases {
            let answer = answer.map_err(String::from);
            assert_eq!(page(from, max), answer, "{max} from {from}");
        }
    }

    /// A page goes on in the block the last one opened, and opens it no second time: overwritten in
    /// between, that block still hands over the rest of its records. So it does where the last page passed
    /// over records after the last it handed over, of another run or of a stream its filter does not admit,
    /// and the page that finds nothing more opens nothing either. A page under another filter is read from
    /// its place, since what the last one passed over may be its own.
    #[test]
    fn a_page_opens_no_block_the_last_one_had_open() {
        let mut elsewhere = start(5, "a");
        elsewhere.stream = "other".into();
        let records = [
            start(1, "a"),
            start(2, "b"),
            start(3, "a"),
            start(4, "b"),
            elsewhere,
        ];
        let under = |prefix: &str| Filter {
            stream_prefix: Some(prefix.into()),
        };
        let refused = "event store: block 1 does not open: Unknown frame descriptor";
        // (the run read, how many records to a page, what the pages from each place on hand over, each
        // read after the block is overwritten but the first)
        type Pages<'a> = [(Position, &'a [Position])];
        let cases: [(Option<&str>, usize, &Pages); 4] = [
            (
                None,
                1,
                &[(0, &[1]), (1, &[2]), (2, &[3]), (3, &[4]), (4, &[])],
            ),
            (None, 9, &[(0, &[1, 2, 3, 4]), (4, &[]), (4, &[])]),
            (Some("a"), 1, &[(0, &[1]), (1, &[3]), (3, &[]), (3, &[])]),
            (Some("a"), 9, &[(0, &[1, 3]), (3, &[])]),
        ];
        for (run, size, pages) in cases {
            let mut archive = empty();
            reset(&mut archive, &records, ROOMY).unwrap();
            let sealed = Sealed::of(archive, run).unwrap();
            let page = |from, filter: &Filter| {
                let page = sealed.read_all_page(from, filter, size);
                page.map(|page| positions_of(&page))
                    .map_err(|e| e.to_string())
            };
            let damage = "UPDATE blocks SET frame = zeroblob(bytes_after)";
            for (from, handed) in pages {
                let case = format!("{run:?}, {size} to a page, from {from}");
                assert_eq!(page(*from, &under("run")), Ok(handed.to_vec()), "{case}");
                (sealed.archive.lock().unwrap().execute_batch(damage)).unwrap();
            }
            let last = pages.last().unwrap().0;
            for (from, filter) in [(0, "run"), (last, "other")] {
                let anew = page(from, &under(filter));
                assert_eq!(anew, Err(refused.into()), "{run:?}, {filter} from {from}");
            }
        }
    }

    /// A record is read whole: its place, type, id, stamps, both times to the nanosecond and its data,
    /// whatever bytes that is, an empty one and one of no text included.
    #[test]
    fn a_record_reads_as_it_was_sealed() {
        let datas: [&[u8]; 4] = [b"", b"\n{\"a\":1}\n", &[0, 255, b'\n', 10], "é".as_bytes()];
        let records: Vec<Event> = (1..)
            .zip(datas)
            .map(|(position, data)| {
                let mut record = verdict(position, "a").with_meta("says", "\"a\n\u{0}b\"");
                record.data = data.to_vec();
                record
            })
            .collect();
        let mut archive = empty();
        reset(&mut archive, &records, ROOMY).unwrap();
        assert_eq!(read_of(&mut archive, None, ALL), Ok(records));
    }

    /// What a start repeats of another is stored once however far apart the two are: 3 MB, past the
    /// 2 MB a frame of this level looks back over by itself.
    #[test]
    fn a_block_finds_what_a_start_repeats_across_megabytes() {
        let said: String = (0..3000).map(prose).collect();
        let of = |position| record(position, TYPE_SPAWN_REQUESTED, "a", &said);
        let size = |rows: &[Event]| {
            let mut archive = empty();
            reset(&mut archive, rows, ROOMY).unwrap();
            blocks(&archive).unwrap()[0].bytes_after
        };
        let (one, two) = (size(&[of(1)]), size(&[of(1), of(2)]));
        assert!(
            two * 10 < one * 11,
            "{two} bytes for the start twice, {one} once"
        );
    }

    /// A row that cannot be read ends the sealing in its own error, and nothing is sealed.
    #[test]
    fn a_row_that_does_not_read_ends_the_sealing() {
        let mut archive = empty();
        reset(&mut archive, &[start(1, "a")], ROOMY).unwrap();
        let stood = as_stored(&archive);
        let tx = archive.transaction().unwrap();
        let unread = Err(Error::Backend("a row does not read".into()));
        let sealed = seal(&tx, [Ok(start(2, "a")), unread], 1).map_err(|e| e.to_string());
        assert_eq!(sealed, Err("event store: a row does not read".to_string()));
        drop(tx);
        assert_eq!(as_stored(&archive), stood);
    }
}
