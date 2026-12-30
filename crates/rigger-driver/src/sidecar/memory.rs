//! What a person asks of the project's memory (spec 304): its records narrowed to a kind, a run and a
//! part of the code ([`Sidecar::narrowed`]), and those of one part ([`Sidecar::of_part`]).

use std::collections::HashSet;

use serde::Serialize;

use super::{Label, Remembered, Sidecar};
use crate::contextgraph::query::{file_named, is_anchor_in, is_same_place, is_within};
use crate::eventstore::Event;
use crate::run::live::said_run;

/// What the memory is narrowed to: whether the historical records are kept beside those in force, and
/// what a record must be to fit, `None` where that is not asked: its kind, the run it says it is of, and
/// the part of the code it names.
#[derive(Debug, Default)]
pub struct Narrowing {
    pub historical: bool,
    pub kind: Option<String>,
    pub run: Option<RecordedIn>,
    pub part: Option<PartNamed>,
}

/// The part of the code [`Narrowing`] keeps the records of.
#[derive(Debug)]
pub enum PartNamed {
    /// Those naming a place that is this path or is inside it ([`is_within`]).
    Within(String),
    /// Those that name no place.
    Nowhere,
}

/// The run a record says it is of ([`said_run`]).
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RecordedIn {
    Run {
        id: String,
    },
    /// It names its clone and no run.
    Outside,
    /// It names neither, as a record from before the stamps.
    NotRecorded,
}

impl RecordedIn {
    pub fn of(record: &Event) -> Self {
        match said_run(record) {
            Some(Some(run)) => RecordedIn::Run {
                id: run.to_string(),
            },
            Some(None) => RecordedIn::Outside,
            None => RecordedIn::NotRecorded,
        }
    }
}

/// The memory as [`Narrowing`] narrows it.
#[derive(Debug)]
pub struct Narrowed<'a> {
    /// The records that fit, the newest first.
    pub records: Vec<Remembered<'a>>,
    /// How many would, asked for no kind, no run and no part.
    pub of: usize,
    /// How many of the memory's records are in force, and how many are historical.
    pub in_force: usize,
    pub historical: usize,
    /// The runs the memory's records name, the one with the newest record first.
    pub runs: Vec<String>,
}

impl Narrowing {
    /// Whether `record` is of the kind, of the run and about the part asked for.
    fn fits(&self, record: &Remembered<'_>) -> bool {
        let mut places = record.places.iter().filter(|place| !place.is_empty());
        (self.kind.as_ref()).is_none_or(|kind| kind == record.peer.noun)
            && (self.run.as_ref()).is_none_or(|run| *run == RecordedIn::of(record.event))
            && (self.part.as_ref()).is_none_or(|part| match part {
                PartNamed::Within(part) => places.any(|place| is_within(place, part)),
                PartNamed::Nowhere => places.next().is_none(),
            })
    }
}

impl Sidecar {
    /// The memory ([`Self::memory`]) narrowed to `to`.
    pub fn narrowed(&self, to: &Narrowing) -> Narrowed<'_> {
        let mut records = self.memory();
        let mut named = HashSet::new();
        let runs = (records
            .iter()
            .filter_map(|record| said_run(record.event).flatten()))
        .filter(|run| named.insert(*run))
        .map(str::to_string)
        .collect();
        let all = records.len();
        let is_live = |record: &Remembered| record.peer.label == Label::Live;
        let in_force = records.iter().filter(|record| is_live(record)).count();
        records.retain(|record| to.historical || is_live(record));
        let of = records.len();
        records.retain(|record| to.fits(record));
        Narrowed {
            records,
            of,
            in_force,
            historical: all - in_force,
            runs,
        }
    }

    /// The records of the part `id`, each with whether it names the part itself: those that do, then the
    /// rest of those that name a place inside it ([`is_within`]) or the file it is defined in
    /// ([`file_named`]), by its path or by a place written with `#` in it ([`is_anchor_in`]), each the
    /// newest first.
    pub fn of_part(&self, id: &str) -> Vec<(bool, Remembered<'_>)> {
        let file = file_named(id);
        let concerns = |place: &String| {
            let in_file = |file| is_same_place(place, file) || is_anchor_in(place, file);
            is_within(place, id) || file.is_some_and(in_file)
        };
        let mut records: Vec<(bool, Remembered)> = (self.memory().into_iter())
            .filter(|record| record.places.iter().any(concerns))
            .map(|record| {
                let names_part = record.places.iter().any(|place| is_same_place(place, id));
                (names_part, record)
            })
            .collect();
        records.sort_by_key(|(names_part, _)| !names_part);
        records
    }
}
