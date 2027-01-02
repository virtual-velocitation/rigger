//! The replay-key vocabulary of the derived index, the code and doc events an older log holds, with
//! the readers of it: no new such event is recorded ([`crate::retention::DERIVED_TYPES`]), and the
//! record fold folds one to nothing, the code graph ([`crate::code_graph`]) being made from the
//! tree. And the store whose every append also folds what it appended into the graph.

use crate::contextgraph::{fold_loss_clause, wired, Fold, RecordFold};
use crate::eventstore::{
    Appended, Direction, Error, Event, EventBatchSink, EventStore, ExpectedRevision, Filter,
    GroupHead, Position, Revision, Subscription, TypeSelection,
};
use crate::run::stamp::Stamp;

/// The metadata key a content key is stamped under and read back from, whose format this module
/// owns.
pub use crate::eventstore::META_REPLAY_KEY;

/// The DERIVED INDEX event types: what was extracted from the project's own sources, which an older
/// log keys `<prefix>/<file>@<hash>#<i>`. The store refuses a new one
/// ([`crate::retention::DERIVED_TYPES`]) and the record fold folds one to nothing; what the code
/// graph holds of the sources is made from the tree ([`crate::code_graph`]).
///
/// This is a code-owned discriminator, not a string convention, and it is what makes the
/// fail-safe direction a property of the code: a reader's key comparison is reached only by an
/// event of a type on the list that reader names - these four, or
/// [`PERCEPTION_TYPES`](crate::retention::PERCEPTION_TYPES), which adds the ledger entry that
/// stands for a batch of them - so no domain event can be dropped by that path however its replay
/// key happens to look. Domain events legitimately repeat (two identical review findings mean the
/// finding was raised twice).
pub const DERIVED_INDEX_TYPES: [&str; 4] = [
    crate::contextgraph::TYPE_CODE_ENTITY_EXTRACTED,
    crate::contextgraph::TYPE_EDGE_INFERRED,
    crate::contextgraph::TYPE_DOC_CONCEPT_EXTRACTED,
    crate::contextgraph::TYPE_DOC_LINK_EXTRACTED,
];

/// Whether `type_` is one of the four [`DERIVED_INDEX_TYPES`] - the TYPE half of the partition,
/// asked FIRST, before any key is looked at.
pub fn is_derived_index_type(type_: &str) -> bool {
    DERIVED_INDEX_TYPES.contains(&type_)
}

/// WHERE a derived-index content key `<prefix>/<file>@<hash>#<i>` splits: `(the byte range of the
/// BATCH IDENTITY - which file's batch this is - , the byte range of that batch's CONTENT
/// GENERATION)`, both indexing `key`. `None` when the key is not that shape.
///
/// This is THE parser of that form: every reader below cuts its
/// identity and generation from it. A reader that re-spells the format instead is not a style
/// problem: a hand-rolled copy of this split had drifted by one byte at the identity boundary while
/// the assertion written to catch that drift stayed green over both spellings, because it only
/// asked whether SOME split was found.
///
/// The identity deliberately carries the `<prefix>` segment, so one file's code (`gc`) and design
/// (`gd`) batches are two independent identities, each with its own generations -
/// and it is read as the WHOLE key's leading span, never by sniffing the prefix's VALUE.
/// The prefix was the minting caller's choice, so a value sniff would rest on an unenforced
/// cross-module naming habit; the shape (a `/`, an `@`, and a `#<digits>` tail) is what the key
/// form actually guarantees. `<file>` may itself contain `/`, `@` or `#`, so the tail and the
/// hash are split from the RIGHT.
///
/// The identity range ends BEFORE the `@` that separates it from the generation: the identity
/// STARTS the key and every key naming this batch begins with it.
pub fn derived_key_spans(key: &str) -> Option<(std::ops::Range<usize>, std::ops::Range<usize>)> {
    let (prefix, remainder) = crate::retention::GenerationIngested::identity_parts(key)?;
    let (head, index) = remainder.rsplit_once('#')?;
    if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (file, hash) = head.rsplit_once('@')?;
    if file.is_empty() || hash.is_empty() {
        return None;
    }
    // `key` is `<prefix>` + '/' + `<file>` + '@' + `<hash>` + '#' + `<i>`, so the identity is the
    // key's leading `prefix.len() + 1 + file.len()` bytes and the generation is the `hash.len()`
    // bytes that follow the `@` terminating it.
    let identity = prefix.len() + 1 + file.len();
    Some((0..identity, identity + 1..identity + 1 + hash.len()))
}

/// [`derived_key_spans`] as the two slices themselves - `(<prefix>/<file>, <hash>)` - for the
/// callers that want the text rather than the offsets. ONE parse, two views: it cuts the ranges
/// that function returns and computes nothing of its own.
pub fn derived_key_parts(key: &str) -> Option<(&str, &str)> {
    let (identity, generation) = derived_key_spans(key)?;
    Some((&key[identity], &key[generation]))
}

/// The `(<prefix>/<file> identity, content generation)` a derived-index event records, cut from
/// its replay key by the one key parser ([`derived_key_parts`]); `None` for an
/// event of any other type and for one whose key is absent or not that shape.
///
/// No fold asks it: the record fold folds such an event to nothing. It says of a recording an older
/// log holds which file's batch it is of and at which content.
pub fn derived_generation(e: &Event) -> Option<(&str, &str)> {
    if !is_derived_index_type(&e.type_) {
        return None;
    }
    derived_key_parts(e.meta.get(META_REPLAY_KEY)?)
}

/// THE LATEST RECORDED GENERATION of the batch identity `identity` on `stream` (spec 101), answered
/// by the store's group lookup ([`EventStore::latest_in_group`]) - never by reading the stream.
/// A recording is a keyed derived row or the ledger entry that stands for a batch (spec 107), and
/// either names its generation in its replay key. TYPE FIRST: a newest match outside
/// [`PERCEPTION_TYPES`](crate::retention::PERCEPTION_TYPES) answers no generation, as does one
/// whose replay key does not parse.
pub fn latest_generation(
    store: &dyn EventStore,
    stream: &str,
    identity: &str,
) -> Result<Option<String>, Error> {
    let Some(head) = store.latest_in_group(stream, identity)? else {
        return Ok(None);
    };
    if !crate::retention::PERCEPTION_TYPES.contains(&head.type_.as_str()) {
        return Ok(None);
    }
    Ok(head
        .meta
        .get(META_REPLAY_KEY)
        .and_then(|key| derived_key_parts(key))
        .map(|(_, generation)| generation.to_string()))
}

/// The derived index's CONTENT-IDENTITY POLICY as one value: the metadata key a derived event
/// carries its content key under, the four types that carry content identity, and WHICH of those
/// types re-assert a fact in place rather than superseding the subject's prior recording.
///
/// It exists so no consumer has to re-spell the policy as loose parameters. Every field of it is a
/// per-type or per-key rule that a caller would otherwise pass positionally: two strings can be
/// handed over in the wrong order, a list can drift apart one call site at a time, and neither
/// says anything about which recording's date a compaction keeps. One value, built HERE beside the
/// parser of the key form, is what keeps every consumer on one story.
///
/// Its consumers are the compacting prune (`rigger reset --derived`) and the derived-duplication
/// measurement.
pub fn derived_index_identity() -> crate::eventstore::ContentIdentity {
    crate::eventstore::ContentIdentity::new(META_REPLAY_KEY, DERIVED_INDEX_TYPES)
        .with_reasserting_types(reasserted_derived_types())
        .with_key_parts(derived_key_parts)
        .with_facts(crate::eventstore::FactIdentity {
            alias_type: crate::contextgraph::TYPE_ALIAS_DEFINED,
            alias: crate::contextgraph::alias_definition,
            fact: crate::contextgraph::asserted_fact,
        })
}

/// The derived index types whose recordings RE-ASSERT a fact that was already true, rather than
/// SUPERSEDING the subject's prior recording - the ones whose EARLIEST recorded valid-time says
/// since when the fact has held, which a compaction must therefore carry onto the recording it keeps.
///
/// Derived, never listed: the partition comes from the one statement of it,
/// [`crate::contextgraph::refold_supersedes_prior_edges`], filtered over
/// [`DERIVED_INDEX_TYPES`], so no second hand-written list can drift from it.
pub fn reasserted_derived_types() -> Vec<&'static str> {
    DERIVED_INDEX_TYPES
        .into_iter()
        .filter(|t| !crate::contextgraph::refold_supersedes_prior_edges(t))
        .collect()
}

/// Exactly the events `appended` reports the store placed, each stamped with the position the
/// store issued for it (see [`FoldingStore::append_and_fold`]) and with `stream`, the stream it
/// was appended to, so a fold of the copy reads it as the log does (spec 124, THE APPENDER):
/// what a fold of that append folds.
fn placed(stream: &str, events: &[Event], appended: &Appended) -> Result<Vec<Event>, Error> {
    // The interface promises ONE slot per event handed in, and this authority folds by ZIPPING
    // the report against the batch - so a report of a different length is not a smaller
    // fold, it is a MISALIGNED one: every slot after the discrepancy names a different
    // event than the store meant, and the graph is then keyed by position onto the wrong
    // payload. `placed()` cannot see that (an index it cannot answer just yields nothing),
    // so it is checked here, once, where the zip happens.
    if appended.handed() != events.len() {
        return Err(Error::Backend(format!(
            "event store reported {} placement(s) for an append of {} event(s) to \
             {stream:?}: the report cannot name what was written",
            appended.handed(),
            events.len()
        )));
    }
    Ok(appended
        .placed()
        .filter_map(|(i, position)| {
            let event = events.get(i)?.clone();
            Some(event.appended_at(stream, position, appended.at()))
        })
        .collect())
}

/// An [`EventStore`] that folds every event appended through it into the context graph, so a writer
/// that knows only the store interface - a run's mint, a parked spawn, a recorded liveness fault, an
/// operator's resume - still leaves no event the graph's applied ledger misses. The append keeps
/// the caller's own expectation and goes to the log FIRST; only then is the graph opened, through
/// the `graph` opener the store was wired with (spec 101: a verb whose job is to append never opens
/// `graph.db` before its append), and the append folded at the positions the store issued. A fold
/// it could not make - the graph could not be had, owes its rebuild, or did not fold the events
/// inside the appender's ceiling (spec 124) - is said through `log`, never swallowed: the events
/// are on the log whatever became of the fold, and their positions missing from the graph's
/// `applied` ledger are what the next fold through a folding store reads. Wired
/// with no opener (an offline replay's isolated re-drive) it folds nothing by design and has
/// nothing to say. Every read passes through untouched.
pub struct FoldingStore<'a, O> {
    store: &'a dyn EventStore,
    graph: Option<O>,
    log: &'a (dyn Fn(&str) + Sync),
}

impl<'a, O> FoldingStore<'a, O> {
    pub fn new(
        store: &'a dyn EventStore,
        graph: Option<O>,
        log: &'a (dyn Fn(&str) + Sync),
    ) -> Self {
        Self { store, graph, log }
    }
}

/// A [`FoldingStore`] over a graph the caller already holds open, or over none: the one eager
/// wiring every writer that opened its graph first shares. Wired with none it folds nothing, as
/// [`FoldingStore::new`] with no opener does.
pub fn folding_into<'a>(
    store: &'a dyn EventStore,
    graph: Option<&'a dyn RecordFold>,
    log: &'a (dyn Fn(&str) + Sync),
) -> FoldingStore<
    'a,
    impl Fn() -> Result<&'a dyn RecordFold, crate::contextgraph::Error> + Send + Sync + 'a,
> {
    FoldingStore::new(
        store,
        graph.map(|g| move || crate::contextgraph::wired(Some(g))),
        log,
    )
}

impl<'g, O, G> FoldingStore<'_, O>
where
    O: Fn() -> Result<G, crate::contextgraph::Error> + Send + Sync,
    G: std::ops::Deref<Target = dyn RecordFold + 'g>,
{
    /// THE APPEND-THEN-FOLD BODY: append `events` to `stream` under the caller's `expected`
    /// revision in ONE store append, then fold exactly what the store placed, at the positions it
    /// issued, through ONE [`Fold::of_batch`], at the transaction cadence
    /// [`RecordFold::apply_batch`] states - the batched fold spec 49 needs, rather than one fold
    /// per event. The append goes to the log first and the graph is opened only after it (spec
    /// 101: a verb whose job is to append never opens
    /// `graph.db` before its append). A fold failure never fails the append, which already landed
    /// durably: it is returned as the batch's [`Fold`] beside the store's own report, for the caller
    /// to report. A store wired with no graph folds nothing and says so in that [`Fold`]. An empty
    /// batch and an unmet expectation are the store's to answer, never this body's.
    ///
    /// # Every folded event is stamped with the position THE STORE ISSUED
    ///
    /// This folds exactly the events [`Appended::placed`] names, at the positions the store
    /// reported, and derives no position of its own. Computing them arithmetically as
    /// `base = last + 1 - n` is unsound twice over: an append may write FEWER events than it was
    /// handed (a store may recognise an event as already recorded), and the interface has never
    /// promised a batch lands at CONSECUTIVE positions - only distinct, strictly increasing ones,
    /// which a backend whose position is a byte offset satisfies with gaps. The graph's applied
    /// ledger is keyed BY position, so a wrong one marks a location applied forever and silently
    /// swallows the genuine event recorded there. A suppressed event needs no fold: it folded when
    /// its content was first recorded.
    ///
    /// Every batched append-then-fold is this body - every run event through
    /// [`EventStore::append`] below, `rigger reset --runs` through
    /// this method - so the batching and the fold can never diverge between them. Two
    /// single-event folds are not this body: `rigger emit`
    /// (`mcpserver::emit_event`) and `rigger result` (`fold_recorded_result`) each append their one
    /// event through the store and fold it through [`Fold::of`].
    pub fn append_and_fold(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<AppendedAndFolded, Error> {
        let appended = self.store.append(stream, expected, events)?;
        let placed = placed(stream, events, &appended)?;
        let fold = match &self.graph {
            Some(open) => Fold::of_batch(open, &placed),
            None => Fold::of_batch(|| wired(None), &placed),
        };
        Ok(AppendedAndFolded { appended, fold })
    }
}

impl<O> FoldingStore<'_, O> {
    /// Say through the injected log that `recorded` event(s) are on the log and `fold`, the fold
    /// of them into the wired graph, was not made, and why: the one spelling of a lost fold every
    /// append through this store is said in. A fold that was made has nothing to say, and neither
    /// has a store wired with no graph, which folds nothing by design.
    pub fn say_fold_lost(&self, recorded: usize, fold: &Fold) {
        if self.graph.is_some() && *fold != Fold::Folded {
            (self.log)(&format!(
                "rigger: recorded {recorded} run event(s){}",
                fold_loss_clause(fold)
            ));
        }
    }
}

impl<'g, O, G> EventStore for FoldingStore<'_, O>
where
    O: Fn() -> Result<G, crate::contextgraph::Error> + Send + Sync,
    G: std::ops::Deref<Target = dyn RecordFold + 'g>,
{
    fn append(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        let done = self.append_and_fold(stream, expected, events)?;
        self.say_fold_lost(events.len(), &done.fold);
        Ok(done.appended)
    }

    fn read_stream(
        &self,
        stream: &str,
        from: Revision,
        dir: Direction,
    ) -> Result<Vec<Event>, Error> {
        self.store.read_stream(stream, from, dir)
    }

    fn read_all(
        &self,
        from: Position,
        dir: Direction,
        filter: &Filter,
    ) -> Result<Vec<Event>, Error> {
        self.store.read_all(from, dir, filter)
    }

    fn read_all_page(
        &self,
        from: Position,
        filter: &Filter,
        max: usize,
    ) -> Result<Vec<Event>, Error> {
        self.store.read_all_page(from, filter, max)
    }

    fn log_head(&self) -> Result<Option<Position>, Error> {
        self.store.log_head()
    }

    fn subscribe_all(&self, from: Position, filter: &Filter) -> Result<Subscription, Error> {
        self.store.subscribe_all(from, filter)
    }

    fn subscribe_stream(&self, stream: &str, from: Revision) -> Result<Subscription, Error> {
        self.store.subscribe_stream(stream, from)
    }

    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        self.store.last_position(stream, event_type)
    }

    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        self.store.read_stream_typed(stream, from, selection)
    }

    fn read_stream_positions(
        &self,
        stream: &str,
        batch: usize,
        sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.store.read_stream_positions(stream, batch, sink)
    }

    fn read_stream_batched(
        &self,
        stream: &str,
        from: Revision,
        batch: usize,
        sink: &mut EventBatchSink,
    ) -> Result<(), Error> {
        self.store.read_stream_batched(stream, from, batch, sink)
    }

    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        self.store.latest_in_group(stream, group)
    }

    fn read_group(&self, stream: &str, group: &str, after: Position) -> Result<Vec<Event>, Error> {
        self.store.read_group(stream, group, after)
    }

    fn read_by_record_id(
        &self,
        stream: &str,
        types: &[&str],
        id: &str,
    ) -> Result<Vec<Event>, Error> {
        self.store.read_by_record_id(stream, types, id)
    }

    fn read_question_records(&self, stream: &str) -> Result<Vec<Event>, Error> {
        self.store.read_question_records(stream)
    }

    fn whose(&self) -> Option<&Stamp> {
        self.store.whose()
    }
    fn new_id(&self) -> String {
        self.store.new_id()
    }
}

/// What [`FoldingStore::append_and_fold`] did: the store's own report of what it wrote, and what became
/// of folding it into the context graph - which the caller reports, never drops.
#[must_use = "a fold that is not reported is a fold that can be silently lost"]
#[derive(Debug)]
pub struct AppendedAndFolded {
    pub appended: Appended,
    pub fold: Fold,
}

/// The key parser's OWN contract, at the unit level: which identity and generation a recorded key
/// names.
#[cfg(test)]
mod key_tests {
    use super::derived_key_parts;

    /// `@` is an ordinary character in a real path (a vendored `pkg@1.2.3/` directory, a scoped
    /// package folder), and only the key form's OWN trailing `@<hash>` separates identity from
    /// generation: a split from the LEFT would collapse two different files onto one identity.
    #[test]
    fn two_files_whose_paths_contain_an_at_sign_stay_two_batch_identities() {
        assert_eq!(
            [
                "gc/vendor/pkg@1.2.3/a.rs@h1#0",
                "gc/vendor/pkg@4.5.6/b.rs@h2#0",
                "gd/a#1/b@2/c.md@deadbeef#12",
            ]
            .map(derived_key_parts),
            [
                Some(("gc/vendor/pkg@1.2.3/a.rs", "h1")),
                Some(("gc/vendor/pkg@4.5.6/b.rs", "h2")),
                Some(("gd/a#1/b@2/c.md", "deadbeef")),
            ],
            "identity and generation split from the RIGHT, at the key authority's own separators"
        );
    }

    /// The rows cover every reject arm the parser has. They are not one row per arm: a guard
    /// testing two conditions needs a row per condition, and two differently shaped keys can land
    /// on the same arm.
    #[test]
    fn a_key_that_is_not_the_content_key_shape_names_no_generation() {
        for key in [
            "gcsrca.rs@h1#0",    // no `/` anywhere: the prefix split itself finds no separator
            "gcsrc/a.rs@h1",     // `gcsrc` parses AS the prefix, so this rejects at the `#` tail
            "/src/a.rs@h1#0",    // empty prefix
            "gc/src/a.rs@h1",    // no `#<i>` tail
            "gc/src/a.rs@h1#",   // empty index
            "gc/src/a.rs@h1#0a", // non-digit in the index
            "gc/src/a.rs@h1#-1", // ditto: a sign is not a digit
            "gc/src/a.rs#0",     // no `@`: nothing separates the generation
            "gc/@h1#0",          // empty file
            "gc/src/a.rs@#0",    // empty generation
        ] {
            assert_eq!(
                derived_key_parts(key),
                None,
                "{key:?} is not the content-key shape, so it names no batch identity"
            );
        }

        // The positive control, so the table proves a REJECT rather than a parser that says no to
        // everything: the well-formed shape still yields its identity and generation.
        assert_eq!(
            derived_key_parts("gc/src/a.rs@h1#0"),
            Some(("gc/src/a.rs", "h1")),
            "the well-formed content key still parses"
        );
    }
}

/// THE LATEST-GENERATION READER (spec 101), at the unit level: which generation the one domain
/// reader cuts from the store's group answer, a derived row's or a ledger entry's (spec 107). The
/// store's own answer is pinned per backend by the contract suite; here the store is a double
/// answering one fixed head, so every arm of the reader is driven directly.
#[cfg(test)]
mod group_lookup_tests {
    use super::{latest_generation, META_REPLAY_KEY};
    use crate::contextgraph::{TYPE_CODE_ENTITY_EXTRACTED, TYPE_REVIEW_FINDING};
    use crate::eventstore::GroupHead;
    use crate::test_support::GroupLookupOnly;
    use std::collections::BTreeMap;

    /// A lookup-only store answering `head` for every group.
    fn answering(head: Option<GroupHead>) -> GroupLookupOnly {
        GroupLookupOnly::new(Ok(head))
    }

    fn head(type_: &str, key: Option<&str>) -> GroupHead {
        let mut meta = BTreeMap::new();
        if let Some(key) = key {
            meta.insert(META_REPLAY_KEY.to_string(), key.to_string());
        }
        GroupHead {
            position: 7,
            type_: type_.to_string(),
            meta,
        }
    }

    #[test]
    fn the_latest_generation_is_cut_from_the_newest_group_members_replay_key() {
        let store = answering(Some(head(TYPE_CODE_ENTITY_EXTRACTED, Some("gc/a.rs@h2#3"))));
        assert_eq!(
            latest_generation(&store, "rigger", "gc/a.rs").unwrap(),
            Some("h2".to_string())
        );
        assert_eq!(
            store.asked(),
            [("rigger".to_string(), "gc/a.rs".to_string())],
            "one group lookup of that identity on that stream, and nothing else"
        );
    }

    /// A ledger entry is a recording (spec 107): the newest member being a hand-built
    /// `GenerationIngested` answers the generation its replay key names, with the one lookup a
    /// derived row costs.
    #[test]
    fn the_latest_generation_of_an_identity_whose_newest_member_is_a_ledger_entry_is_the_entrys() {
        let store = answering(Some(head(
            crate::retention::TYPE_GENERATION_INGESTED,
            Some("gc/a.rs@h9#3"),
        )));
        assert_eq!(
            latest_generation(&store, "rigger", "gc/a.rs").unwrap(),
            Some("h9".to_string())
        );
        assert_eq!(
            store.asked(),
            [("rigger".to_string(), "gc/a.rs".to_string())],
            "one group lookup of that identity on that stream, and nothing else"
        );
    }

    #[test]
    fn no_recorded_member_a_non_perception_member_or_an_unparseable_key_answers_no_generation() {
        for (store, why) in [
            (answering(None), "a never-recorded identity"),
            (
                answering(Some(head(TYPE_REVIEW_FINDING, Some("gc/a.rs@h2#0")))),
                "a newest member outside the perception types (type first)",
            ),
            (
                answering(Some(head(
                    crate::retention::TYPE_GENERATION_INGESTED,
                    Some("gc/a.rs"),
                ))),
                "a newest ledger entry whose key does not parse",
            ),
            (
                answering(Some(head(TYPE_CODE_ENTITY_EXTRACTED, Some("gc/a.rs")))),
                "a newest member whose key does not parse",
            ),
            (
                answering(Some(head(TYPE_CODE_ENTITY_EXTRACTED, None))),
                "a newest member with no replay key",
            ),
        ] {
            assert_eq!(
                latest_generation(&store, "rigger", "gc/a.rs").unwrap(),
                None,
                "{why} answers no generation, so its batch re-emits"
            );
        }
    }
}
