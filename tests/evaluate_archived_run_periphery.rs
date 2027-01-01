//! `.rigger/gates/evaluate.sh` refuses by name a run holding archived rows (spec 143, EVALUATE
//! REFUSES AN ARCHIVED RUN BY NAME).
//!
//! The problem: `rigger reset --runs` moves earlier runs' episodic rows from the log to
//! `.rigger/episodes.db`, and the instrument measures a run from the log alone, so a run whose
//! rows moved would be measured silently from what the log kept. Its `folded` step looks the
//! run's bounded slice up in the archive and refuses the run by name when a row of the run stream
//! is there; an open slice, the current run's, starts at the log's cut, which no move reaches, so
//! the current run answers byte for byte as before.
//!
//! This drives the script itself over the project [`common::episodes::seed_episodes`] seeds,
//! moving its episodes with the COMPILED binary's reset, since the contract is what the operator
//! reads on stdout. It is ignored off Linux: the script runs `python3`.

use crate::common;

use common::cli::{pin_identity, read_run_events, rigger_db, rigger_file, scoped_run_stream};
use common::episodes::{seed_episodes, unseal, Episodes};
use rigger::conductor::STREAM;
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::{RunStarted, TYPE_RUN_STARTED};
use std::process::Command;

/// The identity `pin_identity` mints, which the next reset migrates the log to.
const MINTED: &str = "proj-evaluate-minted";

/// What `evaluate.sh evidence <run>` answered: its exit code and its stdout.
type Answered = (Option<i32>, String);

/// `sh .rigger/gates/evaluate.sh evidence <run>` from this checkout, over `seeded`'s log and
/// progress store and the run stream `stream`; its stderr goes to `stderr`.
fn evidence(seeded: &Episodes, stream: &str, run: &str, stderr: &mut String) -> Answered {
    let out = Command::new("sh")
        .args([".rigger/gates/evaluate.sh", "evidence", run])
        .current_dir(common::repo::repo_root())
        .env("EVALUATE_DB", &seeded.events_db)
        .env("EVALUATE_PROGRESS", &seeded.progress_db)
        .env("EVALUATE_STREAM", stream)
        .output()
        .expect("run evaluate.sh");
    stderr.push_str(&String::from_utf8_lossy(&out.stderr));
    (
        out.status.code(),
        String::from_utf8(out.stdout).expect("utf-8 stdout"),
    )
}

/// [`Episodes::reset`] over `seeded`'s project, which must succeed.
fn reset(seeded: &Episodes) {
    let (out, err, ok) = seeded.reset();
    assert!(ok, "the reset succeeds; stderr: {err}\n{out}");
}

/// Plant in the sealed archive the place of a record at `position`, under a fresh id.
fn plant_sealed_record(seeded: &Episodes, position: u64) {
    rigger_db(seeded.root(), EPISODE_ARCHIVE)
        .execute(
            "INSERT INTO sealed (position, id) VALUES (?1, ?2)",
            rusqlite::params![position as i64, format!("planted-{position}")],
        )
        .expect("plant a sealed record");
}

/// Plant in an archive with a row for each record a copy of one of its run stream's rows at
/// `position`, under a fresh id and the revision above its highest.
fn plant_archive_row(seeded: &Episodes, position: u64) {
    rigger_db(seeded.root(), EPISODE_ARCHIVE)
        .execute(
            "INSERT INTO events (position, stream, type, id, data, meta, valid_from, recorded_at, \
             revision) SELECT ?1, stream, type, ?2, data, meta, valid_from, recorded_at, \
             (SELECT MAX(revision) + 1 FROM events) FROM events WHERE stream = ?3 LIMIT 1",
            rusqlite::params![position as i64, format!("planted-{position}"), STREAM],
        )
        .expect("plant an archive row");
}

/// What a step does to the project before the runs are evaluated.
#[derive(Clone, Copy)]
enum Act {
    /// Nothing: the log as seeded, with no archive.
    Nothing,
    /// An archive file with no table in it.
    NoTable,
    /// The fixture's reset, moving the earlier runs' episodes to the archive.
    Reset,
    /// `pin_identity`, then a reset migrating the log to the minted identity's stream.
    PinAndReset,
    /// A sealed record planted in the archive at the current run's first position.
    SealAtCurrentStart,
    /// The sealed records within the earlier runs' slices taken out of the archive.
    UnsealEarlierRuns,
    /// A sealed record planted in the archive at the second earlier run's first position, one above
    /// the first earlier run's slice.
    SealAtSecondStart,
    /// The archive held with a row for each record, as before it was sealed (spec 237).
    Unseal,
    /// That archive's rows within the earlier runs' slices moved to another stream.
    RelabelEarlierRuns,
    /// A run stream row planted in that archive at the second earlier run's first position.
    PlantAtSecondStart,
}

/// What a run answers at a step.
#[derive(Clone, Copy)]
enum Answer {
    /// Exit 0 with the bytes it printed before the reset.
    Before,
    /// Exit 0 with the bytes it printed after the reset with the archive moved aside: the log's
    /// rows alone.
    Aside,
    /// Exit 1 with the refusal naming it and the archive.
    Refused,
}

/// One step: the case, what it does, and the answers of the two earlier runs and the current run.
type Step = (&'static str, Act, [Answer; 3]);

/// Given a project whose earlier runs' episodes a reset moved to the archive, when evidence is
/// asked of each run, then an earlier run is refused by name, the current run answers the bytes
/// it answered before the reset, and a run is refused exactly when the archive holds a row of the
/// run stream within its bounded slice, whether the archive is sealed or holds a row for each
/// record.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "evaluate.sh runs python3, which the Linux lane carries"
)]
fn evaluate_refuses_an_archived_run() {
    use Answer::{Aside, Before, Refused};
    let steps: [Step; 10] = [
        ("before the reset", Act::Nothing, [Before, Before, Before]),
        (
            "beside an archive with no table, which a first move stopped early leaves",
            Act::NoTable,
            [Before, Before, Before],
        ),
        (
            "after the fixture's reset",
            Act::Reset,
            [Refused, Refused, Before],
        ),
        (
            "after pin_identity and a reset migrating the log",
            Act::PinAndReset,
            [Refused, Refused, Before],
        ),
        (
            "after a record sealed in the archive at the current run's first position",
            Act::SealAtCurrentStart,
            [Refused, Refused, Before],
        ),
        (
            "after the records sealed in the earlier runs' slices were taken out",
            Act::UnsealEarlierRuns,
            [Aside, Aside, Before],
        ),
        (
            "after a record sealed in the archive at the second earlier run's first position",
            Act::SealAtSecondStart,
            [Aside, Refused, Before],
        ),
        (
            "with an archive that holds a row for each record",
            Act::Unseal,
            [Refused, Refused, Before],
        ),
        (
            "after that archive's rows in the earlier runs' slices moved to another stream",
            Act::RelabelEarlierRuns,
            [Aside, Aside, Before],
        ),
        (
            "after a run row planted in it at the second earlier run's first position",
            Act::PlantAtSecondStart,
            [Aside, Refused, Before],
        ),
    ];
    let seeded = seed_episodes();
    let root = seeded.root();
    let runs = [
        seeded.earlier_runs[0].as_str(),
        seeded.earlier_runs[1].as_str(),
        seeded.current_run.as_str(),
    ];
    let log = read_run_events(root);
    let starts = runs.map(|run| {
        log.iter()
            .find(|e| {
                e.type_ == TYPE_RUN_STARTED
                    && e.decode::<RunStarted>().map(|r| r.run).as_deref() == Some(run)
            })
            .expect("each run started")
            .position
    });
    let archive = seeded.events_db.with_file_name(EPISODE_ARCHIVE);
    let mut stderr = String::new();
    let mut aside: Vec<Answered> = Vec::new();
    let mut answered: Vec<(&str, Vec<Answered>)> = Vec::new();
    for (case, act, _) in steps {
        match act {
            Act::Nothing => {}
            Act::NoTable => std::fs::write(&archive, b"").unwrap(),
            Act::Reset => {
                reset(&seeded);
                let away = tempfile::tempdir().expect("a directory to move the archive aside to");
                let files = ["", "-wal", "-shm"]
                    .map(|suffix| rigger_file(root, &format!("{EPISODE_ARCHIVE}{suffix}")));
                let moved: Vec<_> = (files.iter())
                    .filter(|f| f.exists())
                    .map(|f| (f.clone(), away.path().join(f.file_name().unwrap())))
                    .collect();
                for (from, to) in &moved {
                    std::fs::rename(from, to).unwrap();
                }
                aside = runs[..2]
                    .iter()
                    .map(|run| evidence(&seeded, &seeded.run_stream, run, &mut stderr))
                    .collect();
                for (from, to) in &moved {
                    std::fs::rename(to, from).unwrap();
                }
            }
            Act::PinAndReset => {
                pin_identity(root, MINTED);
                reset(&seeded);
            }
            Act::SealAtCurrentStart => plant_sealed_record(&seeded, starts[2]),
            Act::UnsealEarlierRuns => {
                let taken_out = "DELETE FROM sealed WHERE position >= ?1 AND position < ?2";
                rigger_db(root, EPISODE_ARCHIVE)
                    .execute(taken_out, [starts[0] as i64, starts[2] as i64])
                    .expect("take the earlier runs' sealed records out");
            }
            Act::SealAtSecondStart => plant_sealed_record(&seeded, starts[1]),
            Act::Unseal => unseal(root),
            Act::RelabelEarlierRuns => {
                rigger_db(root, EPISODE_ARCHIVE)
                    .execute(
                        "UPDATE events SET stream = 'elsewhere' WHERE stream = ?1 \
                         AND position >= ?2 AND position < ?3",
                        rusqlite::params![STREAM, starts[0] as i64, starts[2] as i64],
                    )
                    .expect("relabel the earlier runs' archive rows");
            }
            Act::PlantAtSecondStart => plant_archive_row(&seeded, starts[1]),
        }
        let stream = scoped_run_stream(root);
        answered.push((
            case,
            runs.iter()
                .map(|run| evidence(&seeded, &stream, run, &mut stderr))
                .collect(),
        ));
    }

    let before = answered[0].1.clone();
    assert_eq!(
        (before.iter().chain(&aside))
            .map(|(code, _)| *code)
            .collect::<Vec<_>>(),
        vec![Some(0); 5],
        "each run answers before the reset, and each earlier run with the archive moved aside; \
         stderr: {stderr}"
    );
    let expected: Vec<(&str, Vec<Answered>)> = (steps.iter())
        .map(|(case, _, answers)| {
            let row = (answers.iter().enumerate())
                .map(|(i, answer)| match answer {
                    Before => before[i].clone(),
                    Aside => aside[i].clone(),
                    Refused => (
                        Some(1),
                        format!(
                            "evaluate: run {} is archived in {}; if another log wrote it, move \
                             it aside with its -wal and -shm\n",
                            runs[i],
                            archive.display()
                        ),
                    ),
                })
                .collect();
            (*case, row)
        })
        .collect();
    assert_eq!(
        answered, expected,
        "each step's (exit code, stdout) of the two earlier runs and the current run; stderr: \
         {stderr}"
    );
}
