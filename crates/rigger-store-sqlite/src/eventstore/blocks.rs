//! BLOCKS (spec 237): the records of ended runs, sealed many to a compressed block in a sqlite file
//! that holds nothing else of them but each block's index entry and the position and id of each record.

use std::collections::BTreeSet;

use rigger_domain::eventstore::{Error, Event, Position, TypeSelection};
use rusqlite::{Connection, Transaction};

/// A block's index entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub id: i64,
    pub runs: BTreeSet<String>,
    pub types: BTreeSet<String>,
    pub first: Position,
    pub last: Position,
    pub records: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
}

/// Seal `rows` into blocks of at most about `limit` bytes.
pub fn seal(
    _archive: &Transaction,
    _rows: impl IntoIterator<Item = Result<Event, Error>>,
    _limit: usize,
) -> Result<(), Error> {
    Ok(())
}

/// The entry of every block.
pub fn blocks(_archive: &Connection) -> Result<Vec<Block>, Error> {
    Ok(Vec::new())
}

/// The sealed records of `run` and `types`.
pub fn read(
    _archive: &Transaction,
    _run: Option<&str>,
    _types: TypeSelection,
) -> Result<Vec<Event>, Error> {
    Ok(Vec::new())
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

    /// Every type there is.
    const ALL: TypeSelection = TypeSelection::Except(&[]);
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

    /// A read opens the blocks their entries say may hold what it asks for, and no other: with every
    /// other block damaged it answers, and with one of them damaged it is refused, naming the block. A
    /// block that holds a record naming no run is among those of every run, since only the record's
    /// place in the log says whose it is.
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
