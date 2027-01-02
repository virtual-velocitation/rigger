//! The backend-agnostic contract suite: every EventStore implementation must pass
//! it, so the embedded SQLite store is a faithful proxy for the KurrentDB server.
//! Both adapters' tests call `assert_contract`.

use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::{
    Direction, Error, Event, EventStore, ExpectedRevision, Filter, GroupHead, TypeSelection,
    META_GROUP,
};

/// Run every contract check against a store, panicking on any violation.
pub fn assert_contract(store: &dyn EventStore) {
    append_assigns_revisions(store);
    optimistic_concurrency_reports_actual(store);
    exact_revision_concurrency_round_trips(store);
    append_races_one_stream_serialize_to_the_named_conflict(store);
    meta_and_valid_from_round_trip(store);
    an_event_with_no_id_and_no_time_gets_both_as_it_is_appended(store);
    subscription_replays_then_goes_live(store);
    stream_subscription_replays_then_goes_live(store);
    stream_subscription_from_nonzero_revision_skips_earlier(store);
    backward_stream_read_reverses_set(store);
    forward_stream_read_honors_nonzero_from(store);
    backward_all_read_reverses_set(store);
    all_position_round_trips_into_read_and_subscribe(store);
    a_page_reads_up_to_max_events_past_from_and_pages_resume_without_a_gap(store);
    the_log_head_is_the_newest_position_issued_and_every_later_append_lands_above_it(store);
    nonexistent_stream_reads_empty(store);
    concurrent_appends_to_distinct_streams_get_distinct_positions(store);
    append_reports_every_event_at_the_position_the_store_holds_it(store);
    append_of_one_event_answers_the_position_the_store_holds_it(store);
    append_of_no_events_reports_nothing(store);
    last_position_answers_the_newest_boundary_without_reading_the_stream(store);
    typed_read_hands_back_only_the_selected_types_from_a_revision(store);
    positions_read_hands_every_position_of_the_stream_in_order_in_batches(store);
    batched_read_hands_the_stream_from_a_revision_in_bounded_batches_with_its_head(store);
    latest_in_group_answers_the_newest_member_without_reading_the_stream(store);
    a_group_read_hands_back_the_members_past_a_position_in_log_order(store);
    a_record_read_hands_back_the_events_of_its_types_holding_the_id(store);
    a_question_read_hands_back_the_questions_answers_and_claims_alone(store);
    a_grouped_append_under_an_unmet_expectation_records_nothing(store);
    an_append_holding_a_derived_event_is_refused_naming_its_type_and_writes_nothing(store);
    a_long_start_reads_as_appended_by_every_read_and_both_subscriptions(store);
}

/// An agent's start whose prompt is 80 KB of prose, no two of them alike: the start of the agent
/// `role` of the unit `u1`, for its `attempt`.
pub(super) fn a_long_start(role: &str, attempt: u32) -> Event {
    use crate::test_support::{prose, test_request};
    use rigger_domain::spawn::SpawnEvent;
    let first = u64::from(attempt) * 80;
    let prompt: String = (first..first + 80).map(prose).collect();
    let start = test_request("u1", "implement", role, attempt, &prompt);
    start.to_event().expect("a start encodes")
}

/// WHAT A STORE DOES WITH A START IS ITS OWN AFFAIR (spec 237): starts of 80 KB of prose, in a run's
/// stream and in a meeting's, with events of other types between them, are handed over with the data
/// they were appended with, each in its place, by every read and both subscriptions.
fn a_long_start_reads_as_appended_by_every_read_and_both_subscriptions(store: &dyn EventStore) {
    use super::namespace::Namespaced;
    use rigger_domain::run::STREAM;
    use rigger_domain::spawn::{spawn_id, TYPE_SPAWN_REQUESTED};
    const PROJECT: &str = "c-starts";
    for (role, project) in [
        ("implementer", PROJECT.to_string()),
        ("seat:critic", Namespaced::critiques_of(PROJECT)),
    ] {
        let stream = &Namespaced::scoped_name(&project, STREAM);
        let appended = [
            a_long_start(role, 0).with_meta("k", "v"),
            Event::new("Between", b"{\"n\":1}".to_vec()),
            a_long_start(role, 1).with_meta(META_GROUP, "starts"),
            Event::new("Between", b"{\"n\":3}".to_vec()),
        ];
        // Alone, and as one of several.
        for (expected, events) in [
            (ExpectedRevision::NoStream, &appended[..1]),
            (ExpectedRevision::Exact(0), &appended[1..]),
        ] {
            store.append(stream, expected, events).unwrap();
        }
        let whole = store.read_stream(stream, 0, Direction::Forward).unwrap();
        // Not assert_eq!, whose message would hold each prompt twice.
        let as_appended = |read: &Event, (at, was): (i64, &Event)| {
            (&read.type_, &read.data, &read.meta, read.revision)
                == (&was.type_, &was.data, &was.meta, at)
        };
        assert_eq!(whole.len(), appended.len(), "{stream}");
        let same =
            (whole.iter().zip((0..).zip(&appended))).all(|(read, was)| as_appended(read, was));
        assert!(same, "{stream}: the stream reads as appended");

        let filter = Filter {
            stream_prefix: Some(stream.clone()),
        };
        let replayed = |sub: Result<super::Subscription, Error>| {
            let sub = sub?;
            Ok((0..4)
                .map_while(|_| sub.recv_timeout(Duration::from_secs(10)))
                .collect())
        };
        let mut batched = Vec::new();
        let mut in_batches = |events: &[Event], _| {
            batched.extend(events.to_vec());
            Ok(())
        };
        store
            .read_stream_batched(stream, 0, 3, &mut in_batches)
            .unwrap();
        let starts = TypeSelection::Only(&[TYPE_SPAWN_REQUESTED]);
        let others = TypeSelection::Except(&[TYPE_SPAWN_REQUESTED]);
        let second = spawn_id("u1", role, 1);
        let (backward, forward) = (Direction::Backward, Direction::Forward);
        // (the read, what it answered, the revisions it owes in order)
        type Row<'a> = (&'a str, Result<Vec<Event>, Error>, &'a [usize]);
        let rows: [Row; 13] = [
            (
                "backward",
                store.read_stream(stream, 0, backward),
                &[3, 2, 1, 0],
            ),
            (
                "from a start",
                store.read_stream(stream, 2, forward),
                &[2, 3],
            ),
            (
                "the log",
                store.read_all(0, forward, &filter),
                &[0, 1, 2, 3],
            ),
            (
                "the log backward",
                store.read_all(0, backward, &filter),
                &[3, 2, 1, 0],
            ),
            (
                "the log past a start",
                store.read_all(whole[0].position, forward, &filter),
                &[1, 2, 3],
            ),
            ("a page", store.read_all_page(0, &filter, 3), &[0, 1, 2]),
            (
                "starts alone",
                store.read_stream_typed(stream, 0, starts),
                &[0, 2],
            ),
            (
                "no start, from one",
                store.read_stream_typed(stream, 2, others),
                &[3],
            ),
            ("batched", Ok(batched), &[0, 1, 2, 3]),
            (
                "by its id",
                store.read_by_record_id(stream, &[TYPE_SPAWN_REQUESTED], &second),
                &[2],
            ),
            ("its group", store.read_group(stream, "starts", 0), &[2]),
            (
                "the log's subscription",
                replayed(store.subscribe_all(0, &filter)),
                &[0, 1, 2, 3],
            ),
            (
                "the stream's subscription",
                replayed(store.subscribe_stream(stream, 0)),
                &[0, 1, 2, 3],
            ),
        ];
        for (read, events, revisions) in rows {
            let events = events.unwrap_or_else(|e| panic!("{stream}, {read}: {e}"));
            let at: Vec<usize> = events.iter().map(|e| e.revision as usize).collect();
            assert_eq!(at, revisions, "{stream}, {read}");
            let same = events.iter().all(|e| *e == whole[e.revision as usize]);
            assert!(same, "{stream}, {read}: each event whole, as appended");
        }
        let head = store.latest_in_group(stream, "starts").unwrap();
        let head = head.map(|head| (head.position, head.type_));
        let newest = (whole[2].position, TYPE_SPAWN_REQUESTED.to_string());
        assert_eq!(head, Some(newest), "{stream}: the newest of its group");
    }
}

/// An event of type `t` stamped with `group` (when given) and a `tag` entry naming it.
fn grouped(t: &str, group: Option<&str>, tag: &str) -> Event {
    let event = Event::new(t, b"{}".to_vec()).with_meta("tag", tag);
    match group {
        Some(group) => event.with_meta(META_GROUP, group),
        None => event,
    }
}

/// The head a group lookup answers for an event of type `t` at `position` whose whole metadata is
/// its `group` and one more entry, `name` holding `value`.
fn group_head(position: u64, t: &str, group: &str, name: &str, value: &str) -> GroupHead {
    GroupHead {
        position,
        type_: t.to_string(),
        meta: [(META_GROUP, group), (name, value)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

/// THE RECORD READ: `read_by_record_id` hands back, in log order, the events of THAT stream of the
/// named types whose data holds the record id as its top-level `"id"` string - every restatement,
/// never an event of another type or stream carrying the id, never an event whose `"id"` is not a
/// string or whose data is not a JSON object, and nothing for an id no event holds or for no
/// type named. A repeated `"id"` key holds its first value. The backends agree on every row a
/// rigger writer makes (valid UTF-8 JSON objects), so rows only another writer could make, such as
/// a key holding a lone surrogate escape or a value nested past 1000 levels, are kept out of this
/// table.
fn a_record_read_hands_back_the_events_of_its_types_holding_the_id(store: &dyn EventStore) {
    let at = |t: &str, data: &str| Event::new(t, data.as_bytes().to_vec());
    store
        .append(
            "c-record",
            ExpectedRevision::NoStream,
            &[
                at("Decision", r#"{"id":"r-1","n":0}"#),
                at("Finding", r#"{"id":"r-2","n":1}"#),
                at("Other", r#"{"id":"r-1","n":2}"#),
                at("Decision", r#"{"id":1,"n":3}"#),
                at("Decision", "not json"),
                at("Decision", r#"["r-1"]"#),
                at("Finding", r#"{"n":6,"id":"r-1"}"#),
                at("Decision", r#"{"id":"r-1","n":7}"#),
                at("Decision", r#"{"id":"r-3","id":"r-1","n":8}"#),
            ],
        )
        .expect("the fixture stream appends");
    store
        .append(
            "c-record-sibling",
            ExpectedRevision::NoStream,
            &[at("Decision", r#"{"id":"r-1","n":9}"#)],
        )
        .expect("the sibling stream appends");
    let read = |types: &[&str], id: &str| -> Vec<i64> {
        store
            .read_by_record_id("c-record", types, id)
            .unwrap_or_else(|e| panic!("the record read must succeed: {e}"))
            .into_iter()
            .map(|e| {
                assert_eq!(e.stream, "c-record", "only the named stream is read");
                e.revision
            })
            .collect()
    };
    let rows: [(&[&str], &str, &[i64], &str); 6] = [
        (
            &["Decision", "Finding"],
            "r-1",
            &[0, 6, 7],
            "every restatement of the named types, in log order",
        ),
        (&["Decision"], "r-1", &[0, 7], "only the named types"),
        (&["Finding"], "r-2", &[1], "each id its own records"),
        (
            &["Decision"],
            "r-3",
            &[8],
            "a repeated id key holds its first value",
        ),
        (
            &["Decision", "Finding"],
            "r-9",
            &[],
            "an id no event holds reads nothing",
        ),
        (&[], "r-1", &[], "no type named reads nothing"),
    ];
    for (types, id, revisions, why) in rows {
        assert_eq!(read(types, id), revisions, "{why}");
    }
}

/// THE READ OF THE RECORDS OF QUESTIONS (spec 206): `read_question_records` hands back, in log order,
/// each question, answer and claim of THAT stream, and none of its other decisions, one that carries
/// a key of theirs without being one included, nor an event of another type or another stream.
fn a_question_read_hands_back_the_questions_answers_and_claims_alone(store: &dyn EventStore) {
    use crate::test_support::{a_harm, a_question, answering, claiming, raising};
    use serde_json::json;
    let at = |t: &str, data: serde_json::Value| Event::new(t, data.to_string().into_bytes());
    let decided = |data| at("DecisionMade", data);
    let asked = |id: &str| raising(id, "wait?", &a_question());
    // (the event, whether the read hands it back)
    let rows = [
        (decided(json!({"id": "d-1", "summary": "go on"})), false),
        (decided(asked("q-1")), true),
        (at("LessonLearned", asked("l-1")), false),
        (decided(answering("a-1", "q-1", "wait")), true),
        (decided(json!({"id": "d-2", "question": null})), false),
        (decided(json!({"id": "d-3", "question": "why"})), false),
        (decided(claiming("c-1", "q-1", a_harm())), true),
        (at("ReviewFinding", json!({"id": "f-1"})), false),
        (Event::new("DecisionMade", b"not json".to_vec()), false),
        (decided(asked("q-2")), true),
    ];
    let expected: Vec<i64> = (rows.iter().zip(0..))
        .filter_map(|((_, read), revision)| read.then_some(revision))
        .collect();
    let events = rows.map(|(event, _)| event);
    for (stream, events) in [
        ("c-question", &events[..]),
        ("c-question-sibling", &events[1..2]),
    ] {
        store
            .append(stream, ExpectedRevision::NoStream, events)
            .expect("the fixture streams append");
    }
    let read = |stream: &str| -> Vec<(String, i64)> {
        let read = store.read_question_records(stream);
        let read = read.unwrap_or_else(|e| panic!("the read must succeed: {e}"));
        read.into_iter().map(|e| (e.stream, e.revision)).collect()
    };
    let of = |stream: &str, revisions: Vec<i64>| -> Vec<(String, i64)> {
        (revisions.into_iter())
            .map(|revision| (stream.to_string(), revision))
            .collect()
    };
    assert_eq!(read("c-question"), of("c-question", expected));
    assert_eq!(
        read("c-question-sibling"),
        of("c-question-sibling", vec![0])
    );
    assert_eq!(read("c-question-none"), of("c-question-none", vec![]));
}

/// THE GROUP LOOKUP (spec 101): `latest_in_group` answers the NEWEST event of THAT stream stamped
/// with THAT group - its position, type and metadata - from the backend's own group index or group
/// stream, never by reading the stream. Pinned here so every backend owes it: the newest member
/// (not the first), of that group (not the newest event), on that stream (not a sibling's later
/// member), and the counting double proves the lookup handed back no event and issued no read.
fn latest_in_group_answers_the_newest_member_without_reading_the_stream(store: &dyn EventStore) {
    let appended = store
        .append(
            "c-group",
            ExpectedRevision::NoStream,
            &[
                grouped("X", Some("gc/a.rs"), "a-first"),
                grouped("X", Some("gc/b.rs"), "b-only"),
                grouped("X", None, "ungrouped"),
                grouped("Y", Some("gc/a.rs"), "a-newest"),
                grouped("X", None, "ungrouped-after"),
            ],
        )
        .expect("the grouped stream appends");
    let at = crate::event_fixtures::placed_positions(&appended);
    store
        .append(
            "c-group-sibling",
            ExpectedRevision::NoStream,
            &[grouped("Z", Some("gc/a.rs"), "sibling")],
        )
        .expect("the sibling stream appends");

    let counted = crate::event_fixtures::ReadCountingStore::new(store);
    let lookup = |stream: &str, group: &str| {
        counted
            .latest_in_group(stream, group)
            .unwrap_or_else(|e| panic!("the group lookup on {stream:?} must succeed: {e}"))
    };
    let head =
        |position: u64, t: &str, group: &str, tag: &str| group_head(position, t, group, "tag", tag);
    assert_eq!(
        lookup("c-group", "gc/a.rs"),
        Some(head(at[3], "Y", "gc/a.rs", "a-newest")),
        "the NEWEST member of the group, with its type and metadata"
    );
    assert_eq!(
        lookup("c-group", "gc/b.rs"),
        Some(head(at[1], "X", "gc/b.rs", "b-only")),
        "each group answers its own newest member, however many events follow it"
    );
    assert_eq!(
        lookup("c-group", "gc/never.rs"),
        None,
        "a group the stream never recorded has no member"
    );
    assert_eq!(
        lookup("c-group-never-written", "gc/a.rs"),
        None,
        "a stream that does not exist has no member"
    );
    assert_eq!(
        lookup("c-group-sibling", "gc/a.rs").map(|h| h.type_),
        Some("Z".to_string()),
        "a sibling stream's member answers only for that sibling"
    );
    assert_eq!(
        counted.materialized(),
        0,
        "the lookup hands back no event: {:?}",
        counted.reads()
    );
    let lookups_only = counted
        .reads()
        .iter()
        .all(|r| matches!(r, crate::event_fixtures::CountedRead::LatestInGroup { .. }));
    assert!(
        lookups_only && counted.reads().len() == 5,
        "the lookup issues no stream or $all read: {:?}",
        counted.reads()
    );
    assert_eq!(
        store
            .read_stream("c-group", 0, Direction::Forward)
            .unwrap()
            .iter()
            .map(|e| e.type_.as_str())
            .collect::<Vec<_>>(),
        ["X", "X", "X", "Y", "X"],
        "grouping adds no event to the stream a caller reads"
    );
}

/// THE GROUP READ: `read_group` hands back, in log order, every event of THAT stream carrying THAT
/// group past a log position, each whole as a read of the stream hands it: all of them past 0, each
/// member of one append its own, none at or before the position, and nothing for a group or a stream
/// that was never written.
fn a_group_read_hands_back_the_members_past_a_position_in_log_order(store: &dyn EventStore) {
    let member = |tag| grouped("X", Some("messages"), tag);
    let batches: [&[Event]; 2] = [
        &[member("one"), grouped("X", None, "between"), member("two")],
        &[grouped("X", Some("other"), "other"), member("three")],
    ];
    for batch in batches {
        store
            .append("c-group-read", ExpectedRevision::Any, batch)
            .expect("the grouped stream appends");
    }
    store
        .append(
            "c-group-read-sibling",
            ExpectedRevision::NoStream,
            &[member("sibling")],
        )
        .expect("the sibling stream appends");
    let stream = store.read_stream("c-group-read", 0, Direction::Forward);
    let stream = stream.unwrap();
    let [one, between, two, _, three] = &stream[..] else {
        panic!("the stream holds what was appended: {stream:?}")
    };
    for (after, members) in [
        (0, vec![one, two, three]),
        (one.position, vec![two, three]),
        (between.position, vec![two, three]),
        (two.position, vec![three]),
        (three.position, vec![]),
    ] {
        let read = store.read_group("c-group-read", "messages", after);
        assert_eq!(
            read.unwrap().iter().collect::<Vec<_>>(),
            members,
            "past {after}"
        );
    }
    for (stream, group) in [("c-group-read", "never"), ("c-group-never", "messages")] {
        let read = store.read_group(stream, group, 0).unwrap();
        assert_eq!(read, [], "{stream} {group}");
    }
}

/// A grouped append whose expectation the stream does not meet is the caller's conflict and
/// records nothing: the group's latest member is unchanged, so a refused append can never be
/// answered as a recording.
fn a_grouped_append_under_an_unmet_expectation_records_nothing(store: &dyn EventStore) {
    store
        .append(
            "c-group-refused",
            ExpectedRevision::NoStream,
            &[grouped("X", Some("gc/a.rs"), "recorded")],
        )
        .expect("the first grouped append lands");
    for expected in [ExpectedRevision::Exact(5), ExpectedRevision::NoStream] {
        match store.append(
            "c-group-refused",
            expected,
            &[grouped("X", Some("gc/a.rs"), "refused")],
        ) {
            Err(Error::Conflict { actual, .. }) => assert_eq!(actual, 0, "{expected:?}"),
            other => panic!("an unmet expectation {expected:?} must conflict: {other:?}"),
        }
    }
    let tag = store
        .latest_in_group("c-group-refused", "gc/a.rs")
        .unwrap()
        .and_then(|h| h.meta.get("tag").cloned());
    assert_eq!(tag.as_deref(), Some("recorded"));
    store
        .append(
            "c-group-refused",
            ExpectedRevision::Exact(0),
            &[grouped("X", Some("gc/a.rs"), "met")],
        )
        .expect("a met expectation appends");
    let tag = store
        .latest_in_group("c-group-refused", "gc/a.rs")
        .unwrap()
        .and_then(|h| h.meta.get("tag").cloned());
    assert_eq!(tag.as_deref(), Some("met"), "a met expectation records");
}

/// THE STORE REFUSES A DERIVED APPEND: an append whose batch holds an event of a derived type -
/// alone, or anywhere among events the store keeps - is refused with the named error carrying
/// the first derived type of the batch, and writes NO event of it: not the knowledge event ahead
/// of the derived one, not the grouped event beside it, whose group stays without a member. A
/// batch of a knowledge event, a grouped knowledge event and a type no class list names is
/// accepted whole, on a stream the refused batches left unborn, and a derived batch refused
/// after it, under an expectation the stream meets, leaves that stream as it stood.
fn an_append_holding_a_derived_event_is_refused_naming_its_type_and_writes_nothing(
    store: &dyn EventStore,
) {
    use rigger_domain::retention::DERIVED_TYPES;
    let stream = "c-derived";
    let of = |t: &str| Event::new(t, b"{}".to_vec());
    let grouped = |tag: &str| grouped("DecisionMade", Some("gc/a.rs"), tag);
    use crate::test_support::naming;
    let refused = |expected: ExpectedRevision, events: &[Event]| {
        crate::test_support::refused(store.append(stream, expected, events))
    };
    let held = || -> Vec<String> {
        store
            .read_stream(stream, 0, Direction::Forward)
            .expect("the stream reads")
            .into_iter()
            .map(|e| e.type_)
            .collect()
    };
    let head_of_the_group = || {
        store
            .latest_in_group(stream, "gc/a.rs")
            .expect("the group lookup must succeed")
            .map(|h| h.meta.get("tag").cloned())
    };

    assert_eq!(
        DERIVED_TYPES,
        [
            "CodeEntityExtracted",
            "EdgeInferred",
            "DocConceptExtracted",
            "DocLinkExtracted",
            "GenerationIngested",
            "CommunityAssigned",
            "ConceptDerived",
            "ConceptRealized"
        ],
        "the eight derived types the refusal is pinned over"
    );
    for derived in DERIVED_TYPES {
        assert_eq!(
            refused(ExpectedRevision::Any, &[of(derived)]),
            naming(derived),
            "a batch of one derived event"
        );
    }
    assert_eq!(
        refused(
            ExpectedRevision::NoStream,
            &[
                of("DecisionMade"),
                grouped("k1"),
                of("DocLinkExtracted"),
                of("CodeEntityExtracted"),
            ],
        ),
        naming("DocLinkExtracted"),
        "the first derived type in batch order is named, wherever it stands in the batch"
    );
    assert_eq!(
        (held(), head_of_the_group()),
        (Vec::new(), None),
        "a refused batch writes none of its events, and its grouped event joins no group"
    );

    let kept = [of("DecisionMade"), grouped("k1"), of("ReviewVerdict")];
    let appended = store
        .append(stream, ExpectedRevision::NoStream, &kept)
        .expect("knowledge, a grouped event and a type no list names are accepted on a stream the refused batches never created");
    assert_eq!(appended.written(), 3, "every kept event is written");
    let stood = (
        vec![
            "DecisionMade".to_string(),
            "DecisionMade".to_string(),
            "ReviewVerdict".to_string(),
        ],
        Some(Some("k1".to_string())),
    );
    assert_eq!((held(), head_of_the_group()), stood);

    assert_eq!(
        refused(
            ExpectedRevision::Exact(2),
            &[grouped("k2"), of("GenerationIngested")],
        ),
        naming("GenerationIngested"),
        "a derived batch is refused under an expectation the stream meets"
    );
    assert_eq!(
        (held(), head_of_the_group()),
        stood,
        "the stream and the group stand as they stood before the refused batch"
    );
}

/// THE BATCHED READ (spec 101): `read_stream_batched` hands the sink the events of THAT stream from
/// revision `from` - exactly the events a full read of it from `from` holds, whole (stream name,
/// revision, position, type, payload, metadata and valid-time alike), in order - in batches of at
/// most `batch`, each with the position of the stream's last event, and nothing of another stream;
/// a stream the store does not hold, or a `from` past its end, hands nothing, and a sink's error
/// ends the read with that error.
fn batched_read_hands_the_stream_from_a_revision_in_bounded_batches_with_its_head(
    store: &dyn EventStore,
) {
    let at = |t: &str| {
        Event::new(t, t.as_bytes().to_vec())
            .with_meta("tag", t)
            .with_valid_from(UNIX_EPOCH + Duration::from_secs(u64::from(t.as_bytes()[0])))
    };
    for (stream, t) in [
        ("c-batched", "A"),
        ("c-batched-sibling", "S"),
        ("c-batched", "B"),
        ("c-batched", "C"),
        ("c-batched-sibling", "S"),
        ("c-batched", "D"),
        ("c-batched", "E"),
        ("c-batched", "F"),
    ] {
        store
            .append(stream, ExpectedRevision::Any, &[at(t)])
            .expect("the fixture stream appends");
    }
    let held = store
        .read_stream("c-batched", 0, Direction::Forward)
        .expect("the stream reads");
    let head = held.last().unwrap().position;
    let batches = |stream: &str, from| -> Vec<(Vec<Whole>, u64)> {
        let mut out = Vec::new();
        store
            .read_stream_batched(stream, from, 2, &mut |events, head| {
                out.push((events.iter().map(whole).collect(), head));
                Ok(())
            })
            .unwrap_or_else(|e| panic!("the batched read must succeed: {e}"));
        out
    };
    let full =
        |range: std::ops::Range<usize>| -> Vec<Whole> { held[range].iter().map(whole).collect() };
    assert_eq!(
        batches("c-batched", 1),
        vec![(full(1..3), head), (full(3..5), head), (full(5..6), head)],
        "the stream from revision 1, in order, in batches of at most two, each with the head"
    );
    assert_eq!(
        batches("c-batched", 0).len(),
        3,
        "from revision 0 the six events hand in three batches of two"
    );
    assert_eq!(
        (
            batches("c-batched", 6),
            batches("c-batched-never-written", 0)
        ),
        (Vec::new(), Vec::new()),
        "a from past the end, and a stream the store does not hold, hand nothing"
    );
    let mut calls = 0;
    let refused = store.read_stream_batched("c-batched", 0, 2, &mut |_, _| {
        calls += 1;
        Err(Error::Backend("the sink refused".to_string()))
    });
    assert_eq!(
        (refused.map_err(|e| e.to_string()), calls),
        (Err("event store: the sink refused".to_string()), 1),
        "a sink's error ends the read with that error"
    );
}

/// An event whole, as a read hands it: every field of it, the id, stream name, revision and
/// position the store stamped, its type, payload, metadata and both times.
type Whole = (
    String,
    String,
    super::Revision,
    super::Position,
    String,
    Vec<u8>,
    std::collections::BTreeMap<String, String>,
    std::time::SystemTime,
    std::time::SystemTime,
);

/// Every field of `e`, so two reads of one event compare whole.
fn whole(e: &Event) -> Whole {
    (
        e.id.clone(),
        e.stream.clone(),
        e.revision,
        e.position,
        e.type_.clone(),
        e.data.clone(),
        e.meta.clone(),
        e.valid_from,
        e.recorded_at,
    )
}

/// THE POSITIONS READ (spec 101): `read_stream_positions` hands the sink the global position of
/// every event of THAT stream - exactly the positions a full read of it holds - in position order,
/// in batches of at most `batch`, and nothing of another stream; a stream the store does not hold
/// hands nothing, and a sink's error ends the read with that error.
fn positions_read_hands_every_position_of_the_stream_in_order_in_batches(store: &dyn EventStore) {
    let at = |t: &str| Event::new(t, b"{}".to_vec());
    for (stream, t) in [
        ("c-positions", "A"),
        ("c-positions-sibling", "S"),
        ("c-positions", "B"),
        ("c-positions", "C"),
        ("c-positions-sibling", "S"),
        ("c-positions", "D"),
        ("c-positions", "E"),
    ] {
        store
            .append(stream, ExpectedRevision::Any, &[at(t)])
            .expect("the fixture stream appends");
    }
    let held: Vec<u64> = crate::test_support::positions_of(
        &store
            .read_stream("c-positions", 0, Direction::Forward)
            .expect("the stream reads"),
    );
    let batches = |stream: &str| -> Vec<Vec<u64>> {
        let mut out = Vec::new();
        store
            .read_stream_positions(stream, 2, &mut |positions| {
                out.push(positions.to_vec());
                Ok(())
            })
            .unwrap_or_else(|e| panic!("the positions read must succeed: {e}"));
        out
    };
    assert_eq!(
        batches("c-positions"),
        vec![held[..2].to_vec(), held[2..4].to_vec(), held[4..].to_vec()],
        "every position of the stream, in order, in batches of at most two"
    );
    assert_eq!(
        batches("c-positions-never-written"),
        Vec::<Vec<u64>>::new(),
        "a stream the store does not hold hands nothing"
    );
    let mut calls = 0;
    let refused = store.read_stream_positions("c-positions", 2, &mut |_| {
        calls += 1;
        Err(Error::Backend("the sink refused".to_string()))
    });
    assert_eq!(
        (refused.map_err(|e| e.to_string()), calls),
        (Err("event store: the sink refused".to_string()), 1),
        "a sink's error ends the read with that error"
    );
}

/// THE TYPED READ (spec 101): `read_stream_typed` hands back exactly the events of THAT stream,
/// from the event at revision `from` (inclusive), whose type the selection admits, in log order:
/// `Only` the named types, or every type `Except` the named ones, and nothing else, so a refused
/// event is never materialized for the caller.
fn typed_read_hands_back_only_the_selected_types_from_a_revision(store: &dyn EventStore) {
    let at = |t: &str| Event::new(t, b"{}".to_vec());
    store
        .append(
            "c-typed",
            ExpectedRevision::NoStream,
            &[
                at("Lesson"),
                at("Derived"),
                at("Work"),
                at("Lesson"),
                at("Derived"),
                at("Other"),
                at("Work"),
            ],
        )
        .expect("the fixture stream appends");
    store
        .append(
            "c-typed-sibling",
            ExpectedRevision::NoStream,
            &[at("Lesson"), at("Work")],
        )
        .expect("the sibling stream appends");
    let read = |from, selection| -> Vec<(String, i64)> {
        store
            .read_stream_typed("c-typed", from, selection)
            .unwrap_or_else(|e| panic!("the typed read must succeed: {e}"))
            .into_iter()
            .map(|e| {
                assert_eq!(e.stream, "c-typed", "only the named stream is read");
                (e.type_, e.revision)
            })
            .collect()
    };
    let pairs = |v: &[(&str, i64)]| -> Vec<(String, i64)> {
        v.iter().map(|(t, r)| (t.to_string(), *r)).collect()
    };
    assert_eq!(
        read(0, TypeSelection::Only(&["Lesson", "Work"])),
        pairs(&[("Lesson", 0), ("Work", 2), ("Lesson", 3), ("Work", 6)]),
        "Only hands back the named types, in revision order"
    );
    assert_eq!(
        read(3, TypeSelection::Only(&["Lesson"])),
        pairs(&[("Lesson", 3)]),
        "the from revision is inclusive and bounds the Only read"
    );
    assert_eq!(
        read(2, TypeSelection::Except(&["Derived", "Lesson"])),
        pairs(&[("Work", 2), ("Other", 5), ("Work", 6)]),
        "Except refuses the named types from an inclusive from revision"
    );
    assert_eq!(
        read(0, TypeSelection::Except(&[])),
        pairs(&[
            ("Lesson", 0),
            ("Derived", 1),
            ("Work", 2),
            ("Lesson", 3),
            ("Derived", 4),
            ("Other", 5),
            ("Work", 6),
        ]),
        "an Except naming nothing is the whole stream"
    );
    assert_eq!(
        read(0, TypeSelection::Only(&["Absent"])),
        pairs(&[]),
        "a type the stream never recorded selects nothing"
    );
    assert_eq!(
        read(7, TypeSelection::Except(&[])),
        pairs(&[]),
        "a revision past the stream's last reads nothing"
    );
    assert!(
        store
            .read_stream_typed("c-typed-never-written", 0, TypeSelection::Except(&[]))
            .expect("a missing stream reads empty")
            .is_empty(),
        "a stream that does not exist reads empty"
    );
}

/// THE BOUNDARY IS A QUERY (spec 101): the newest event of a type on a stream is answered by the
/// backend's own lookup - an index seek or a backward read that stops at the first match - never
/// by materializing the stream. Pinned here so every backend owes it: the answer is the NEWEST
/// match (not the first), of THAT type (not the newest event), on THAT stream (not another
/// stream's later match), and the counting double proves the lookup handed back no event and
/// issued no read at all.
fn last_position_answers_the_newest_boundary_without_reading_the_stream(store: &dyn EventStore) {
    let run = |t: &str| Event::new(t, b"{}".to_vec());
    store
        .append(
            "c-boundary",
            ExpectedRevision::NoStream,
            &[
                run("RunStarted"),
                run("Work"),
                run("Work"),
                run("RunStarted"),
                run("Work"),
            ],
        )
        .expect("the fixture run stream appends");
    // A sibling stream whose own boundary is recorded LATER and at a HIGHER revision.
    store
        .append(
            "c-boundary-sibling",
            ExpectedRevision::NoStream,
            &[
                run("Work"),
                run("Work"),
                run("Work"),
                run("Work"),
                run("Work"),
                run("RunStarted"),
            ],
        )
        .expect("the sibling stream appends");

    let counted = crate::event_fixtures::ReadCountingStore::new(store);
    let lookup = |stream: &str, t: &str| {
        counted
            .last_position(stream, t)
            .unwrap_or_else(|e| panic!("the boundary lookup on {stream:?} must succeed: {e}"))
    };
    assert_eq!(
        lookup("c-boundary", "RunStarted"),
        Some(3),
        "the boundary is the revision of the NEWEST RunStarted on the stream"
    );
    assert_eq!(lookup("c-boundary-sibling", "RunStarted"), Some(5));
    assert_eq!(
        lookup("c-boundary", "Work"),
        Some(4),
        "any type answers its own newest revision"
    );
    assert_eq!(
        lookup("c-boundary", "Absent"),
        None,
        "a type the stream never recorded has no boundary"
    );
    assert_eq!(
        lookup("c-boundary-never-written", "RunStarted"),
        None,
        "a stream that does not exist has no boundary"
    );
    assert_eq!(
        counted.materialized(),
        0,
        "the lookup hands back no event: {:?}",
        counted.reads()
    );
    let lookups_only = counted
        .reads()
        .iter()
        .all(|r| matches!(r, crate::event_fixtures::CountedRead::LastPosition { .. }));
    assert!(
        lookups_only && counted.reads().len() == 5,
        "the lookup issues no stream or $all read, so no forward read from 0 ever happens: {:?}",
        counted.reads()
    );
}

/// THE HONESTY OBLIGATION, and the reason it is pinned HERE rather than in one
/// adapter's tests: whichever backend is wired, a caller must be able to fold what it
/// appended at the positions the log actually holds it at. The shared append-and-fold
/// authority stamps every event it folds from this report, and the graph's applied
/// ledger is keyed BY position, so one invented position marks a location applied
/// forever and silently swallows the genuine event recorded there.
///
/// Three things are checked, and the middle one is the one that makes the promise
/// FALSIFIABLE rather than decorative: every reported position is read back and the
/// event found there must be the event the slot names. A suite that only checked
/// counts and ordering would pass a backend that invented positions by arithmetic -
/// which is exactly what a backend whose `$all` position is a byte offset would have
/// to do, since such positions are strictly increasing but never consecutive.
fn append_reports_every_event_at_the_position_the_store_holds_it(store: &dyn EventStore) {
    let batch: Vec<Event> = (0..4)
        .map(|i| Event::new(format!("H{i}"), vec![i as u8]))
        .collect();
    let appended = store
        .append("c-honest", ExpectedRevision::NoStream, &batch)
        .expect("the append must succeed");

    assert_eq!(
        appended.handed(),
        batch.len(),
        "the report must carry exactly one slot per event handed in, in input order"
    );

    let reported = crate::event_fixtures::placed_positions(&appended);
    let mut strictly_increasing = reported.clone();
    strictly_increasing.sort_unstable();
    strictly_increasing.dedup();
    assert_eq!(
        reported, strictly_increasing,
        "reported positions must be distinct and strictly increasing within one append, got {reported:?}"
    );

    // The falsifying check: ask the store what it actually holds at each reported
    // position. A position the store did not issue for THAT event fails here.
    let held = store
        .read_all(0, Direction::Forward, &Filter::default())
        .expect("read_all must succeed");
    for (i, position) in appended.placed() {
        let at = held.iter().find(|e| e.position == position);
        let at = at.unwrap_or_else(|| {
            panic!(
                "the store reported event {i} at position {position}, but holds no event there \
                 (positions must be the store's answer, never arithmetic the adapter invented)"
            )
        });
        assert_eq!(
            at.type_, batch[i].type_,
            "the store reported event {i} ({:?}) at position {position}, but holds {:?} there",
            batch[i].type_, at.type_
        );
    }
}

/// THE SINGLE-EVENT QUESTION, which is a DIFFERENT question and belongs beside the batch
/// obligation rather than in one adapter's tests. Most of what this codebase records is
/// one event: a progress report, an emitted decision, a spawn result, a run boundary. Each
/// of those seams asks its report [`super::Appended::one`] and has no second answer
/// available - it cannot fold, cite, or print a position the store never issued - so
/// whichever backend is wired, that question must be answerable, and its answer must be a
/// position the log actually holds THAT event at.
///
/// The batch check above cannot stand in for this. A report can satisfy every batch
/// property - one slot per handed event, distinct and increasing positions, each readable
/// back - and still come from an adapter whose one-event path answers with a differently
/// shaped report; `one` refuses a report that does not answer exactly one event, so such
/// an adapter fails every single-event seam in the binary at runtime while passing every
/// check that existed before this one. The falsifying half is the same read-back the batch
/// obligation uses: the position is looked up in what the store HOLDS, so an adapter that
/// answers a one-event append with a position it did not issue fails here.
fn append_of_one_event_answers_the_position_the_store_holds_it(store: &dyn EventStore) {
    let mut event = Event::new("H-one", vec![7]);
    event.id = store.new_id();
    let appended = store
        .append(
            "c-one",
            ExpectedRevision::NoStream,
            std::slice::from_ref(&event),
        )
        .expect("the append must succeed");

    assert_eq!(
        appended.handed(),
        1,
        "one event handed in, exactly one slot reported"
    );
    let position = appended
        .one("the one event of the contract suite")
        .expect("a store that wrote the event must be able to say where it wrote it");

    let held = store
        .read_stream("c-one", 0, Direction::Forward)
        .expect("read must succeed");
    let at = held
        .iter()
        .find(|e| e.position == position)
        .unwrap_or_else(|| {
            panic!(
                "the store answered a one-event append with position {position}, but holds no \
                 event there (the position must be the store's own answer, never arithmetic \
                 the adapter invented)"
            )
        });
    assert_eq!(
        at.id, event.id,
        "the store answered with position {position}, but holds {:?} there rather than the \
         event it was handed",
        at.id
    );
}

/// An append of no events writes nothing and says so: an empty report, and in
/// particular NO position. The absence has to be expressible, because "the store wrote
/// nothing" is a real answer a caller must be able to act on; an in-band sentinel
/// (position `0`) would be indistinguishable from a genuine first write.
fn append_of_no_events_reports_nothing(store: &dyn EventStore) {
    let appended = store
        .append("c-empty", ExpectedRevision::Any, &[])
        .expect("appending nothing is not an error");
    assert_eq!(
        appended.handed(),
        0,
        "no events handed in, no slots reported"
    );
    assert_eq!(appended.written(), 0, "an empty append writes nothing");
    assert_eq!(
        appended.last(),
        None,
        "an append that wrote nothing reports an absence, never a fabricated position"
    );
    assert!(
        store
            .read_stream("c-empty", 0, Direction::Forward)
            .expect("read must succeed")
            .is_empty(),
        "an empty append leaves the stream untouched"
    );
}

fn append_assigns_revisions(store: &dyn EventStore) {
    store
        .append(
            "c-rev",
            ExpectedRevision::Any,
            &[
                Event::new("A", b"1".to_vec()),
                Event::new("B", b"2".to_vec()),
            ],
        )
        .unwrap();
    let events = store.read_stream("c-rev", 0, Direction::Forward).unwrap();
    let types: Vec<&str> = events.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(types, ["A", "B"], "append must preserve order");
    let revs: Vec<i64> = events.iter().map(|e| e.revision).collect();
    assert_eq!(revs, [0, 1], "append must assign per-stream revisions 0,1");
    assert!(
        events.iter().all(|e| e.stream == "c-rev"),
        "the store must stamp the stream on each returned event"
    );
}

fn optimistic_concurrency_reports_actual(store: &dyn EventStore) {
    store
        .append(
            "c-oc",
            ExpectedRevision::NoStream,
            &[Event::new("X", b"x".to_vec())],
        )
        .unwrap();
    let err = store.append(
        "c-oc",
        ExpectedRevision::NoStream,
        &[Event::new("Y", b"y".to_vec())],
    );
    match err {
        Err(Error::Conflict { actual, .. }) => {
            assert_eq!(
                actual, 0,
                "one event written => the stream's actual last revision is 0"
            )
        }
        other => panic!("expected a conflict carrying the actual revision, got {other:?}"),
    }
}

fn meta_and_valid_from_round_trip(store: &dyn EventStore) {
    let vf = UNIX_EPOCH + Duration::from_secs(1_000_000); // a time in the past
    let event = Event::new("M", b"m".to_vec())
        .with_meta("actor", "agent-7")
        .with_valid_from(vf);
    store
        .append("c-meta", ExpectedRevision::Any, &[event])
        .unwrap();
    let got = store.read_stream("c-meta", 0, Direction::Forward).unwrap();
    let got = &got[0];
    assert_eq!(
        got.meta.get("actor").map(String::as_str),
        Some("agent-7"),
        "meta (actor) must round-trip"
    );
    let secs = got
        .valid_from
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    assert_eq!(
        secs, 1_000_000,
        "caller-supplied valid_from must round-trip"
    );
    assert!(
        got.recorded_at > vf,
        "recorded_at must be store-stamped at ingest, not the caller's valid_from"
    );
}

/// A new event has neither an id nor a time. The store gives each its own id, and it became true as it
/// was appended, by the time the report says; an id an event does have is kept.
fn an_event_with_no_id_and_no_time_gets_both_as_it_is_appended(store: &dyn EventStore) {
    let [one, other, mut named] = [(); 3].map(|()| Event::new("N", b"{}".to_vec()));
    named.id = store.new_id();
    let before = SystemTime::now();
    let given = [one, other, named.clone()];
    let appended = store
        .append("c-new", ExpectedRevision::Any, &given)
        .unwrap();
    let at = appended.at().expect("the store says when it appended");
    assert!(before <= at && at <= SystemTime::now(), "{at:?}");

    let held = store.read_stream("c-new", 0, Direction::Forward).unwrap();
    let ids: HashSet<&str> = held.iter().map(|event| event.id.as_str()).collect();
    assert!(ids.len() == 3 && !ids.contains(""), "{ids:?}");
    assert_eq!(held[2].id, named.id);
    for event in &held {
        assert_eq!(event.valid_from, at, "{}", event.id);
    }
}

fn subscription_replays_then_goes_live(store: &dyn EventStore) {
    replays_then_goes_live(
        store,
        "c-sub",
        |s| s.subscribe_all(0, &Filter::default()),
        "the subscription must replay existing events",
        "subscribe_all must deliver live events",
    );
}

fn stream_subscription_replays_then_goes_live(store: &dyn EventStore) {
    replays_then_goes_live(
        store,
        "c-sub-s",
        |s| s.subscribe_stream("c-sub-s", 0),
        "the stream subscription must replay existing events",
        "subscribe_stream must deliver live events",
    );
}

/// A subscription opened by `subscribe` after one event is on `stream` replays that event
/// (`replays`), then delivers an event appended afterwards (`goes_live`).
fn replays_then_goes_live(
    store: &dyn EventStore,
    stream: &str,
    subscribe: impl Fn(&dyn EventStore) -> Result<super::Subscription, Error>,
    replays: &str,
    goes_live: &str,
) {
    store
        .append(
            stream,
            ExpectedRevision::Any,
            &[Event::new("PRE", b"p".to_vec())],
        )
        .unwrap();
    let sub = subscribe(store).unwrap();
    assert!(
        sub.recv_timeout(Duration::from_secs(5)).is_some(),
        "{replays}"
    );
    store
        .append(
            stream,
            ExpectedRevision::Any,
            &[Event::new("LIVE", b"l".to_vec())],
        )
        .unwrap();
    drain_until(&sub, "LIVE", goes_live);
}

/// A backward stream read returns the same set as a forward read, reversed -
/// `from` is an inclusive lower bound on revision and direction only flips order.
fn backward_stream_read_reverses_set(store: &dyn EventStore) {
    store
        .append(
            "c-back",
            ExpectedRevision::Any,
            &[
                Event::new("E0", b"0".to_vec()),
                Event::new("E1", b"1".to_vec()),
                Event::new("E2", b"2".to_vec()),
                Event::new("E3", b"3".to_vec()),
            ],
        )
        .unwrap();

    let fwd = store.read_stream("c-back", 0, Direction::Forward).unwrap();
    let fwd_types: Vec<&str> = fwd.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        fwd_types,
        ["E0", "E1", "E2", "E3"],
        "forward read must be in ascending revision order"
    );

    let back = store.read_stream("c-back", 0, Direction::Backward).unwrap();
    let back_types: Vec<&str> = back.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        back_types,
        ["E3", "E2", "E1", "E0"],
        "backward read from 0 must return the whole stream in reverse order"
    );
    let back_revs: Vec<i64> = back.iter().map(|e| e.revision).collect();
    assert_eq!(
        back_revs,
        [3, 2, 1, 0],
        "backward read must carry descending revisions, not discard them"
    );

    // A backward read honors a nonzero, mid-stream `from` as an inclusive lower
    // bound: it returns {revision >= from}, reversed - not the whole stream.
    let back_mid = store.read_stream("c-back", 2, Direction::Backward).unwrap();
    let back_mid_types: Vec<&str> = back_mid.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        back_mid_types,
        ["E3", "E2"],
        "backward read from a mid-stream revision must honor `from`, not read from the end"
    );
}

/// A forward stream read from a nonzero `from` includes the boundary event:
/// `from` is an *inclusive* lower bound on revision.
fn forward_stream_read_honors_nonzero_from(store: &dyn EventStore) {
    store
        .append(
            "c-from",
            ExpectedRevision::Any,
            &[
                Event::new("F0", b"0".to_vec()),
                Event::new("F1", b"1".to_vec()),
                Event::new("F2", b"2".to_vec()),
            ],
        )
        .unwrap();

    let from_mid = store.read_stream("c-from", 1, Direction::Forward).unwrap();
    let types: Vec<&str> = from_mid.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        types,
        ["F1", "F2"],
        "a forward read from revision 1 must include revision 1 (inclusive) and what follows"
    );
    assert_eq!(
        from_mid.first().map(|e| e.revision),
        Some(1),
        "the boundary event (revision == from) must be present"
    );
}

/// A backward `$all` read returns the same filtered set as a forward read,
/// reversed.
fn backward_all_read_reverses_set(store: &dyn EventStore) {
    let filter = Filter {
        stream_prefix: Some("c-aback-".to_string()),
    };
    for (i, ty) in ["G0", "G1", "G2"].iter().enumerate() {
        store
            .append(
                &format!("c-aback-{i}"),
                ExpectedRevision::Any,
                &[Event::new(*ty, vec![i as u8])],
            )
            .unwrap();
    }

    let fwd = store.read_all(0, Direction::Forward, &filter).unwrap();
    let fwd_types: Vec<&str> = fwd.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        fwd_types,
        ["G0", "G1", "G2"],
        "forward $all read must be in ascending position order"
    );

    let back = store.read_all(0, Direction::Backward, &filter).unwrap();
    let back_types: Vec<&str> = back.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        back_types,
        ["G2", "G1", "G0"],
        "backward $all read must return the same set as forward, reversed"
    );
}

/// A `$all` position returned from a read round-trips: feeding it back into
/// `read_all` and `subscribe_all` (both **exclusive** on `from`) yields exactly
/// the events after it, identically across read and subscription.
fn all_position_round_trips_into_read_and_subscribe(store: &dyn EventStore) {
    let filter = Filter {
        stream_prefix: Some("c-rt-".to_string()),
    };
    // Four events across four streams so they share the global $all order.
    for (i, ty) in ["P0", "P1", "P2", "P3"].iter().enumerate() {
        store
            .append(
                &format!("c-rt-{i}"),
                ExpectedRevision::Any,
                &[Event::new(*ty, vec![i as u8])],
            )
            .unwrap();
    }

    let all = store.read_all(0, Direction::Forward, &filter).unwrap();
    let all_types: Vec<&str> = all.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        all_types,
        ["P0", "P1", "P2", "P3"],
        "the four round-trip events must read back in order"
    );

    // Take the position of the second event (P1) as a resume checkpoint. The
    // value is opaque and backend-assigned; we only ever feed it back to the
    // same store, so SQLite's 1-based positions and KurrentDB's commit
    // positions both work.
    let checkpoint = all[1].position;

    // read_all from the checkpoint is exclusive: it must yield exactly the
    // events after P1, i.e. P2 and P3 (never re-deliver P1, never drop P2).
    let resumed = store
        .read_all(checkpoint, Direction::Forward, &filter)
        .unwrap();
    let resumed_types: Vec<&str> = resumed.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        resumed_types,
        ["P2", "P3"],
        "read_all from a returned position is exclusive: it must resume strictly after that event"
    );

    // subscribe_all from the same checkpoint must replay the identical set, so a
    // read and a catch-up subscription from one position never diverge at the
    // boundary.
    let sub = store.subscribe_all(checkpoint, &filter).unwrap();
    let replayed = collect_replay(&sub, 2);
    assert_eq!(
        replayed,
        ["P2", "P3"],
        "subscribe_all from a returned position must replay the same set as read_all (exclusive boundary)"
    );

    // The resumed subscription is live: a new matching event arrives.
    store
        .append(
            "c-rt-4",
            ExpectedRevision::Any,
            &[Event::new("P4", b"4".to_vec())],
        )
        .unwrap();
    drain_until(
        &sub,
        "P4",
        "a position-resumed subscription must still go live",
    );
}

/// THE PAGE (spec 124): `read_all_page` reads forward from `from` (exclusive) `max` of the
/// filter's events, or every one there is when fewer are, a batch append's events included: a
/// bound that falls inside a batch append ends the page at its `max`-th event, and a page resumed
/// from one of the batch's events starts at the next. Over a batch append, pages, each resumed
/// from the last one's final position, hand back the forward read exactly, in order and once
/// each, whatever the bound.
fn a_page_reads_up_to_max_events_past_from_and_pages_resume_without_a_gap(store: &dyn EventStore) {
    use crate::test_support::{ev, types_of};
    let filter = Filter {
        stream_prefix: Some("c-page-".to_string()),
    };
    for (stream, events) in [
        ("c-page-0", vec![ev("Q0", "{}")]),
        ("c-page-1", vec![ev("Q1", "{}")]),
        // An event outside the filter's slice, between two inside it.
        ("c-pagex", vec![ev("X", "{}")]),
        ("c-page-2", vec![ev("Q2", "{}")]),
        (
            "c-page-batch",
            vec![ev("Q3", "{}"), ev("Q4", "{}"), ev("Q5", "{}")],
        ),
        ("c-page-3", vec![ev("Q6", "{}")]),
    ] {
        store
            .append(stream, ExpectedRevision::Any, &events)
            .expect("the page fixture appends");
    }

    let all = store.read_all(0, Direction::Forward, &filter).unwrap();
    assert_eq!(
        types_of(&all),
        ["Q0", "Q1", "Q2", "Q3", "Q4", "Q5", "Q6"],
        "the forward read of the slice"
    );
    let page = |from, max| {
        store
            .read_all_page(from, &filter, max)
            .unwrap_or_else(|e| panic!("the page from {from} bounded at {max} must read: {e}"))
    };
    for (from, max, expected, why) in [
        (
            0,
            2,
            &["Q0", "Q1"][..],
            "a page from the log's start holds the first `max` events of the slice",
        ),
        (
            all[0].position,
            2,
            &["Q1", "Q2"][..],
            "a page's `from` is exclusive and an event outside the slice is never handed back",
        ),
        (0, 0, &[][..], "a page bounded at 0 reads nothing"),
        (
            all[2].position,
            2,
            &["Q3", "Q4"][..],
            "a page whose bound falls inside a batch append ends at its `max`-th event",
        ),
        (
            all[2].position,
            3,
            &["Q3", "Q4", "Q5"][..],
            "a page whose bound reaches a batch append's last event ends at it",
        ),
        (
            all[3].position,
            1,
            &["Q4"][..],
            "a page resumed from a batch append's event starts at the next one",
        ),
        (
            all[6].position,
            2,
            &[][..],
            "a page from the slice's last event is empty",
        ),
    ] {
        assert_eq!(types_of(&page(from, max)), expected, "{why}");
    }
    for max in [1, 2, 4] {
        let mut resumed = Vec::new();
        let mut from = 0;
        loop {
            let next = page(from, max);
            let Some(last) = next.last() else { break };
            from = last.position;
            resumed.extend(next);
        }
        assert_eq!(
            types_of(&resumed),
            types_of(&all),
            "pages bounded at {max}, each resumed from the last one's final position, read the \
             slice exactly once each, in order"
        );
    }
}

/// THE HEAD (spec 124): `log_head` answers the highest position the log has issued, whatever the
/// stream: at or above the position of the newest append, and below the position of any append
/// after it. A backend may issue positions to records of its own (the server's system records),
/// so the head is held between the two appends rather than to one of them.
fn the_log_head_is_the_newest_position_issued_and_every_later_append_lands_above_it(
    store: &dyn EventStore,
) {
    use crate::test_support::ev;
    let append = |stream: &str, events: &[Event]| {
        store
            .append(stream, ExpectedRevision::Any, events)
            .expect("the head fixture appends")
            .last()
            .expect("an append that wrote events reports where")
    };
    let mut newest = append("c-head", &[ev("HD0", "{}"), ev("HD1", "{}")]);
    for stream in ["c-head-sibling", "c-head"] {
        let head = store
            .log_head()
            .expect("the head read must succeed")
            .expect("a log holding events has a head");
        let later = append(stream, &[ev("HD2", "{}")]);
        assert!(
            (newest..later).contains(&head),
            "the head ({head}) is at or above the newest append ({newest}) and below the next \
             one ({later}), whatever its stream"
        );
        newest = later;
    }
}

/// `ExpectedRevision::Exact` is the everyday optimistic-concurrency guard (append
/// iff the stream is at the revision I last saw). A matching expectation must
/// succeed and advance the stream; a stale one must conflict and report the
/// stream's actual current revision - the same authoritative value `NoStream`
/// conflicts carry. KurrentDB enforces this server-side via `StreamRevision`; the
/// SQLite proxy must agree.
fn exact_revision_concurrency_round_trips(store: &dyn EventStore) {
    store
        .append(
            "c-exact",
            ExpectedRevision::NoStream,
            &[
                Event::new("V0", b"0".to_vec()),
                Event::new("V1", b"1".to_vec()),
            ],
        )
        .unwrap();

    // The stream is at revision 1; appending under `Exact(1)` must succeed.
    store
        .append(
            "c-exact",
            ExpectedRevision::Exact(1),
            &[Event::new("V2", b"2".to_vec())],
        )
        .expect("Exact matching the stream's current revision must succeed");
    let after = store.read_stream("c-exact", 0, Direction::Forward).unwrap();
    let types: Vec<&str> = after.iter().map(|e| e.type_.as_str()).collect();
    assert_eq!(
        types,
        ["V0", "V1", "V2"],
        "a matching Exact append must advance the stream by exactly the new events"
    );

    // The stream is now at revision 2; a stale `Exact(1)` must conflict and
    // report the actual current revision (2), never silently append.
    match store.append(
        "c-exact",
        ExpectedRevision::Exact(1),
        &[Event::new("V3", b"3".to_vec())],
    ) {
        Err(Error::Conflict { actual, .. }) => assert_eq!(
            actual, 2,
            "a stale Exact expectation must report the stream's actual current revision"
        ),
        other => panic!("expected a conflict carrying the actual revision, got {other:?}"),
    }
    // And the rejected append must not have leaked into the stream.
    let unchanged = store.read_stream("c-exact", 0, Direction::Forward).unwrap();
    assert_eq!(
        unchanged.len(),
        3,
        "a conflicting Exact append must be fully rejected, writing nothing"
    );
}

/// Spec 71 - APPEND REFUSES DISORDER, the concurrency face this criterion owns. Many
/// writers race the SAME stream under the SAME stale `ExpectedRevision::Exact`: they
/// must serialize through the append's own transaction (never interleave into a raw
/// `UNIQUE(stream, revision)` collision), exactly one may win, and every loser's
/// stale expectation surfaces through the SAME named `Error::Conflict` every other
/// stale expectation produces - never an unnamed backend error carrying the store's
/// raw constraint text. A correct append afterward, at the revision the winner
/// actually left the stream at, is untouched by any of it.
fn append_races_one_stream_serialize_to_the_named_conflict(store: &dyn EventStore) {
    let stream = "c-race-order";
    store
        .append(
            stream,
            ExpectedRevision::NoStream,
            &[Event::new("Seed", b"0".to_vec())],
        )
        .expect("the seed append must succeed");

    const RACERS: usize = 16;
    let outcomes: Vec<Result<super::Appended, Error>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..RACERS)
            .map(|i| {
                scope.spawn(move || {
                    store.append(
                        stream,
                        // Every racer shares the SAME (now stale-the-instant-one-lands)
                        // expectation, so at most one can win.
                        ExpectedRevision::Exact(0),
                        &[Event::new("R", vec![i as u8])],
                    )
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let wins = outcomes.iter().filter(|o| o.is_ok()).count();
    assert_eq!(
        wins, 1,
        "exactly one racer sharing one stale expectation may win the append"
    );
    for outcome in &outcomes {
        if let Err(e) = outcome {
            assert!(
                matches!(e, Error::Conflict { .. }),
                "a losing racer must surface the named optimistic-concurrency error, \
                 never an unnamed one: {e}"
            );
            let message = e.to_string();
            assert!(
                !message.to_uppercase().contains("UNIQUE"),
                "a losing racer must never see the bare UNIQUE(stream, revision) failure \
                 leak through as its reported error: {message}"
            );
        }
    }

    // A correct append, at the revision the race actually left the stream on, is
    // untouched by any of it.
    store
        .append(
            stream,
            ExpectedRevision::Exact(1),
            &[Event::new("Next", b"n".to_vec())],
        )
        .expect("a correct append at the stream's true current revision proceeds normally");
    let all = store.read_stream(stream, 0, Direction::Forward).unwrap();
    assert_eq!(
        all.len(),
        3,
        "the seed, the one race winner, and the follow-up append - nothing more, nothing lost"
    );
}

/// A stream catch-up subscription resumed FROM a nonzero revision replays only
/// that revision onward (the stream-scope boundary is inclusive), never the
/// earlier events - the checkpoint-resume shape a projection relies on. This is
/// the stream-scoped analogue of the `$all` position round-trip, and the one that
/// most stresses KurrentDB's exclusive-subscribe-then-anchor-back normalization.
fn stream_subscription_from_nonzero_revision_skips_earlier(store: &dyn EventStore) {
    store
        .append(
            "c-sub-from",
            ExpectedRevision::Any,
            &[
                Event::new("R0", b"0".to_vec()),
                Event::new("R1", b"1".to_vec()),
                Event::new("R2", b"2".to_vec()),
            ],
        )
        .unwrap();

    // Resume from revision 1: the replay must begin at R1 (inclusive), never R0.
    let sub = store.subscribe_stream("c-sub-from", 1).unwrap();
    let replayed = collect_replay(&sub, 2);
    assert_eq!(
        replayed,
        ["R1", "R2"],
        "subscribe_stream from a nonzero revision must replay that revision onward (inclusive), skipping earlier events"
    );

    // It is still live: a newly appended event arrives after the replay.
    store
        .append(
            "c-sub-from",
            ExpectedRevision::Any,
            &[Event::new("R3", b"3".to_vec())],
        )
        .unwrap();
    drain_until(
        &sub,
        "R3",
        "a revision-resumed stream subscription must still go live",
    );
}

/// Reading a stream that was never appended to is a well-defined empty result -
/// `Ok(vec![])`, not an error - in every direction, and likewise for a stream
/// catch-up subscription over it (which simply has nothing to replay yet, then
/// goes live once the stream is created). KurrentDB signals a missing stream with
/// a `ResourceNotFound` error where SQLite just finds no rows; the adapters must
/// normalize both to the same empty result so callers never special-case "does
/// this stream exist yet".
fn nonexistent_stream_reads_empty(store: &dyn EventStore) {
    let forward = store
        .read_stream("c-absent", 0, Direction::Forward)
        .expect("reading a nonexistent stream must be Ok, not an error");
    assert!(
        forward.is_empty(),
        "a nonexistent stream must read back as an empty set, got {forward:?}"
    );
    let backward = store
        .read_stream("c-absent", 0, Direction::Backward)
        .expect("reading a nonexistent stream backward must be Ok, not an error");
    assert!(
        backward.is_empty(),
        "a nonexistent stream must read back empty in both directions"
    );

    // A catch-up subscription over a not-yet-existing stream is valid: it has
    // nothing to replay, then goes live when the stream is first written.
    let sub = store.subscribe_stream("c-absent", 0).unwrap();
    assert!(
        sub.try_recv().is_none(),
        "a subscription over a nonexistent stream must have nothing to replay"
    );
    store
        .append(
            "c-absent",
            ExpectedRevision::NoStream,
            &[Event::new("BORN", b"b".to_vec())],
        )
        .unwrap();
    drain_until(
        &sub,
        "BORN",
        "a subscription opened before a stream exists must deliver its first event once created",
    );
}

/// Concurrent appends to DIFFERENT streams must all succeed (no cross-stream
/// contention - the optimistic-concurrency guard is per-stream) and each must be
/// stamped a DISTINCT global `$all` position, so the global order stays a total
/// order with no collisions under concurrency. This is what lets a single catch-up
/// subscription over `$all` interleave independent streams without ever losing or
/// double-counting an event. KurrentDB's `$all` commit positions are globally
/// unique by construction; the SQLite proxy gets the same from its
/// `AUTOINCREMENT` position under the serializing write lock.
fn concurrent_appends_to_distinct_streams_get_distinct_positions(store: &dyn EventStore) {
    const N: usize = 8;
    let filter = Filter {
        stream_prefix: Some("c-conc-".to_string()),
    };

    // Fan out N appends, one per distinct stream, from N threads at once. The
    // store is Send + Sync, so a scoped borrow lets the threads share it without
    // 'static bounds.
    let positions: Vec<u64> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..N)
            .map(|i| {
                scope.spawn(move || {
                    store
                        .append(
                            &format!("c-conc-{i}"),
                            ExpectedRevision::NoStream,
                            &[Event::new("C", vec![i as u8])],
                        )
                        .expect("concurrent appends to distinct streams must all succeed")
                        .one("a concurrent one-event append")
                        .expect("a one-event append reports the position it wrote")
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    // Every returned last-write position is distinct: no two independent appends
    // collided on the global order.
    let unique: HashSet<u64> = positions.iter().copied().collect();
    assert_eq!(
        unique.len(),
        N,
        "concurrent appends to distinct streams must each get a distinct global position, got {positions:?}"
    );

    // All N events are visible on a single `$all` read, in strictly increasing
    // position order with no gaps in membership (each stream contributed exactly
    // one) - the property a $all subscription depends on to interleave streams.
    let all = store.read_all(0, Direction::Forward, &filter).unwrap();
    assert_eq!(
        all.len(),
        N,
        "all N concurrently-appended events must be visible on a single $all read"
    );
    let read_positions: Vec<u64> = crate::test_support::positions_of(&all);
    let mut sorted = read_positions.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        read_positions, sorted,
        "$all must return the concurrent events in strictly increasing, collision-free position order"
    );
    let streams: HashSet<&str> = all.iter().map(|e| e.stream.as_str()).collect();
    assert_eq!(
        streams.len(),
        N,
        "each of the N distinct streams must contribute exactly one event to $all"
    );
}

/// Collect the next `n` replayed event types from a subscription, failing if
/// they do not arrive in time.
fn collect_replay(sub: &super::Subscription, n: usize) -> Vec<String> {
    let mut got = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while got.len() < n {
        if let Some(e) = sub.recv_timeout(Duration::from_secs(1)) {
            got.push(e.type_);
        }
        assert!(
            Instant::now() < deadline,
            "subscription did not replay {n} events in time (got {got:?})"
        );
    }
    got
}

fn drain_until(sub: &super::Subscription, want_type: &str, msg: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(e) = sub.recv_timeout(Duration::from_secs(1)) {
            if e.type_ == want_type {
                return;
            }
        }
        assert!(Instant::now() < deadline, "{msg}");
    }
}

/// The suite's own falsifiability proof. A promise a contract suite cannot FAIL is not
/// a contract, and the honesty obligation is exactly the kind that decays into
/// decoration: it is easy to write checks that count slots and compare orderings and
/// pass a backend that invented every position. So the check is run here against a
/// store built to lie, and it must reject it.
#[cfg(test)]
mod falsifiability {
    use super::*;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::Appended;

    /// A store that appends honestly and then reports positions arithmetically - the
    /// shape an adapter falls into when it can only learn the LAST position and fills
    /// the rest in by counting backwards.
    struct Fabricator {
        inner: Store,
    }

    impl EventStore for Fabricator {
        fn append(
            &self,
            stream: &str,
            expected: ExpectedRevision,
            events: &[Event],
        ) -> Result<Appended, Error> {
            let honest = self.inner.append(stream, expected, events)?;
            let Some(last) = honest.last() else {
                return Ok(honest);
            };
            // Every event but the last gets a made-up position derived from `last`.
            let n = honest.handed() as u64;
            Ok(Appended::all(
                (0..n).map(|i| last + 1 - n + i + 100).collect(),
            ))
        }
        crate::delegate_event_store_reads!();
    }

    #[test]
    fn the_honesty_check_rejects_a_store_that_invents_positions() {
        // Positive control first: the honest embedded store passes the very check the
        // liar must fail, so a failure below is the LIE being caught and not the check
        // rejecting everything.
        let honest = Store::open(":memory:").unwrap();
        append_reports_every_event_at_the_position_the_store_holds_it(&honest);

        let liar = Fabricator {
            inner: Store::open(":memory:").unwrap(),
        };
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            append_reports_every_event_at_the_position_the_store_holds_it(&liar)
        }));
        assert!(
            caught.is_err(),
            "a store reporting positions it did not issue must FAIL the interface's honesty check - \
             otherwise the promise is decoration and a caller can fold at a location the store \
             never gave"
        );
    }
}
