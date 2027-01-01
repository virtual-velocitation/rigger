//! THE CLASSES OF EVENT, decided by type (spec 107): the lists that say which events the log
//! keeps as knowledge, which are a run's episodes and which are perception the tree re-derives.
//!
//! DERIVED is [`DERIVED_TYPES`]: the derived index, the ledger entry that stood for a batch of
//! it and the three grouping types, all of which the code store re-derives from the tree.
//! EPISODIC is [`EPISODIC_TYPES`]. KNOWLEDGE is every other type, so this module declares no
//! knowledge list. The lists cite each type's own constant and re-spell no type string.

use serde::{Deserialize, Serialize};

use crate::eventstore::{Event, META_GROUP};
use crate::ingest::{DERIVED_INDEX_TYPES, META_REPLAY_KEY};

/// The ledger entry of perception: one file generation an ingest extracted. The log keeps this
/// entry in place of the generation's derived batch, which the tree re-derives.
pub const TYPE_GENERATION_INGESTED: &str = "GenerationIngested";

/// Whether an event of type `type_` is a ledger entry of perception ([`TYPE_GENERATION_INGESTED`]):
/// the one test the graph's fold and the store's derived read decide an entry by.
pub fn is_ledger_entry(type_: &str) -> bool {
    type_ == TYPE_GENERATION_INGESTED
}

/// The payload of a [`TYPE_GENERATION_INGESTED`] event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerationIngested {
    /// Which half extracted the batch: `gc` (code), `gd` (design documents) or `gw` (the workflow
    /// definition).
    pub prefix: String,
    /// The file's path, relative to the tree's root.
    pub file: String,
    /// The generation of the extracted batch: the content hash of its events.
    pub generation: String,
    /// The object id of the bytes the batch was extracted from, as git prints it, or empty when
    /// the path held no file.
    pub blob: String,
    /// The walk's flag as recorded: whether the walk that wrote the entry excluded its identity.
    /// It changes only a parsed `gc` batch.
    pub excluded: bool,
}

impl GenerationIngested {
    /// The entry a [`TYPE_GENERATION_INGESTED`] event's payload `data` records, or why it is not
    /// one. The whole of `data` must be the payload: bytes trailing it are refused.
    pub fn parse(data: &[u8]) -> Result<Self, String> {
        serde_json::from_slice(data).map_err(|e| format!("{TYPE_GENERATION_INGESTED} payload: {e}"))
    }

    /// The `<prefix>/<file>` identity whose generation the entry records.
    pub fn identity(&self) -> String {
        format!("{}/{}", self.prefix, self.file)
    }

    /// THE ONE CONSTRUCTOR of a ledger entry's event: this entry as a
    /// [`TYPE_GENERATION_INGESTED`] event recording the generation of a batch of `n` events, its
    /// payload the five fields, its group the identity and its replay key
    /// `<identity>@<generation>#<n>`. Position and valid-time are the store's to set.
    pub fn event(&self, n: usize) -> Event {
        let identity = self.identity();
        let payload = serde_json::to_vec(self).expect("an entry is four strings and a flag");
        Event::new(TYPE_GENERATION_INGESTED, payload)
            .with_meta(
                META_REPLAY_KEY,
                format!("{identity}@{}#{n}", self.generation),
            )
            .with_meta(META_GROUP, identity)
    }

    /// The `(prefix, file)` a `<prefix>/<file>` identity names ([`Self::identity`]), cut at its
    /// first slash, or none when it holds no slash or names no prefix. A key that starts with an
    /// identity is cut the same way, its file half running to the key's end.
    pub fn identity_parts(identity: &str) -> Option<(&str, &str)> {
        identity
            .split_once('/')
            .filter(|(prefix, _)| !prefix.is_empty())
    }
}

/// PERCEPTION: the derived index and the ledger entry that stands for it, the one list every
/// reader that skips perception cites.
pub const PERCEPTION_TYPES: [&str; 5] = [
    DERIVED_INDEX_TYPES[0],
    DERIVED_INDEX_TYPES[1],
    DERIVED_INDEX_TYPES[2],
    DERIVED_INDEX_TYPES[3],
    TYPE_GENERATION_INGESTED,
];

/// DERIVED: every type the code store re-derives from the tree - the four types of the derived
/// index, the ledger entry that stood for a batch of them, and the three grouping types - the
/// one list the log refuses an append of.
pub const DERIVED_TYPES: [&str; 8] = [
    DERIVED_INDEX_TYPES[0],
    DERIVED_INDEX_TYPES[1],
    DERIVED_INDEX_TYPES[2],
    DERIVED_INDEX_TYPES[3],
    TYPE_GENERATION_INGESTED,
    crate::contextgraph::TYPE_COMMUNITY_ASSIGNED,
    crate::contextgraph::TYPE_CONCEPT_DERIVED,
    crate::contextgraph::TYPE_CONCEPT_REALIZED,
];

/// EPISODIC: a run's mechanics. Three cross-run folds read any of these types, from the archive they move
/// to as from the log: the console's list of runs, which reads an ended run's plan
/// ([`crate::run::list::RUN_LIST_TYPES`]), and the look for the landings of done runs and the reap of
/// landed items, which read whether each is done ([`crate::run::landing::DONE_TYPES`]). Folding one changes neither the live projection nor the fold
/// state: it writes only its `applied` row.
pub const EPISODIC_TYPES: [&str; 21] = [
    crate::spawn::TYPE_SPAWN_REQUESTED,
    crate::contextgraph::TYPE_GATE_VERDICT,
    crate::ledger::TYPE_GATE_PROMOTED,
    crate::ledger::TYPE_GATE_DEMOTED,
    crate::agent::TYPE_UNIT_PROPOSED,
    crate::metrics::TYPE_BLAST_RADIUS_COMPUTED,
    crate::ledger::TYPE_SCOPE_CREEP,
    crate::contextgraph::TYPE_FILE_TOUCHED,
    crate::ledger::TYPE_SPEC_DEFECT,
    crate::ledger::TYPE_MANUAL_REVIEW,
    crate::ledger::TYPE_DEFERRED_GATE_FAILED,
    crate::ledger::TYPE_TASK_ABORTED,
    crate::ledger::TYPE_BUDGET_EXHAUSTED,
    crate::progress::TYPE_AGENT_PROGRESS,
    crate::progress::TYPE_SPAWN_LAUNCHED,
    crate::progress::TYPE_STOP_FAILURE,
    crate::run::TYPE_RUN_HELD,
    crate::run::TYPE_RUN_RELEASED,
    crate::progress::TYPE_API_RETRY,
    crate::progress::TYPE_SUPERVISOR_BEAT,
    crate::ledger::TYPE_DAG_RECORDED,
];

/// The file beside the event log, in the same `.rigger/` directory, that `rigger reset --runs`
/// moves the ended runs' rows of [`EPISODIC_TYPES`] to (specs 143 and 215), sealed in compressed
/// blocks (spec 237).
pub const EPISODE_ARCHIVE: &str = "episodes.db";

/// What the log does with an event of a type, as far as any caller branches on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A type of [`DERIVED_TYPES`], which the code store re-derives from the tree and no store
    /// accepts in an append.
    Derived,
    /// Every other type, which every store accepts: knowledge, a run's episodes (which `rigger
    /// reset --runs` moves to [`EPISODE_ARCHIVE`] once the run has ended) and a type no
    /// list names.
    Kept,
}

/// The class of the event type `type_`: [`Class::Derived`] for a type of the derived list and
/// [`Class::Kept`] for every other, so a type no list names is kept live and never refused.
pub fn class_of(type_: &str) -> Class {
    if DERIVED_TYPES.contains(&type_) {
        Class::Derived
    } else {
        Class::Kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entry every case names.
    fn named() -> GenerationIngested {
        GenerationIngested {
            prefix: "gc".to_string(),
            file: "src/a.rs".to_string(),
            generation: "h1".to_string(),
            blob: "b10b".to_string(),
            excluded: true,
        }
    }

    #[test]
    fn parse_answers_the_five_fields_of_an_entrys_payload() {
        let data =
            br#"{"prefix":"gc","file":"src/a.rs","generation":"h1","blob":"b10b","excluded":true}"#;
        assert_eq!(GenerationIngested::parse(data), Ok(named()));
    }

    #[test]
    fn parse_refuses_a_payload_that_is_not_an_entry_naming_the_type_and_the_fault() {
        assert_eq!(
            GenerationIngested::parse(b"{}"),
            Err(
                "GenerationIngested payload: missing field `prefix` at line 1 column 2".to_string()
            )
        );
        let trailing =
            br#"{"prefix":"gc","file":"src/a.rs","generation":"h1","blob":"","excluded":false} x"#;
        assert_eq!(
            GenerationIngested::parse(trailing),
            Err("GenerationIngested payload: trailing characters at line 1 column 80".to_string())
        );
    }

    #[test]
    fn only_the_entry_type_is_a_ledger_entry() {
        assert_eq!(
            [
                TYPE_GENERATION_INGESTED,
                "DecisionMade",
                "generationingested"
            ]
            .map(is_ledger_entry),
            [true, false, false]
        );
    }

    #[test]
    fn the_constructors_event_parses_back_to_its_five_fields_under_its_group_and_replay_key() {
        let built = [named().event(0), named().event(7)];
        assert_eq!(
            built.each_ref().map(|e| e.type_.as_str()),
            [TYPE_GENERATION_INGESTED; 2]
        );
        assert_eq!(
            built.each_ref().map(|e| GenerationIngested::parse(&e.data)),
            [Ok(named()), Ok(named())]
        );
        let meta = |e: &crate::eventstore::Event| {
            e.meta
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        let stamped = |key: &str| {
            std::collections::BTreeMap::from([
                (
                    crate::eventstore::META_GROUP.to_string(),
                    "gc/src/a.rs".to_string(),
                ),
                (crate::ingest::META_REPLAY_KEY.to_string(), key.to_string()),
            ])
        };
        assert_eq!(
            built.each_ref().map(meta),
            [stamped("gc/src/a.rs@h1#0"), stamped("gc/src/a.rs@h1#7")]
        );
    }

    #[test]
    fn class_of_answers_derived_for_each_type_of_the_derived_list_and_kept_for_every_other() {
        assert_eq!(
            DERIVED_TYPES.map(class_of),
            [Class::Derived; 8],
            "every type of the derived list"
        );
        assert_eq!(
            [
                EPISODIC_TYPES[0],
                crate::contextgraph::TYPE_ALIAS_DEFINED,
                "ReviewVerdict",
                "codeentityextracted",
                "communityassigned",
                "",
            ]
            .map(class_of),
            [Class::Kept; 6],
            "an episodic type, a knowledge type, a type no list names, a derived type spelled \
             in another case, a grouping type spelled in another case and the empty type"
        );
    }

    #[test]
    fn identity_is_the_prefix_and_the_file_joined_by_a_slash() {
        assert_eq!(named().identity(), "gc/src/a.rs");
    }

    #[test]
    fn identity_parts_cuts_an_identity_at_its_first_slash_and_refuses_an_empty_prefix() {
        assert_eq!(
            [
                "gc/src/a.rs",
                named().identity().as_str(),
                "gd/",
                "/src/a.rs",
                "/",
                "gc",
                "",
            ]
            .map(GenerationIngested::identity_parts),
            [
                Some(("gc", "src/a.rs")),
                Some(("gc", "src/a.rs")),
                Some(("gd", "")),
                None,
                None,
                None,
                None,
            ]
        );
    }
}
