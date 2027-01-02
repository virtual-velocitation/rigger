//! Periphery (contract / API) tests, outside the crate, for the published vocabulary of a derived
//! row's replay key: which event types the derived index is, and the one name of the metadata slot
//! the key is stamped under, which `rigger::ingest` owns and `rigger::conductor` re-exports.

use rigger::contextgraph::{
    TYPE_CODE_ENTITY_EXTRACTED, TYPE_DOC_CONCEPT_EXTRACTED, TYPE_DOC_LINK_EXTRACTED,
    TYPE_EDGE_INFERRED,
};
use rigger::eventstore::Event;
use rigger::ingest::{is_derived_index_type, DERIVED_INDEX_TYPES};
use std::collections::BTreeSet;

/// An event of `type_` carrying `key` in the replay-key metadata slot, addressed through the
/// conductor's spelling of its name.
fn keyed(type_: &str, key: &str) -> Event {
    Event::new(type_, Vec::new()).with_meta(rigger::conductor::META_REPLAY_KEY, key)
}

/// CONTRACT, at the public API edge. `DERIVED_INDEX_TYPES` is the code-owned discriminator that
/// decides what may be suppressed at all, and it is now reachable from outside the crate - so what
/// it CONTAINS is a published contract, not an implementation detail. It must be exactly the four
/// graph index types, named from the graph's own constants rather than from the ingest module that
/// is under test, so a future graph type added to one list and not the other reddens here instead
/// of silently widening (a domain event becomes droppable) or narrowing (the log resumes growing)
/// the suppression set. `is_derived_index_type` must agree with the constant on every member -
/// they are two views of one decision and a consumer may use either.
#[test]
fn derived_index_types_are_exactly_the_four_graph_index_types_and_the_predicate_agrees() {
    let published: BTreeSet<&str> = DERIVED_INDEX_TYPES.iter().copied().collect();

    assert_eq!(
        published,
        BTreeSet::from([
            TYPE_CODE_ENTITY_EXTRACTED,
            TYPE_EDGE_INFERRED,
            TYPE_DOC_CONCEPT_EXTRACTED,
            TYPE_DOC_LINK_EXTRACTED,
        ]),
        "the published derived-index discriminator must be exactly the four graph index types"
    );
    assert_eq!(
        published.len(),
        DERIVED_INDEX_TYPES.len(),
        "the published discriminator must carry no duplicate entry"
    );
    for t in DERIVED_INDEX_TYPES {
        assert!(
            is_derived_index_type(t),
            "is_derived_index_type must agree with the constant it is derived from, for {t:?}"
        );
    }
}

/// CONTRACT at the crate boundary: the replay-key METADATA NAME is ONE name, owned beside the key
/// authority, and the conductor's is that same name rather than a second spelling of it.
///
/// A second constant declared in the conductor under a different literal would compile, and a key
/// stamped through one spelling would then be unreadable through the other, with nothing saying so.
#[test]
fn the_replay_key_metadata_name_is_one_name_owned_beside_the_key_authority() {
    assert_eq!(
        rigger::ingest::META_REPLAY_KEY,
        rigger::conductor::META_REPLAY_KEY,
        "the conductor's replay-key name must BE the ingest module's, never a second spelling"
    );
    assert!(
        !rigger::ingest::META_REPLAY_KEY.is_empty(),
        "the replay-key metadata name must name a real slot"
    );

    // The slot itself: a key stamped through the caller-facing export must be readable through the
    // owning module's - one slot, one name, whichever path a consumer reaches it by.
    let key = "gc/src/a.rs@h1#0";
    let stamped = keyed(TYPE_CODE_ENTITY_EXTRACTED, key);
    assert_eq!(
        stamped
            .meta
            .get(rigger::ingest::META_REPLAY_KEY)
            .map(String::as_str),
        Some(key),
        "a key stamped through the conductor's export must be readable under the owning module's"
    );
}
