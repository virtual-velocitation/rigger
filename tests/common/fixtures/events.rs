//! Event fixtures.

use rigger::eventstore::{
    Appended, Direction, Error, Event, EventBatchSink, EventStore, ExpectedRevision, Filter,
    GroupHead, Position, Revision, Subscription, TypeSelection, META_GROUP,
};

/// The time a test of a rule that is given one reads as now.
pub fn now() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000)
}

/// An arbitrary but fixed instant `secs` after `SystemTime::UNIX_EPOCH`, for building events with
/// a CONTROLLED `recorded_at` or `valid_from` (fields a store stamps on ingest; a pure fold's test
/// sets them directly, never touching a real store).
pub fn at(secs: u64) -> std::time::SystemTime {
    std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs)
}

/// The words of the record `n`: 1,000 characters of common English words in sentences, drawn by a
/// pseudo-random walk of its own (xorshift), so that no two records say the same.
pub fn prose(n: u64) -> String {
    const WORDS: &str = "a about after again against all also an and another any are around as \
        ask at back be because been before being below best better between both build but by call \
        came can case change check close code come could count day did different do does done down \
        each early end enough even every fact far few file find first follow for form found from \
        full gave get give go good great had hand has have he held help here high him his hold how \
        however if in into is it its just keep kind know large last later leave left less let life \
        like line list little long look made make man many may mean might more most move much must \
        name near need never new next no not nothing now number of off often old on once one only \
        open or order other our out over own page part pass people place plan point put question \
        rather read reason record right run said same say second see seem sent set shall she short \
        should show side since small so some something state still such sure take tell test than \
        that the their them then there these they thing think this those though three through time \
        to together told too took turn two under until up upon us use very want was way we well \
        went were what when where whether which while who whole why will with within without word \
        work would write year yet you your";
    let words: Vec<&str> = WORDS.split_whitespace().collect();
    let mut state = (n + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let mut said = String::new();
    while said.len() < 1000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        said.push_str(words[state as usize % words.len()]);
        said.push_str(if (state >> 32).is_multiple_of(12) {
            ". "
        } else {
            " "
        });
    }
    said.truncate(1000);
    said
}

/// `event` as a store stamps one appended `secs` after the epoch: recorded then, and true from then.
pub fn dated(mut event: Event, secs: u64) -> Event {
    event.recorded_at = at(secs);
    event.with_valid_from(at(secs))
}

/// The `DecisionMade` payload of decision `d-{i:02}`, choosing `{i:02}`: one of the numbered
/// decisions a test of `rigger prime`'s ten-decision bound records.
pub fn numbered_decision(i: usize) -> serde_json::Value {
    serde_json::json!({
        "id": format!("d-{i:02}"),
        "summary": format!("chose {i:02}"),
        "governs": ["x.rs"],
    })
}

/// The line `rigger prime` lists [`numbered_decision`] `i` as.
pub fn numbered_decision_line(i: usize) -> String {
    format!("- d-{i:02}: chose {i:02}")
}

/// THE SUPERSEDING LOG (spec 145, rule (a)), oldest first, holding no `RunStarted`: obligations
/// `o-1` and `o-2`; `d-twice`, which `s-2` and then `s-1` supersede; `f-sup` and `l-sup`, a finding
/// and a lesson `s-f` and `s-l` supersede; `d-self`, whose later record's `supersedes` names its
/// own id; `d-list`, an empty-id decision and `d-gov`, which a list-valued `supersedes`, an empty
/// one and a decision whose string `governs` does not decode name; `d-anon`, which a decision with
/// an empty id names; `r-x`, superseded by `s-r` and recorded again directly after it; `d-owed`,
/// which the obligation `o-3` supersedes; and `d-kept`, which a later finding `f-says` and a later
/// lesson `l-says` name in their own `supersedes`. The sidecar's own test reads its labels and the
/// peer surfaces' periphery reads its lines.
pub fn superseding_log() -> Vec<Event> {
    use rigger::contextgraph::{TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING};
    use serde_json::json;
    vec![
        decision(json!({"id": "o-1", "summary": "s", "owed": owed()})),
        decision(json!({"id": "o-2", "summary": "s", "owed": owed()})),
        decision(json!({"id": "d-twice", "summary": "s"})),
        lens_finding("f-sup"),
        lesson(json!({"id": "l-sup", "summary": "s"})),
        decision(json!({"id": "d-self", "summary": "s"})),
        decision(json!({"id": "d-list", "summary": "s"})),
        decision(json!({"id": "", "summary": "s"})),
        decision(json!({"id": "d-owed", "summary": "s"})),
        decision(json!({"id": "d-gov", "summary": "s"})),
        decision(json!({"id": "d-anon", "summary": "s"})),
        decision(json!({"id": "s-2", "summary": "s", "supersedes": "d-twice"})),
        decision(json!({"id": "s-1", "summary": "s", "supersedes": "d-twice"})),
        decision(json!({"id": "s-f", "summary": "s", "supersedes": "f-sup"})),
        decision(json!({"id": "s-l", "summary": "s", "supersedes": "l-sup"})),
        decision(json!({"id": "d-self", "summary": "s", "supersedes": "d-self"})),
        decision(json!({"id": "s-list", "summary": "s", "supersedes": ["d-list"]})),
        decision(json!({"id": "s-blank", "summary": "s", "supersedes": ""})),
        decision(json!({"id": "s-gov", "summary": "s", "governs": "a.rs",
                        "supersedes": "d-gov"})),
        decision(json!({"id": "", "summary": "s", "supersedes": "d-anon"})),
        decision(json!({"id": "r-x", "summary": "s"})),
        decision(json!({"id": "s-r", "summary": "s", "supersedes": "r-x"})),
        decision(json!({"id": "r-x", "summary": "s"})),
        decision(json!({"id": "o-3", "summary": "s", "owed": owed(), "supersedes": "d-owed"})),
        decision(json!({"id": "d-kept", "summary": "s"})),
        ev_value(
            TYPE_REVIEW_FINDING,
            json!({"id": "f-says", "by": "lens", "summary": "s", "supersedes": "d-kept"}),
        ),
        ev_value(
            TYPE_LESSON_LEARNED,
            json!({"id": "l-says", "summary": "s", "supersedes": "d-kept"}),
        ),
    ]
}

/// THE EARLIER-RUN LOG (spec 145, rule (c)), oldest first: obligations `o-1` and `o-2`; decision
/// `d-early`, lesson `l-early` and findings `f-early` and `f-sup`; with `started`, run `r1`'s
/// [`run_started`]; then finding `f-run` and decision `s-f`, which supersedes `f-sup`. The
/// sidecar's own test reads its labels and the peer surfaces' periphery reads its lines.
pub fn earlier_run_log(started: bool) -> Vec<Event> {
    use serde_json::json;
    let mut log = vec![
        decision(json!({"id": "o-1", "summary": "s", "owed": owed()})),
        decision(json!({"id": "o-2", "summary": "s", "owed": owed()})),
        decision(json!({"id": "d-early", "summary": "s"})),
        lesson(json!({"id": "l-early", "summary": "s"})),
        lens_finding("f-early"),
        lens_finding("f-sup"),
    ];
    log.extend(started.then(|| run_started("r1", &[])));
    log.push(lens_finding("f-run"));
    log.push(decision(
        json!({"id": "s-f", "summary": "s", "supersedes": "f-sup"}),
    ));
    log
}

/// THE RESTATING LOG (spec 145, rule (b)), oldest first: decision `d-by-lesson`, lesson
/// `l-by-decision`, decisions `d-by-owed`, `d-gov`, `d-about`, an empty-id one and `d-both`, and
/// finding `f-x`; run `r1`'s [`run_started`]; then lesson `d-by-lesson`, decision
/// `l-by-decision`, obligation `d-by-owed`, a `d-gov` decision whose string `governs` does not
/// decode, lesson `l-about` whose `about` names `d-about`, a second empty-id decision, `s-both`,
/// which supersedes `d-both`, and `d-both` and `f-x` again. The sidecar's own test reads its
/// labels and the peer surfaces' periphery reads its lines.
pub fn restating_log() -> Vec<Event> {
    use serde_json::json;
    vec![
        decision(json!({"id": "d-by-lesson", "summary": "s"})),
        lesson(json!({"id": "l-by-decision", "summary": "s"})),
        decision(json!({"id": "d-by-owed", "summary": "s"})),
        decision(json!({"id": "d-gov", "summary": "s"})),
        decision(json!({"id": "d-about", "summary": "s"})),
        decision(json!({"id": "", "summary": "s"})),
        decision(json!({"id": "d-both", "summary": "s"})),
        lens_finding("f-x"),
        run_started("r1", &[]),
        lesson(json!({"id": "d-by-lesson", "summary": "s"})),
        decision(json!({"id": "l-by-decision", "summary": "s"})),
        decision(json!({"id": "d-by-owed", "summary": "s", "owed": owed()})),
        decision(json!({"id": "d-gov", "summary": "s", "governs": "a.rs"})),
        lesson(json!({"id": "l-about", "summary": "s", "about": ["d-about"]})),
        decision(json!({"id": "", "summary": "s"})),
        decision(json!({"id": "s-both", "summary": "s", "supersedes": "d-both"})),
        decision(json!({"id": "d-both", "summary": "s"})),
        lens_finding("f-x"),
    ]
}

/// THE RUN-BOUNDARY LOG (spec 145, the rank), oldest first: lesson `l-two` and decision `d-two`,
/// each naming a.rs and b.rs, and finding `f-old` on a.rs; run `r1`'s [`run_started`]; then
/// decision `d-one` on a.rs, decision `h-late` naming both files, and `s-late` on a.rs, which
/// supersedes `h-late`. The sidecar's own test reads its order and the peer surfaces' periphery
/// reads its lines.
pub fn run_boundary_log() -> Vec<Event> {
    use rigger::contextgraph::TYPE_REVIEW_FINDING;
    use serde_json::json;
    vec![
        lesson(json!({"id": "l-two", "summary": "s", "about": ["a.rs", "b.rs"]})),
        decision(json!({"id": "d-two", "summary": "s", "governs": ["a.rs", "b.rs"]})),
        ev_value(
            TYPE_REVIEW_FINDING,
            json!({"id": "f-old", "by": "lens", "summary": "s", "about": ["a.rs"]}),
        ),
        run_started("r1", &[]),
        decision(json!({"id": "d-one", "summary": "s", "governs": ["a.rs"]})),
        decision(json!({"id": "h-late", "summary": "s", "governs": ["a.rs", "b.rs"]})),
        decision(
            json!({"id": "s-late", "summary": "s", "governs": ["a.rs"], "supersedes": "h-late"}),
        ),
    ]
}

/// The well-shaped `owed` value an obligation of the spec-145 logs carries.
fn owed() -> serde_json::Value {
    serde_json::json!({"owner": "op", "reason": "r", "closes": "c"})
}

/// A `DecisionMade` carrying `body`.
pub fn decision(body: serde_json::Value) -> Event {
    ev_value(rigger::contextgraph::TYPE_DECISION_MADE, body)
}

/// A `LessonLearned` carrying `body`.
fn lesson(body: serde_json::Value) -> Event {
    ev_value(rigger::contextgraph::TYPE_LESSON_LEARNED, body)
}

/// Lens `lens`'s `ReviewFinding` `id`, summarized `s` and about no file.
pub fn lens_finding(id: &str) -> Event {
    ev_value(
        rigger::contextgraph::TYPE_REVIEW_FINDING,
        serde_json::json!({"id": id, "by": "lens", "summary": "s"}),
    )
}

/// An event of type `type_` whose payload is the UTF-8 bytes of `json`.
pub fn ev(type_: &str, json: &str) -> Event {
    Event::new(type_, json.as_bytes().to_vec())
}

/// An event of type `type_` carrying `payload` serialized.
pub fn ev_value(type_: &str, payload: serde_json::Value) -> Event {
    Event::new(type_, serde_json::to_vec(&payload).unwrap())
}

/// The record of `type_` that names `unit` and says no more.
pub fn of_unit(type_: &str, unit: &str) -> Event {
    ev_value(type_, serde_json::json!({"id": unit}))
}

/// The verdict of `gate` at its run's end.
pub fn verdict_at_the_end(gate: &str, pass: bool) -> Event {
    let key = rigger_domain::ledger::deferred_gate_verdict_key(gate);
    ev_value(
        rigger_domain::contextgraph::TYPE_GATE_VERDICT,
        serde_json::json!({"gate": gate, "pass": pass}),
    )
    .with_meta(rigger_domain::eventstore::META_REPLAY_KEY, key)
}

/// The `UnitStatus` of `unit` that says `status`.
pub fn unit_status(unit: &str, status: &str) -> Event {
    ev_value(
        rigger_domain::ledger::TYPE_UNIT_STATUS,
        serde_json::json!({"id": unit, "status": status}),
    )
}

/// The mark of a drive done with `unit` at `attempt` though its work did not merge, which names that
/// attempt in its replay key alone, as the conductor's does.
pub fn ended_unmerged(unit: &str, attempt: u32) -> Event {
    let key = format!("{unit}/ended-unmerged#{attempt}");
    unit_status(unit, "ended-unmerged").with_meta(rigger_domain::eventstore::META_REPLAY_KEY, key)
}

/// The metadata keys that say whose a record is: its run, its clone's path and host, and its
/// orchestrator.
pub const STAMPS: [&str; 4] = ["run_id", "clone", "host", "orchestrator"];

/// `event` saying `whose` under each of [`STAMPS`].
pub fn stamped(event: Event, whose: [&str; 4]) -> Event {
    let said = STAMPS.into_iter().zip(whose);
    said.fold(event, |event, (key, value)| event.with_meta(key, value))
}

/// Whose the run `run-b` of another clone is: `console` started it on another machine.
pub const OF_B: [&str; 4] = ["run-b", "/work/b", "host-b", "console"];

/// The start of the run `whose` names, saying it is theirs.
pub fn started(whose: [&str; 4]) -> Event {
    stamped(run_started(whose[0], &[whose[0]]), whose)
}

/// A `type_` record of the unit `u1` of the run `whose` names.
pub fn of_u1(type_: &str, whose: [&str; 4]) -> Event {
    stamped(ev(type_, r#"{"id":"u1"}"#), whose)
}

/// Payloads of a record that are no JSON object, the first an array the fold reads by position.
pub const NOT_OBJECTS: [&str; 4] = [r#"["d-1","an array"]"#, "null", "7", r#""d-1""#];

/// The emit guard's refusal of a `type_` whose payload is one of [`NOT_OBJECTS`].
pub fn not_an_object(type_: &str) -> String {
    format!("refusing to emit: {type_} payload: not a JSON object")
}

/// Append a `DecisionMade` of each of `payloads` to `store`'s `stream`, in order.
pub fn append_decisions<const N: usize>(
    store: &dyn EventStore,
    stream: &str,
    payloads: [serde_json::Value; N],
) {
    let decisions = payloads.map(|data| ev_value(rigger::contextgraph::TYPE_DECISION_MADE, data));
    let appended = store.append(stream, ExpectedRevision::Any, &decisions);
    appended.expect("the decisions land");
}

/// [`ev_value`] stamped at log position `pos`.
pub fn ev_at(pos: u64, type_: &str, payload: serde_json::Value) -> Event {
    let mut e = ev_value(type_, payload);
    e.position = pos;
    e
}

/// A live `RunHeld`'s action on a category the session retries by itself.
pub const RETRIES_BY_ITSELF: &str = "none, the run retries by itself";

/// THE REFUSAL ORACLE, its reading half: the type a refused append names and the text the
/// store says of it, or a panic naming what the append answered in its place.
pub fn refused<T: std::fmt::Debug>(answer: Result<T, Error>) -> (String, String) {
    match answer {
        Err(e @ Error::DerivedAppend { .. }) => {
            let said = e.to_string();
            let Error::DerivedAppend { type_ } = e else {
                unreachable!("matched above")
            };
            (type_, said)
        }
        other => panic!("a batch holding a derived event must be refused by name: {other:?}"),
    }
}

/// THE REFUSAL ORACLE, its expected half: what [`refused`] answers for a batch whose first
/// derived event is of `type_` - the type and the whole text the store says of it, spelled here
/// and never read from the error, so the two stay independent.
pub fn naming(type_: &str) -> (String, String) {
    (
        type_.to_string(),
        format!(
            "event store: append refused: {type_} is a derived event, which the code store \
             re-derives from the tree - no event of this batch was written"
        ),
    )
}

/// Each event's type, in the order given.
pub fn types_of(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.type_.as_str()).collect()
}

/// Each event's log position, in the order given.
pub fn positions_of(events: &[Event]) -> Vec<Position> {
    events.iter().map(|e| e.position).collect()
}

/// The positions `appended` placed its events at, in batch order.
pub fn placed_positions(appended: &Appended) -> Vec<u64> {
    appended.placed().map(|(_, at)| at).collect()
}

/// The head of a log holding `events` in order: the last one's position ([`positions_of`]), none
/// for no events.
pub fn head_of(events: &[Event]) -> Option<Position> {
    positions_of(events).last().copied()
}

/// How many of `events` are of type `type_`.
pub fn count_of_type(events: &[Event], type_: &str) -> usize {
    events.iter().filter(|e| e.type_ == type_).count()
}

/// The JSON payload of every event of type `type_` in `events`, in order.
pub fn payloads_of_type(events: &[Event], type_: &str) -> Vec<serde_json::Value> {
    events
        .iter()
        .filter(|e| e.type_ == type_)
        .map(|e| serde_json::from_slice(&e.data).unwrap())
        .collect()
}

/// The lessons `events` hold, each its words.
pub fn lessons_of(events: &[Event]) -> Vec<String> {
    payloads_of_type(events, rigger::contextgraph::TYPE_LESSON_LEARNED)
        .iter()
        .map(|lesson| lesson["summary"].as_str().unwrap().to_string())
        .collect()
}

/// The `(gate, pass)` of every `GateVerdict` in `events` that records a gate run, in order; a
/// settle record, the row whose `settled` list cites the passes a gate battery acted on, records
/// none.
pub fn gate_outcomes(events: &[Event]) -> Vec<(String, bool)> {
    payloads_of_type(events, rigger::contextgraph::TYPE_GATE_VERDICT)
        .iter()
        .filter(|verdict| verdict.get("settled").is_none())
        .map(|verdict| {
            (
                verdict["gate"].as_str().unwrap_or_default().to_string(),
                verdict["pass"].as_bool().unwrap_or_default(),
            )
        })
        .collect()
}

/// The summary of every lesson in `events` that records a stage failed in its wave, in order.
pub fn wave_lessons(events: &[Event]) -> Vec<String> {
    payloads_of_type(events, rigger::contextgraph::TYPE_LESSON_LEARNED)
        .iter()
        .filter_map(|lesson| lesson["summary"].as_str().map(str::to_string))
        .filter(|summary| summary.contains("failed in its wave"))
        .collect()
}

/// `events` stamped with 1-based log positions, as the store stamps them on append, so a
/// position-sensitive read (a cursor, `?since=`, a position-ordered fold) sees a realistic
/// monotonic stream.
pub fn positioned(mut events: Vec<Event>) -> Vec<Event> {
    for (i, e) in events.iter_mut().enumerate() {
        e.position = (i + 1) as u64;
    }
    events
}

/// The read, subscribe and boundary-lookup methods of an `EventStore` decorator that intercepts only
/// `append`, and whose the store is, each forwarded unchanged to the decorator's `inner` store - expanded inside that
/// decorator's `impl EventStore` block. `(untyped)` expands every one of them but the typed stream
/// read, for a decorator that intercepts that read; `(stream)` expands every one of them but the
/// typed stream read, the group lookup and the group read, for a decorator that also intercepts
/// `latest_in_group`, and `(group)` those two alone; `(rest)` expands every one of `(stream)`'s
/// but the stream read, for a decorator that intercepts `read_stream`; `(append)` expands the
/// append alone, forwarded the same way, for a decorator that intercepts reads instead; `(typed)`
/// expands the typed stream read alone, for a decorator that intercepts the boundary lookup ahead
/// of it; and `(record)` expands the record-id read and the read of the records of questions.
#[macro_export]
macro_rules! delegate_event_store_reads {
    (append) => {
        fn append(
            &self,
            stream: &str,
            expected: rigger::eventstore::ExpectedRevision,
            events: &[rigger::eventstore::Event],
        ) -> Result<rigger::eventstore::Appended, rigger::eventstore::Error> {
            self.inner.append(stream, expected, events)
        }
    };
    () => {
        $crate::delegate_event_store_reads!(untyped);
        $crate::delegate_event_store_reads!(typed);
    };
    (untyped) => {
        $crate::delegate_event_store_reads!(stream);
        $crate::delegate_event_store_reads!(group);
    };
    (group) => {
        fn latest_in_group(
            &self,
            stream: &str,
            group: &str,
        ) -> Result<Option<rigger::eventstore::GroupHead>, rigger::eventstore::Error> {
            self.inner.latest_in_group(stream, group)
        }
        fn read_group(
            &self,
            stream: &str,
            group: &str,
            after: rigger::eventstore::Position,
        ) -> Result<Vec<rigger::eventstore::Event>, rigger::eventstore::Error> {
            self.inner.read_group(stream, group, after)
        }
    };
    (record) => {
        fn read_by_record_id(
            &self,
            stream: &str,
            types: &[&str],
            id: &str,
        ) -> Result<Vec<rigger::eventstore::Event>, rigger::eventstore::Error> {
            self.inner.read_by_record_id(stream, types, id)
        }
        fn read_question_records(
            &self,
            stream: &str,
        ) -> Result<Vec<rigger::eventstore::Event>, rigger::eventstore::Error> {
            self.inner.read_question_records(stream)
        }
    };
    (typed) => {
        fn read_stream_typed(
            &self,
            stream: &str,
            from: rigger::eventstore::Revision,
            selection: rigger::eventstore::TypeSelection,
        ) -> Result<Vec<rigger::eventstore::Event>, rigger::eventstore::Error> {
            self.inner.read_stream_typed(stream, from, selection)
        }
    };
    (stream) => {
        fn read_stream(
            &self,
            stream: &str,
            from: rigger::eventstore::Revision,
            dir: rigger::eventstore::Direction,
        ) -> Result<Vec<rigger::eventstore::Event>, rigger::eventstore::Error> {
            self.inner.read_stream(stream, from, dir)
        }
        $crate::delegate_event_store_reads!(rest);
    };
    (rest) => {
        fn whose(&self) -> Option<&rigger::run::stamp::Stamp> {
            self.inner.whose()
        }
        fn new_id(&self) -> String {
            self.inner.new_id()
        }
        fn read_all(
            &self,
            from: rigger::eventstore::Position,
            dir: rigger::eventstore::Direction,
            filter: &rigger::eventstore::Filter,
        ) -> Result<Vec<rigger::eventstore::Event>, rigger::eventstore::Error> {
            self.inner.read_all(from, dir, filter)
        }
        fn read_all_page(
            &self,
            from: rigger::eventstore::Position,
            filter: &rigger::eventstore::Filter,
            max: usize,
        ) -> Result<Vec<rigger::eventstore::Event>, rigger::eventstore::Error> {
            self.inner.read_all_page(from, filter, max)
        }
        fn log_head(
            &self,
        ) -> Result<Option<rigger::eventstore::Position>, rigger::eventstore::Error> {
            self.inner.log_head()
        }
        fn subscribe_all(
            &self,
            from: rigger::eventstore::Position,
            filter: &rigger::eventstore::Filter,
        ) -> Result<rigger::eventstore::Subscription, rigger::eventstore::Error> {
            self.inner.subscribe_all(from, filter)
        }
        fn subscribe_stream(
            &self,
            stream: &str,
            from: rigger::eventstore::Revision,
        ) -> Result<rigger::eventstore::Subscription, rigger::eventstore::Error> {
            self.inner.subscribe_stream(stream, from)
        }
        fn last_position(
            &self,
            stream: &str,
            event_type: &str,
        ) -> Result<Option<rigger::eventstore::Revision>, rigger::eventstore::Error> {
            self.inner.last_position(stream, event_type)
        }
        $crate::delegate_event_store_reads!(record);
        fn read_stream_positions(
            &self,
            stream: &str,
            batch: usize,
            sink: &mut dyn FnMut(
                &[rigger::eventstore::Position],
            ) -> Result<(), rigger::eventstore::Error>,
        ) -> Result<(), rigger::eventstore::Error> {
            self.inner.read_stream_positions(stream, batch, sink)
        }
        fn read_stream_batched(
            &self,
            stream: &str,
            from: rigger::eventstore::Revision,
            batch: usize,
            sink: &mut rigger::eventstore::EventBatchSink,
        ) -> Result<(), rigger::eventstore::Error> {
            self.inner.read_stream_batched(stream, from, batch, sink)
        }
    };
}

/// An interface that ACCEPTS every append and reports writing nothing - the one answer every
/// single-event seam has to surface rather than absorb. It lives with the shared fixtures,
/// one definition for every crate whose seams append through the interface, so each seam's test
/// holds it to the SAME double instead of to a local one that could drift into a friendlier
/// shape.
///
/// Reads answer EMPTY rather than failing: a seam that reads before it appends (a
/// compare-and-append) must reach its append to be tested at all.
#[cfg(test)]
#[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // every consumer (spawn_store, run_store, progress_store, canary_store, mcpserver,
                                                                             // conductor) is store-gated, so this double is unused under core-only
pub struct SilentStore;

#[cfg(test)]
impl EventStore for SilentStore {
    fn append(
        &self,
        _stream: &str,
        _expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        Ok(Appended::from_placements(vec![None; events.len()]))
    }
    fn read_stream(
        &self,
        _stream: &str,
        _from: Revision,
        _dir: Direction,
    ) -> Result<Vec<Event>, Error> {
        Ok(Vec::new())
    }
    fn read_all(
        &self,
        _from: Position,
        _dir: Direction,
        _filter: &Filter,
    ) -> Result<Vec<Event>, Error> {
        Ok(Vec::new())
    }
    fn read_all_page(
        &self,
        _from: Position,
        _filter: &Filter,
        _max: usize,
    ) -> Result<Vec<Event>, Error> {
        Ok(Vec::new())
    }
    fn log_head(&self) -> Result<Option<Position>, Error> {
        Ok(None)
    }
    fn subscribe_all(&self, _from: Position, _filter: &Filter) -> Result<Subscription, Error> {
        Err(Error::Backend(
            "the silent double answers appends only".into(),
        ))
    }
    fn subscribe_stream(&self, _stream: &str, _from: Revision) -> Result<Subscription, Error> {
        Err(Error::Backend(
            "the silent double answers appends only".into(),
        ))
    }
    fn last_position(&self, _stream: &str, _event_type: &str) -> Result<Option<Revision>, Error> {
        Ok(None)
    }
    fn read_stream_typed(
        &self,
        _stream: &str,
        _from: Revision,
        _selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        Ok(Vec::new())
    }
    fn read_stream_positions(
        &self,
        _stream: &str,
        _batch: usize,
        _sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        Ok(())
    }
    fn read_stream_batched(
        &self,
        _stream: &str,
        _from: Revision,
        _batch: usize,
        _sink: &mut EventBatchSink,
    ) -> Result<(), Error> {
        Ok(())
    }
    fn latest_in_group(&self, _stream: &str, _group: &str) -> Result<Option<GroupHead>, Error> {
        Ok(None)
    }
    fn read_group(
        &self,
        _stream: &str,
        _group: &str,
        _after: Position,
    ) -> Result<Vec<Event>, Error> {
        Ok(Vec::new())
    }
    fn read_by_record_id(
        &self,
        _stream: &str,
        _types: &[&str],
        _id: &str,
    ) -> Result<Vec<Event>, Error> {
        Ok(Vec::new())
    }
    fn read_question_records(&self, _stream: &str) -> Result<Vec<Event>, Error> {
        Ok(Vec::new())
    }
    fn whose(&self) -> Option<&rigger::run::stamp::Stamp> {
        None
    }
    fn new_id(&self) -> String {
        "an-id".to_string()
    }
}

/// The interface methods a double REFUSES, each panicking with `$why` and what the caller tried -
/// expanded inside that double's `impl EventStore` block, naming the methods it does not answer.
macro_rules! refuse_event_store_calls {
    ($why:literal: $($method:ident),+ $(,)?) => {
        $(refuse_event_store_calls!(@ $why $method);)+
    };
    (@ $why:literal append) => {
        fn append(&self, _: &str, _: ExpectedRevision, _: &[Event]) -> Result<Appended, Error> {
            panic!(concat!($why, ": nothing appends"))
        }
    };
    (@ $why:literal read_stream) => {
        fn read_stream(&self, _: &str, _: Revision, _: Direction) -> Result<Vec<Event>, Error> {
            panic!(concat!($why, ": nothing reads the stream"))
        }
    };
    (@ $why:literal read_all) => {
        fn read_all(&self, _: Position, _: Direction, _: &Filter) -> Result<Vec<Event>, Error> {
            panic!(concat!($why, ": nothing reads the log"))
        }
    };
    (@ $why:literal read_all_page) => {
        fn read_all_page(&self, _: Position, _: &Filter, _: usize) -> Result<Vec<Event>, Error> {
            panic!(concat!($why, ": nothing reads a page of the log"))
        }
    };
    (@ $why:literal log_head) => {
        fn log_head(&self) -> Result<Option<Position>, Error> {
            panic!(concat!($why, ": nothing reads the log's head"))
        }
    };
    (@ $why:literal subscribe_all) => {
        fn subscribe_all(&self, _: Position, _: &Filter) -> Result<Subscription, Error> {
            panic!(concat!($why, ": nothing subscribes"))
        }
    };
    (@ $why:literal subscribe_stream) => {
        fn subscribe_stream(&self, _: &str, _: Revision) -> Result<Subscription, Error> {
            panic!(concat!($why, ": nothing subscribes"))
        }
    };
    (@ $why:literal last_position) => {
        fn last_position(&self, _: &str, _: &str) -> Result<Option<Revision>, Error> {
            panic!(concat!($why, ": nothing looks up a boundary"))
        }
    };
    (@ $why:literal read_stream_typed) => {
        fn read_stream_typed(
            &self,
            _: &str,
            _: Revision,
            _: TypeSelection,
        ) -> Result<Vec<Event>, Error> {
            panic!(concat!($why, ": nothing reads by type"))
        }
    };
    (@ $why:literal read_stream_positions) => {
        fn read_stream_positions(
            &self,
            _: &str,
            _: usize,
            _: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
        ) -> Result<(), Error> {
            panic!(concat!($why, ": nothing reads positions"))
        }
    };
    (@ $why:literal read_stream_batched) => {
        fn read_stream_batched(
            &self,
            _: &str,
            _: Revision,
            _: usize,
            _: &mut EventBatchSink,
        ) -> Result<(), Error> {
            panic!(concat!($why, ": nothing reads the stream in batches"))
        }
    };
    (@ $why:literal latest_in_group) => {
        fn latest_in_group(&self, _: &str, _: &str) -> Result<Option<GroupHead>, Error> {
            panic!(concat!($why, ": nothing looks up a group"))
        }
    };
    (@ $why:literal read_group) => {
        fn read_group(&self, _: &str, _: &str, _: Position) -> Result<Vec<Event>, Error> {
            panic!(concat!($why, ": nothing reads a group"))
        }
    };
    (@ $why:literal read_by_record_id) => {
        fn read_by_record_id(&self, _: &str, _: &[&str], _: &str) -> Result<Vec<Event>, Error> {
            panic!(concat!($why, ": nothing reads a record by id"))
        }
    };
    (@ $why:literal read_question_records) => {
        fn read_question_records(&self, _: &str) -> Result<Vec<Event>, Error> {
            panic!(concat!($why, ": nothing reads the records of questions"))
        }
    };
}

/// A store whose ONLY reachable interface method is the group lookup (spec 101): it answers every group
/// with one fixed answer - a newest member, no member, or a backend error - and records each
/// `(stream, group)` it was asked. Every other method panics, so a caller that reads the stream,
/// subscribes or appends where it should only have asked the lookup fails.
pub struct GroupLookupOnly {
    answer: Result<Option<GroupHead>, String>,
    asked: std::sync::Mutex<Vec<(String, String)>>,
}

impl GroupLookupOnly {
    /// A store answering every group with `answer`: `Ok` the newest member (or none), `Err` a
    /// backend error carrying that message.
    pub fn new(answer: Result<Option<GroupHead>, String>) -> Self {
        GroupLookupOnly {
            answer,
            asked: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Every `(stream, group)` the lookup was asked, in order.
    pub fn asked(&self) -> Vec<(String, String)> {
        self.asked.lock().unwrap().clone()
    }
}

impl EventStore for GroupLookupOnly {
    refuse_event_store_calls!(
        "only the group lookup is reachable":
        append,
        read_stream,
        read_all,
        read_all_page,
        log_head,
        subscribe_all,
        subscribe_stream,
        last_position,
        read_stream_typed,
        read_stream_positions,
        read_stream_batched,
        read_group,
        read_by_record_id,
        read_question_records,
    );
    fn whose(&self) -> Option<&rigger::run::stamp::Stamp> {
        None
    }
    fn new_id(&self) -> String {
        "an-id".to_string()
    }
    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        self.asked
            .lock()
            .unwrap()
            .push((stream.to_string(), group.to_string()));
        self.answer.clone().map_err(Error::Backend)
    }
}

/// A store whose run read fails from the moment `armed` is set, for a reader tested on the read
/// it could not make. The calls a run read makes, its look in its clone's group of starts among them,
/// reach `inner` until then, and an append always does; every other method panics.
pub struct ReadsFailWhenArmed<'a> {
    pub inner: &'a dyn EventStore,
    pub armed: &'a std::sync::atomic::AtomicBool,
}

impl ReadsFailWhenArmed<'_> {
    /// What a read answers: the failure once `armed` is set.
    fn read_allowed(&self) -> Result<(), Error> {
        match self.armed.load(std::sync::atomic::Ordering::SeqCst) {
            true => Err(Error::Backend("the run read failed".into())),
            false => Ok(()),
        }
    }
}

impl EventStore for ReadsFailWhenArmed<'_> {
    refuse_event_store_calls!(
        "only the run read and an append are reachable":
        read_stream,
        read_all,
        read_all_page,
        log_head,
        subscribe_all,
        subscribe_stream,
        read_stream_positions,
        read_stream_batched,
        read_by_record_id,
        read_question_records,
    );
    fn whose(&self) -> Option<&rigger::run::stamp::Stamp> {
        self.inner.whose()
    }
    fn new_id(&self) -> String {
        self.inner.new_id()
    }
    crate::delegate_event_store_reads!(append);
    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        self.read_allowed()?;
        self.inner.latest_in_group(stream, group)
    }
    fn read_group(&self, stream: &str, group: &str, after: Position) -> Result<Vec<Event>, Error> {
        self.read_allowed()?;
        self.inner.read_group(stream, group, after)
    }
    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        self.read_allowed()?;
        self.inner.last_position(stream, event_type)
    }
    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        self.read_allowed()?;
        self.inner.read_stream_typed(stream, from, selection)
    }
}

/// [`SilentStore`]'s answer over a real log: every read is `inner`'s, and every append is accepted and
/// reports writing nothing, for a seam that has to read records before it has anything to append.
pub struct SilentAppends<'a> {
    pub inner: &'a dyn EventStore,
}

impl EventStore for SilentAppends<'_> {
    fn append(
        &self,
        _stream: &str,
        _expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        Ok(Appended::from_placements(vec![None; events.len()]))
    }
    crate::delegate_event_store_reads!();
}

/// A read-only store over ONE hand-built stream, for a use case tested where no backend is in
/// reach: its events are stamped in the order given as the sqlite store stamps an append to an
/// empty log, per-stream revisions from 0 and log positions from 1, and only the boundary lookup,
/// the typed read, the group lookup and read, the page read, the log's head and the read of the records
/// of questions answer, as the interface words them. Every other method panics, and another stream holds nothing.
pub struct HandBuiltLog {
    stream: String,
    events: Vec<Event>,
}

impl HandBuiltLog {
    /// `stream` holding `events` in this order.
    pub fn new(stream: &str, mut events: Vec<Event>) -> Self {
        for (i, e) in events.iter_mut().enumerate() {
            e.stream = stream.to_string();
            e.position = (i + 1) as u64;
            e.revision = i as Revision;
        }
        HandBuiltLog {
            stream: stream.to_string(),
            events,
        }
    }

    /// A log of `events`, in this order, each on the stream and at the position it says already.
    pub fn placed(events: Vec<Event>) -> Self {
        HandBuiltLog {
            stream: String::new(),
            events,
        }
    }

    /// The events of `stream`: this log's own, or none for any other stream.
    fn of(&self, stream: &str) -> &[Event] {
        if stream == self.stream {
            &self.events
        } else {
            &[]
        }
    }
}

impl EventStore for HandBuiltLog {
    refuse_event_store_calls!(
        "only the boundary lookup, the typed, group, page and head reads and the read of question records are reachable":
        append,
        read_stream,
        read_all,
        subscribe_all,
        subscribe_stream,
        read_stream_positions,
        read_stream_batched,
        read_by_record_id,
    );
    fn whose(&self) -> Option<&rigger::run::stamp::Stamp> {
        None
    }
    fn new_id(&self) -> String {
        "an-id".to_string()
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
        let of_group = |e: &&Event| e.meta.get(META_GROUP).is_some_and(|of| of == group);
        let members = self.of(stream).iter().filter(of_group);
        Ok(members.filter(|e| e.position > after).cloned().collect())
    }
    fn read_all_page(
        &self,
        from: Position,
        filter: &Filter,
        max: usize,
    ) -> Result<Vec<Event>, Error> {
        // A page from 0 opens with the log's first event, which a server may hold at position 0.
        let past = (self.events.iter()).filter(|e| from == 0 || e.position > from);
        let named = past.filter(|e| filter.admits(&e.stream));
        Ok(named.take(max).cloned().collect())
    }
    fn log_head(&self) -> Result<Option<Position>, Error> {
        Ok(head_of(&self.events))
    }
    fn read_question_records(&self, stream: &str) -> Result<Vec<Event>, Error> {
        rigger_domain::questions::question_records_by_type(self, stream)
    }
    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        Ok(self
            .of(stream)
            .iter()
            .rev()
            .find(|e| e.type_ == event_type)
            .map(|e| e.revision))
    }
    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        Ok(self
            .of(stream)
            .iter()
            .filter(|e| e.revision >= from)
            .filter(|e| selection.admits(&e.type_))
            .cloned()
            .collect())
    }
}

/// An `EventStore` decorator that forwards every call to `inner` unchanged except `append`, which
/// refuses (a real `Backend` error, indistinguishable from a genuine backend fault) any batch
/// holding an event that carries a metadata VALUE containing `needle`. It matches metadata, never
/// the payload, because what tells one write from another often lives only there: a
/// `GateVerdict`'s pre-merge-vs-post-merge identity is its replay key (`gate:` vs
/// `postmerge-gate:`), and a derived index batch's file is its group and replay key.
pub struct FailAppendMetaContaining<'a> {
    pub inner: &'a dyn EventStore,
    pub needle: &'static str,
}

impl EventStore for FailAppendMetaContaining<'_> {
    fn append(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        if events
            .iter()
            .any(|e| e.meta.values().any(|v| v.contains(self.needle)))
        {
            return Err(Error::Backend(format!(
                "simulated store failure appending an event whose metadata contains {:?}",
                self.needle
            )));
        }
        self.inner.append(stream, expected, events)
    }
    crate::delegate_event_store_reads!();
}

/// An `EventStore` decorator that forwards every call to `inner` unchanged except `append`, which
/// refuses (a real `Backend` error, indistinguishable from a genuine disk or backend fault) any
/// batch holding an event whose `data` contains `needle`: a process crash between a mutation that
/// already ran for real and the single append that would durably record it, or a record lost
/// while the work around it carries on. It matches the payload, where
/// [`FailAppendMetaContaining`] matches metadata. Never a production hook: `EventStore` is the
/// injected interface, the same seam a genuine backend failure surfaces through.
pub struct FailAppendContaining<'a> {
    pub inner: &'a dyn EventStore,
    pub needle: &'static str,
}

impl EventStore for FailAppendContaining<'_> {
    fn append(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        if events
            .iter()
            .any(|e| String::from_utf8_lossy(&e.data).contains(self.needle))
        {
            return Err(Error::Backend(format!(
                "simulated crash: append containing {:?} refused",
                self.needle
            )));
        }
        self.inner.append(stream, expected, events)
    }
    crate::delegate_event_store_reads!();
}

/// A store that runs `land` once, against `inner`, right behind the first append of a batch
/// holding an event `after` picks - the seam a test needs for a write landing between two
/// appends of one call, where [`ReadCountingStore::after_call`] sees reads alone.
pub struct LandsBehind<'a> {
    pub inner: &'a dyn EventStore,
    after: Box<dyn Fn(&Event) -> bool + Send + Sync + 'a>,
    land: std::sync::Mutex<Option<AfterCall<'a>>>,
}

impl<'a> LandsBehind<'a> {
    /// [`LandsBehind`] over `inner`, running `land` behind the first append of type `after`.
    pub fn new(
        inner: &'a dyn EventStore,
        after: &'static str,
        land: impl FnOnce(&dyn EventStore) + Send + 'a,
    ) -> Self {
        Self::behind(inner, move |event| event.type_ == after, land)
    }

    /// [`LandsBehind`] over `inner`, running `land` behind the first event `after` picks.
    pub fn behind(
        inner: &'a dyn EventStore,
        after: impl Fn(&Event) -> bool + Send + Sync + 'a,
        land: impl FnOnce(&dyn EventStore) + Send + 'a,
    ) -> Self {
        LandsBehind {
            inner,
            after: Box::new(after),
            land: std::sync::Mutex::new(Some(Box::new(land))),
        }
    }
}

impl EventStore for LandsBehind<'_> {
    fn append(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        let appended = self.inner.append(stream, expected, events)?;
        if events.iter().any(|e| (self.after)(e)) {
            let land = self.land.lock().unwrap().take();
            if let Some(land) = land {
                land(self.inner);
            }
        }
        Ok(appended)
    }
    crate::delegate_event_store_reads!();
}

/// One call a [`ReadCountingStore`] forwarded, with how many events it handed back - the unit a
/// one-shot command's read cost is asserted in (spec 101). A call is recorded before it is
/// forwarded, so one that fails stays recorded, having handed back nothing; a subscription counts
/// each event it delivers after the call returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CountedRead {
    Stream {
        stream: String,
        from: Revision,
        forward: bool,
        materialized: usize,
    },
    All {
        from: Position,
        forward: bool,
        materialized: usize,
    },
    /// A page read of the log: `max` is the bound the caller asked for, `materialized` how many
    /// events the page handed back.
    AllPage {
        from: Position,
        max: usize,
        materialized: usize,
    },
    /// A read of the log's head: it hands back no event, only a position.
    LogHead,
    SubscribeStream {
        stream: String,
        from: Revision,
        delivered: usize,
    },
    SubscribeAll {
        from: Position,
        delivered: usize,
    },
    LastPosition {
        stream: String,
        event_type: String,
    },
    /// A positions read: `handed` is how many positions it handed the caller - never an event,
    /// so it materializes nothing.
    StreamPositions {
        stream: String,
        handed: usize,
    },
    /// A batched stream read: `batches` is how many events each batch it handed the caller
    /// held, in order - so a test pins both the total and the bound on any one batch.
    StreamBatched {
        stream: String,
        from: Revision,
        batches: Vec<usize>,
    },
    /// A group lookup: it hands back no event, only the newest member's position, type and
    /// metadata.
    LatestInGroup {
        stream: String,
        group: String,
    },
    /// A group read: the position it read past, and how many events it handed back.
    Group {
        stream: String,
        group: String,
        after: Position,
        materialized: usize,
    },
    /// A typed read: `only` is whether the selection named the types it hands back (`Only`)
    /// or the ones it refuses (`Except`), and `types` are those names in the order given.
    Typed {
        stream: String,
        from: Revision,
        only: bool,
        types: Vec<String>,
        materialized: usize,
    },
    /// A record-id read: the `types` it named, the `id` it asked, and how many events it handed
    /// back.
    Record {
        stream: String,
        types: Vec<String>,
        id: String,
        materialized: usize,
    },
    /// A read of the records of questions: how many events it handed back.
    QuestionRecords {
        stream: String,
        materialized: usize,
    },
}

/// One group lookup of each of `identities` on `stream`, in order: what a counting store saw of
/// a caller that asked each identity's group once and nothing else.
pub fn one_lookup_each(stream: &str, identities: &[impl AsRef<str>]) -> Vec<CountedRead> {
    identities
        .iter()
        .map(|identity| CountedRead::LatestInGroup {
            stream: stream.to_string(),
            group: identity.as_ref().to_string(),
        })
        .collect()
}

/// The group the starts of the clone at `clone` on this suite's one machine, `host`, stand in, as a
/// record spells it (spec 242).
pub fn starts_group(clone: &str) -> String {
    format!("run-starts/{}:{clone}host", clone.len())
}

/// The calls that look on `stream` for the newest start in the group of the clone at `clone`
/// ([`starts_group`]): the lookup, and, where that finds one at the log position `at`, its read.
pub fn group_looked_in(stream: &str, clone: &str, at: Option<Position>) -> Vec<CountedRead> {
    let group = starts_group(clone);
    let mut calls = one_lookup_each(stream, std::slice::from_ref(&group));
    calls.extend(at.map(|at| CountedRead::Group {
        stream: stream.to_string(),
        group,
        after: at - 1,
        materialized: 1,
    }));
    calls
}

impl CountedRead {
    /// The events this call handed back to its caller so far.
    pub fn materialized(&self) -> usize {
        match self {
            CountedRead::Stream { materialized, .. }
            | CountedRead::All { materialized, .. }
            | CountedRead::AllPage { materialized, .. }
            | CountedRead::Group { materialized, .. }
            | CountedRead::Typed { materialized, .. }
            | CountedRead::Record { materialized, .. }
            | CountedRead::QuestionRecords { materialized, .. } => *materialized,
            CountedRead::SubscribeStream { delivered, .. }
            | CountedRead::SubscribeAll { delivered, .. } => *delivered,
            CountedRead::StreamBatched { batches, .. } => batches.iter().sum(),
            CountedRead::LastPosition { .. }
            | CountedRead::LogHead
            | CountedRead::StreamPositions { .. }
            | CountedRead::LatestInGroup { .. } => 0,
        }
    }

    /// This call with its count cleared: what was asked, not what came back.
    pub fn uncounted(&self) -> CountedRead {
        let mut read = self.clone();
        match &mut read {
            CountedRead::Stream { materialized, .. }
            | CountedRead::All { materialized, .. }
            | CountedRead::AllPage { materialized, .. }
            | CountedRead::Group { materialized, .. }
            | CountedRead::Typed { materialized, .. }
            | CountedRead::Record { materialized, .. }
            | CountedRead::QuestionRecords { materialized, .. } => *materialized = 0,
            CountedRead::SubscribeStream { delivered, .. }
            | CountedRead::SubscribeAll { delivered, .. } => *delivered = 0,
            CountedRead::LastPosition { .. }
            | CountedRead::LogHead
            | CountedRead::LatestInGroup { .. } => {}
            CountedRead::StreamPositions { handed, .. } => *handed = 0,
            CountedRead::StreamBatched { batches, .. } => batches.clear(),
        }
        read
    }

    /// Add `n` handed-back events - or positions, for a positions read, or one batch of `n`, for a
    /// batched read - to this call's count; a lookup hands back none.
    fn add(&mut self, n: usize) {
        match self {
            CountedRead::Stream { materialized, .. }
            | CountedRead::All { materialized, .. }
            | CountedRead::AllPage { materialized, .. }
            | CountedRead::Group { materialized, .. }
            | CountedRead::Typed { materialized, .. }
            | CountedRead::Record { materialized, .. }
            | CountedRead::QuestionRecords { materialized, .. } => *materialized += n,
            CountedRead::SubscribeStream { delivered, .. }
            | CountedRead::SubscribeAll { delivered, .. } => *delivered += n,
            CountedRead::StreamPositions { handed, .. } => *handed += n,
            CountedRead::StreamBatched { batches, .. } => batches.push(n),
            CountedRead::LastPosition { .. }
            | CountedRead::LogHead
            | CountedRead::LatestInGroup { .. } => {}
        }
    }
}

/// The shared call log a [`ReadCountingStore`] and the subscriptions it hands back count into.
type CallLog = std::sync::Arc<std::sync::Mutex<Vec<CountedRead>>>;

/// THE COUNTING STORE DOUBLE (spec 101): a real store behind a decorator that records every read
/// it forwards and how many events each one materialized, so a test asserts a command's read
/// cost at the store seam instead of measuring resident memory. Appends pass through uncounted.
/// The one shared instance of this instrument: every criterion that asserts a read cost uses it,
/// and a new interface method gains its forwarding and its [`CountedRead`] here.
pub struct ReadCountingStore<'a> {
    inner: Held<'a>,
    reads: CallLog,
    /// What waits to run against `inner` when a given call returns ([`Self::after_call`]).
    after: std::sync::Mutex<Vec<(usize, AfterCall<'a>)>>,
    /// The calls answered before every later one fails ([`Self::capped`]); none when unset.
    cap: Option<usize>,
}

/// The store a [`ReadCountingStore`] forwards to: one the test holds, or one the double owns, so
/// a projector may hold the double for its life ([`ReadCountingStore::owning`]).
enum Held<'a> {
    Borrowed(&'a dyn EventStore),
    Owned(Box<dyn EventStore + 'a>),
}

impl<'a> std::ops::Deref for Held<'a> {
    type Target = dyn EventStore + 'a;

    fn deref(&self) -> &Self::Target {
        match self {
            Held::Borrowed(inner) => *inner,
            Held::Owned(inner) => inner.as_ref(),
        }
    }
}

/// What a test runs against a [`ReadCountingStore`]'s inner store once a given call returns
/// ([`ReadCountingStore::after_call`]).
type AfterCall<'a> = Box<dyn FnOnce(&dyn EventStore) + Send + 'a>;

impl<'a> ReadCountingStore<'a> {
    /// Count the reads made through this decorator over `inner`.
    pub fn new(inner: &'a dyn EventStore) -> Self {
        Self::holding(Held::Borrowed(inner))
    }

    /// Count the reads made through this decorator over `inner`, which it owns: a double a caller
    /// holding the store for its life, as a projector holds its log, can be handed.
    pub fn owning(inner: impl EventStore + 'static) -> ReadCountingStore<'static> {
        ReadCountingStore::holding(Held::Owned(Box::new(inner)))
    }

    /// This double over `inner`, with nothing counted and nothing waiting.
    fn holding(inner: Held<'a>) -> Self {
        ReadCountingStore {
            inner,
            reads: CallLog::default(),
            after: std::sync::Mutex::default(),
            cap: None,
        }
    }

    /// This double answering the first `calls` calls of its call log and failing every later one
    /// with a backend error naming the cap, recorded like any other call, so a test of a loop that
    /// must end sees one that re-reads without end fail instead of spin.
    pub fn capped(mut self, calls: usize) -> Self {
        self.cap = Some(calls);
        self
    }

    /// Run `hook` against the inner store once, the moment the call at index `at` of the call log
    /// (0-based, in call order; a boundary lookup counts) returns, so a test places another
    /// writer's act exactly between two calls of one command. Hooks waiting on one call run in the
    /// order they were added, with no lock of this double held, so a hook may call through it.
    pub fn after_call(&self, at: usize, hook: impl FnOnce(&dyn EventStore) + Send + 'a) {
        self.after.lock().unwrap().push((at, Box::new(hook)));
    }

    /// This double with a concurrent writer: `events` land on `stream` of the inner store the
    /// moment the call at index `after` of the call log returns ([`Self::after_call`]).
    pub fn interleaving(self, after: usize, stream: &str, events: Vec<Event>) -> Self {
        let stream = stream.to_string();
        self.after_call(after, move |inner| {
            inner
                .append(&stream, ExpectedRevision::Any, &events)
                .expect("the interleaved write appends");
        });
        self
    }

    /// Every read forwarded so far, in call order.
    pub fn reads(&self) -> Vec<CountedRead> {
        self.reads.lock().unwrap().clone()
    }

    /// The total events every read so far handed back.
    pub fn materialized(&self) -> usize {
        self.reads().iter().map(CountedRead::materialized).sum()
    }

    /// Record `read` before it is forwarded, answering its index in the call log, or the error
    /// of a call past the cap ([`Self::capped`]).
    fn record(&self, read: CountedRead) -> Result<usize, Error> {
        let mut reads = self.reads.lock().unwrap();
        reads.push(read);
        let at = reads.len() - 1;
        match self.cap {
            Some(cap) if at >= cap => Err(Error::Backend(format!(
                "the counting double's cap of {cap} calls is spent"
            ))),
            _ => Ok(at),
        }
    }

    /// Count the `events` call `at` handed back, then hand them on.
    fn handed_back(&self, at: usize, events: Vec<Event>) -> Vec<Event> {
        self.reads.lock().unwrap()[at].add(events.len());
        self.returned(at);
        events
    }

    /// Run each hook waiting on call `at` ([`Self::after_call`]), once, in the order added, the
    /// queue's lock released first.
    fn returned(&self, at: usize) {
        let due: Vec<(usize, AfterCall<'a>)> = {
            let mut after = self.after.lock().unwrap();
            let (due, waiting) = std::mem::take(&mut *after)
                .into_iter()
                .partition(|(on, _)| *on == at);
            *after = waiting;
            due
        };
        for (_, hook) in due {
            hook(&*self.inner);
        }
    }

    /// `sub` relayed so each event it delivers is counted into call `at` before it is handed on.
    fn counted(&self, at: usize, sub: Subscription) -> Subscription {
        let reads = std::sync::Arc::clone(&self.reads);
        sub.map(move |e| {
            reads.lock().unwrap()[at].add(1);
            e
        })
    }
}

impl EventStore for ReadCountingStore<'_> {
    crate::delegate_event_store_reads!(append);
    fn whose(&self) -> Option<&rigger::run::stamp::Stamp> {
        self.inner.whose()
    }
    fn new_id(&self) -> String {
        self.inner.new_id()
    }
    fn read_stream(
        &self,
        stream: &str,
        from: Revision,
        dir: Direction,
    ) -> Result<Vec<Event>, Error> {
        let at = self.record(CountedRead::Stream {
            stream: stream.to_string(),
            from,
            forward: matches!(dir, Direction::Forward),
            materialized: 0,
        })?;
        let events = self.inner.read_stream(stream, from, dir)?;
        Ok(self.handed_back(at, events))
    }
    fn read_all(
        &self,
        from: Position,
        dir: Direction,
        filter: &Filter,
    ) -> Result<Vec<Event>, Error> {
        let at = self.record(CountedRead::All {
            from,
            forward: matches!(dir, Direction::Forward),
            materialized: 0,
        })?;
        let events = self.inner.read_all(from, dir, filter)?;
        Ok(self.handed_back(at, events))
    }
    fn read_all_page(
        &self,
        from: Position,
        filter: &Filter,
        max: usize,
    ) -> Result<Vec<Event>, Error> {
        let at = self.record(CountedRead::AllPage {
            from,
            max,
            materialized: 0,
        })?;
        let events = self.inner.read_all_page(from, filter, max)?;
        Ok(self.handed_back(at, events))
    }
    fn log_head(&self) -> Result<Option<Position>, Error> {
        let at = self.record(CountedRead::LogHead)?;
        let head = self.inner.log_head();
        self.returned(at);
        head
    }
    fn subscribe_all(&self, from: Position, filter: &Filter) -> Result<Subscription, Error> {
        let at = self.record(CountedRead::SubscribeAll { from, delivered: 0 })?;
        let sub = self.inner.subscribe_all(from, filter)?;
        Ok(self.counted(at, sub))
    }
    fn subscribe_stream(&self, stream: &str, from: Revision) -> Result<Subscription, Error> {
        let at = self.record(CountedRead::SubscribeStream {
            stream: stream.to_string(),
            from,
            delivered: 0,
        })?;
        let sub = self.inner.subscribe_stream(stream, from)?;
        Ok(self.counted(at, sub))
    }
    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        let at = self.record(CountedRead::LastPosition {
            stream: stream.to_string(),
            event_type: event_type.to_string(),
        })?;
        let boundary = self.inner.last_position(stream, event_type);
        self.returned(at);
        boundary
    }
    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        let (only, types) = match selection {
            TypeSelection::Only(types) => (true, types),
            TypeSelection::Except(types) => (false, types),
        };
        let at = self.record(CountedRead::Typed {
            stream: stream.to_string(),
            from,
            only,
            types: types.iter().map(|t| t.to_string()).collect(),
            materialized: 0,
        })?;
        let events = self.inner.read_stream_typed(stream, from, selection)?;
        Ok(self.handed_back(at, events))
    }
    fn read_stream_positions(
        &self,
        stream: &str,
        batch: usize,
        sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let at = self.record(CountedRead::StreamPositions {
            stream: stream.to_string(),
            handed: 0,
        })?;
        self.inner
            .read_stream_positions(stream, batch, &mut |positions| {
                self.reads.lock().unwrap()[at].add(positions.len());
                sink(positions)
            })?;
        self.returned(at);
        Ok(())
    }
    fn read_stream_batched(
        &self,
        stream: &str,
        from: Revision,
        batch: usize,
        sink: &mut EventBatchSink,
    ) -> Result<(), Error> {
        let at = self.record(CountedRead::StreamBatched {
            stream: stream.to_string(),
            from,
            batches: Vec::new(),
        })?;
        self.inner
            .read_stream_batched(stream, from, batch, &mut |events, head| {
                self.reads.lock().unwrap()[at].add(events.len());
                sink(events, head)
            })?;
        self.returned(at);
        Ok(())
    }
    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        let at = self.record(CountedRead::LatestInGroup {
            stream: stream.to_string(),
            group: group.to_string(),
        })?;
        let head = self.inner.latest_in_group(stream, group);
        self.returned(at);
        head
    }
    fn read_group(&self, stream: &str, group: &str, after: Position) -> Result<Vec<Event>, Error> {
        let at = self.record(CountedRead::Group {
            stream: stream.to_string(),
            group: group.to_string(),
            after,
            materialized: 0,
        })?;
        let events = self.inner.read_group(stream, group, after)?;
        Ok(self.handed_back(at, events))
    }
    fn read_by_record_id(
        &self,
        stream: &str,
        types: &[&str],
        id: &str,
    ) -> Result<Vec<Event>, Error> {
        let at = self.record(CountedRead::Record {
            stream: stream.to_string(),
            types: types.iter().map(|t| t.to_string()).collect(),
            id: id.to_string(),
            materialized: 0,
        })?;
        let events = self.inner.read_by_record_id(stream, types, id)?;
        Ok(self.handed_back(at, events))
    }
    fn read_question_records(&self, stream: &str) -> Result<Vec<Event>, Error> {
        let at = self.record(CountedRead::QuestionRecords {
            stream: stream.to_string(),
            materialized: 0,
        })?;
        let events = self.inner.read_question_records(stream)?;
        Ok(self.handed_back(at, events))
    }
}

/// The perception types a read of the run refuses at the store - the five
/// `retention::PERCEPTION_TYPES`, spelled out because this fixture compiles into crates that do
/// not all see the `retention` module (the tests of `run::read` hold this list to that constant).
pub const ONE_SHOT_PERCEPTION_TYPES: [&str; 5] = [
    "CodeEntityExtracted",
    "EdgeInferred",
    "DocConceptExtracted",
    "DocLinkExtracted",
    "GenerationIngested",
];

/// What a read of the run may cost over [`seed_one_shot_fixture`]'s log: a read of the current
/// run alone costs the current run's own non-perception events (spec 190), and a read of the run
/// with what earlier runs carry over costs the carried-over knowledge of every run as well (spec
/// 101), and nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OneShotFixture {
    /// The per-stream revision of the current run's `RunStarted`.
    pub boundary: Revision,
    /// The current run's own events a read of the run hands back: its `RunStarted`, its decision,
    /// its finding and its two notes.
    pub run_events: usize,
    /// The `DecisionMade`, `LessonLearned` and `ReviewFinding` events of every run.
    pub carry_over: usize,
}

impl OneShotFixture {
    /// The events one [`Self::read`] materializes: the run's own plus the carry-over.
    pub fn cost(&self) -> usize {
        self.run_events + self.carry_over
    }

    /// The two calls ONE read of the current run on `stream` makes, as the counting double records
    /// them: the boundary lookup, and the run slice from the boundary with the perception types
    /// refused.
    pub fn read_current(&self, stream: &str) -> Vec<CountedRead> {
        vec![
            CountedRead::LastPosition {
                stream: stream.to_string(),
                event_type: "RunStarted".to_string(),
            },
            CountedRead::Typed {
                stream: stream.to_string(),
                from: self.boundary,
                only: false,
                types: ONE_SHOT_PERCEPTION_TYPES.map(String::from).to_vec(),
                materialized: self.run_events,
            },
        ]
    }

    /// The two calls ONE read of the current run's id alone on `stream` makes: the boundary lookup, and
    /// that start.
    pub fn read_id(&self, stream: &str) -> Vec<CountedRead> {
        let mut calls = self.read_current(stream);
        calls[1] = CountedRead::Typed {
            stream: stream.to_string(),
            from: self.boundary,
            only: true,
            types: vec!["RunStarted".to_string()],
            materialized: 1,
        };
        calls
    }

    /// The three calls ONE read of the run with the carry-over makes on `stream`:
    /// [`Self::read_current`]'s two, with the carried-over knowledge by type over the whole stream
    /// between them.
    pub fn read(&self, stream: &str) -> Vec<CountedRead> {
        let carry = ["DecisionMade", "LessonLearned", "ReviewFinding"];
        let mut calls = self.read_current(stream);
        calls.insert(
            1,
            CountedRead::Typed {
                stream: stream.to_string(),
                from: 0,
                only: true,
                types: carry.map(String::from).to_vec(),
                materialized: self.carry_over,
            },
        );
        calls
    }

    /// The three calls ONE read of the run with every run's questions makes on `stream` (spec 206):
    /// [`Self::read_current`]'s two, with the read of the records of questions between them,
    /// handing back `questions` of them.
    pub fn read_with_questions(&self, stream: &str, questions: usize) -> Vec<CountedRead> {
        let mut calls = self.read_current(stream);
        calls.insert(
            1,
            CountedRead::QuestionRecords {
                stream: stream.to_string(),
                materialized: questions,
            },
        );
        calls
    }

    /// `reads` split into reads of the run on `stream`, compared uncounted: how many are
    /// [`Self::read`] and how many are [`Self::read_current`], in any order. `None` when a call
    /// fits no read.
    pub fn reads_of_the_run(&self, stream: &str, reads: &[CountedRead]) -> Option<(usize, usize)> {
        let uncounted =
            |calls: &[CountedRead]| calls.iter().map(CountedRead::uncounted).collect::<Vec<_>>();
        let whole = uncounted(&self.read(stream));
        let current = uncounted(&self.read_current(stream));
        let mut rest = uncounted(reads);
        let mut counts = (0, 0);
        while !rest.is_empty() {
            if rest.starts_with(&whole) {
                rest.drain(..whole.len());
                counts.0 += 1;
            } else if rest.starts_with(&current) {
                rest.drain(..current.len());
                counts.1 += 1;
            } else {
                return None;
            }
        }
        Some(counts)
    }
}

/// A `RunStarted` for run `run` over `criteria`, stamped with its run id as the conductor mints it.
pub fn run_started(run: &str, criteria: &[&str]) -> Event {
    Event::new(
        "RunStarted",
        serde_json::to_vec(&serde_json::json!({"run": run, "criteria": criteria})).unwrap(),
    )
    .with_meta("run_id", run)
}

/// `event` as the run `run` of the clone at `clone` on this suite's one machine, `host`, appended
/// it (spec 215); of no run, as the project's own, where `run` is empty.
pub fn of_run(event: Event, run: &str, clone: &str) -> Event {
    let event = event.with_meta("clone", clone).with_meta("host", "host");
    if run.is_empty() {
        return event;
    }
    event.with_meta("run_id", run)
}

/// A `RunStarted` carrying only its run id and the spec it names: what a reader of the current
/// run's spec reads, with no criteria and no metadata.
pub fn run_started_with_spec(spec: &str) -> Event {
    Event::new(
        "RunStarted",
        serde_json::to_vec(&serde_json::json!({"run": "r", "spec": spec})).unwrap(),
    )
}

/// THE ONE BUILDER of a ledger entry for the tests that include this file: the entry of
/// `<prefix>/<file>` at `generation`, its batch of `n` events extracted from `blob` under the
/// walk's flag `excluded`, as the entry's one constructor builds its event.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn entry_of_a_batch(
    prefix: &str,
    file: &str,
    generation: &str,
    n: usize,
    blob: &str,
    excluded: bool,
) -> Event {
    rigger::retention::GenerationIngested {
        prefix: prefix.to_string(),
        file: file.to_string(),
        generation: generation.to_string(),
        blob: blob.to_string(),
        excluded,
    }
    .event(n)
}

/// `plain` decisions, lessons and findings that concern no question, one of each a time.
pub fn plain_records(plain: usize) -> Vec<Event> {
    let one = |_| {
        ["DecisionMade", "LessonLearned", "ReviewFinding"]
            .map(|t| ev(t, r#"{"id":"plain","summary":"go on"}"#))
    };
    (0..plain).flat_map(one).collect()
}

/// `n` notes of a superseded run, the bulk of a long-lived log that no one-shot read carries.
#[cfg(any(feature = "store", not(feature = "core")))]
fn flood_notes(n: usize) -> Vec<Event> {
    (0..n).map(|_| ev("RunNote", "{}")).collect()
}

/// THE ONE-SHOT FIXTURE (spec 101): `stream` holds two superseded runs with 200,000 notes before
/// the current run's boundary, then the current run (started over `criteria`). Each prior run left a decision, a lesson or a
/// finding the current run carries over, and a note of its own no one-shot read carries; the
/// current run holds a decision and a finding of its own plus two notes.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn seed_one_shot_fixture(
    store: &dyn EventStore,
    stream: &str,
    criteria: &[&str],
) -> OneShotFixture {
    let append = |events: &[Event]| {
        store
            .append(stream, ExpectedRevision::Any, events)
            .expect("the one-shot fixture appends");
    };
    let decision = |id: &str, file: &str| {
        ev(
            "DecisionMade",
            &format!(r#"{{"id":"{id}","summary":"chose {id}","governs":["{file}"]}}"#),
        )
    };
    append(&[
        run_started("run-a", &["a prior campaign"]),
        ev("UnitStarted", r#"{"id":"ua","unit":"ua","agent":"impl"}"#),
        decision("d-a", "a.rs"),
        ev(
            "LessonLearned",
            r#"{"id":"l-a","summary":"learned a","about":["a.rs"]}"#,
        ),
        ev("RunNote", "{}"),
    ]);
    for _ in 0..10 {
        append(&flood_notes(10_000));
    }
    append(&[
        run_started("run-b", &["another prior campaign"]),
        ev("UnitStarted", r#"{"id":"ub","unit":"ub","agent":"impl"}"#),
        ev(
            "ReviewFinding",
            r#"{"id":"f-b","by":"lens","summary":"found b","about":["b.rs"]}"#,
        ),
        ev("RunNote", "{}"),
    ]);
    for _ in 0..10 {
        append(&flood_notes(10_000));
    }
    append(&[run_started("run-c", criteria), ev("RunNote", "{}")]);
    let boundary = store
        .last_position(stream, "RunStarted")
        .expect("the fixture's boundary reads")
        .expect("the fixture started a run");
    append(&[
        decision("d-c", "c.rs"),
        ev(
            "ReviewFinding",
            r#"{"id":"f-c","by":"lens","summary":"found c","about":["c.rs"]}"#,
        ),
        ev("RunNote", "{}"),
    ]);
    OneShotFixture {
        boundary,
        run_events: 5,
        carry_over: 5,
    }
}

/// THE ONE-SHOT PROGRESS FIXTURE (spec 101): the progress store beside [`seed_one_shot_fixture`]'s
/// log - two reports from each superseded run (`run-a`, `run-b`) and `current` from the current
/// run `run-c`, each on its run's own progress stream (`progress/<run>`, spelled out because this
/// fixture compiles into crates that do not all see the `progress` module) and stamped with its
/// run, as the progress writer records them - so a read of the current run's progress costs
/// exactly `current` reports.
pub fn seed_one_shot_progress(store: &dyn EventStore, current: usize) {
    let report = |run: &str, n: usize| {
        for i in 0..n {
            let body =
                serde_json::json!({"id": "u/implementer#0", "activity": format!("{run} step {i}")});
            store
                .append(
                    &format!("progress/{run}"),
                    ExpectedRevision::Any,
                    &[
                        Event::new("AgentProgress", serde_json::to_vec(&body).unwrap())
                            .with_meta("run_id", run),
                    ],
                )
                .expect("the one-shot progress fixture appends");
        }
    };
    report("run-a", 2);
    report("run-b", 2);
    report("run-c", current);
}

/// The path each of some files had, and the one it has.
type Paths = Vec<(&'static str, &'static str)>;

/// What git shows of every run's work on the main line, as a test says it.
#[derive(Default)]
pub struct LineSeen {
    /// The commit of the main line that brought each commit a piece landed as, for those it holds.
    pub brought: Vec<(&'static str, &'static str)>,
    /// The commits of this repository, each after every one it holds in its history.
    pub history: Vec<&'static str>,
    /// Those of them that are a run's branch's alone, and none of the main line's own.
    pub beside: Vec<&'static str>,
    /// The runs whose base git fails on.
    pub fails_on: Vec<&'static str>,
    /// What each step to the writer's tree renamed, the latest first: the piece that landed by it, empty
    /// where none did, and each file's path after it and before.
    pub in_tree: Vec<(&'static str, Vec<(&'static str, &'static str)>)>,
    /// The names of each file the main line renamed, the latest first, each with the commit that gave it.
    pub renamed: Vec<Vec<(&'static str, Option<&'static str>)>>,
    /// What commits of the main line changed: each file's path before, empty where it was not renamed, and
    /// after.
    pub touched: Vec<(&'static str, Paths)>,
    /// Each path the main line holds no file at any more, with its last commit that did.
    pub held: Vec<(&'static str, &'static str)>,
    /// Commits that are none of this repository's main line, each with that of its at which it left that.
    pub met: Vec<(&'static str, &'static str)>,
    /// The paths the reader's own checkout holds a file at.
    pub here: Vec<&'static str>,
    /// What was renamed between two commits, each file's path in the one and in the other; git cannot tell of
    /// any other two.
    pub moved: Vec<([&'static str; 2], Paths)>,
    /// The commits that changed the file asked about, and whether the main line deleted it.
    pub changed: Vec<&'static str>,
    pub is_gone: bool,
    /// The commits a piece made, each with the commit that piece landed as.
    pub made: Vec<(&'static str, &'static str)>,
    /// The commits as which pieces landed that did not change that file, and those the main line may hold
    /// though it is not shown to.
    pub spares: Vec<&'static str>,
    pub may_hold: Vec<&'static str>,
}

impl rigger_domain::run::part_accounts::MainLine for LineSeen {
    fn brought(&self, run: &[Event]) -> Option<Vec<rigger_domain::run::landing::Brought>> {
        let id = rigger_domain::run::current_run_id(run)?;
        if self.fails_on.iter().any(|fails| *fails == id) {
            return None;
        }
        let pieces = rigger_domain::run::landing::landed_pieces(run).into_iter();
        let by = |(unit, work): (String, rigger_domain::run::landing::PieceWork)| {
            let (_, commit) = self.brought.iter().find(|(tip, _)| *tip == work.tip)?;
            let commit = commit.to_string();
            Some(rigger_domain::run::landing::Brought { unit, commit })
        };
        Some(pieces.filter_map(by).collect())
    }

    fn holds(&self, commit: &str, earlier: &str) -> Option<bool> {
        let at = |of: &str| self.history.iter().position(|commit| *commit == of);
        Some(at(earlier)? <= at(commit)?)
    }

    fn renamed(&self, run: &[Event]) -> Option<Vec<rigger_domain::run::part_accounts::Renames>> {
        let id = rigger_domain::run::current_run_id(run)?;
        let steps = self.in_tree.iter().map(|(by, files)| {
            let files = files.iter();
            rigger_domain::run::part_accounts::Renames {
                by: Some(by.to_string()).filter(|by| !by.is_empty()),
                files: files
                    .map(|(now, was)| (was.to_string(), now.to_string()))
                    .collect(),
            }
        });
        (!self.fails_on.contains(&&*id)).then(|| steps.collect())
    }

    fn names(
        &self,
        _base: &str,
        path: &str,
    ) -> Option<Vec<rigger_domain::run::part_accounts::Named>> {
        let named = self.renamed.iter().find(|names| names[0].0 == path)?;
        let named = named.iter().map(|(path, since)| {
            let (path, since) = (path.to_string(), since.map(str::to_string));
            rigger_domain::run::part_accounts::Named { path, since }
        });
        Some(named.collect())
    }

    fn touched(
        &self,
        base: &str,
        since: &str,
    ) -> Option<Vec<rigger_domain::run::part_accounts::Touched>> {
        let at = self.history.iter().position(|commit| *commit == since)?;
        // A commit of the repository, as a run's branch ends at, or else the main line.
        let end = self.history.iter().position(|commit| *commit == base);
        let after = self
            .history
            .get(at + 1..end.map_or(self.history.len(), |end| end + 1))?;
        let its = (after.iter()).filter(|by| end.is_some() || !self.beside.contains(*by));
        let file = |(was, path): &(&str, &str)| {
            let was = Some(was.to_string()).filter(|was| !was.is_empty());
            (was, path.to_string())
        };
        let step = |by: &&str| {
            let files = self.touched.iter().filter(|(commit, _)| commit == by);
            rigger_domain::run::part_accounts::Touched {
                by: by.to_string(),
                files: files.flat_map(|(_, files)| files).map(file).collect(),
            }
        };
        Some(its.map(step).collect())
    }

    fn last_held(&self, _base: &str, path: &str) -> Option<String> {
        let (_, held) = self.held.iter().find(|(of, _)| *of == path)?;
        Some(held.to_string())
    }

    fn met(&self, _base: &str, commit: &str) -> Option<String> {
        let left = self.met.iter().find(|(of, _)| *of == commit);
        let on_line = || self.history.iter().find(|on| **on == commit);
        let met = left.map(|(_, met)| met).or_else(on_line)?;
        Some(met.to_string())
    }

    fn is_here(&self, path: &str) -> bool {
        self.here.contains(&path)
    }

    fn moved(&self, from: &str, to: &str) -> Option<Vec<(String, String)>> {
        let mut moved = self.moved.iter();
        let (_, files) = moved.find(|(between, _)| *between == [from, to])?;
        let files = files.iter();
        let files = files.map(|(was, now)| (was.to_string(), now.to_string()));
        Some(files.collect())
    }
}

/// `line`, and whether anything was asked of it.
pub struct AskedLine<'l> {
    line: &'l LineSeen,
    asked: std::cell::Cell<bool>,
}

impl<'l> AskedLine<'l> {
    pub fn of(line: &'l LineSeen) -> Self {
        let asked = std::cell::Cell::new(false);
        AskedLine { line, asked }
    }

    pub fn is_asked(&self) -> bool {
        self.asked.get()
    }

    fn ask(&self) -> &LineSeen {
        self.asked.set(true);
        self.line
    }
}

impl rigger_domain::run::part_accounts::MainLine for AskedLine<'_> {
    fn brought(&self, run: &[Event]) -> Option<Vec<rigger_domain::run::landing::Brought>> {
        self.ask().brought(run)
    }

    fn holds(&self, commit: &str, earlier: &str) -> Option<bool> {
        self.ask().holds(commit, earlier)
    }

    fn renamed(&self, run: &[Event]) -> Option<Vec<rigger_domain::run::part_accounts::Renames>> {
        self.ask().renamed(run)
    }

    fn names(
        &self,
        base: &str,
        path: &str,
    ) -> Option<Vec<rigger_domain::run::part_accounts::Named>> {
        self.ask().names(base, path)
    }

    fn touched(
        &self,
        base: &str,
        since: &str,
    ) -> Option<Vec<rigger_domain::run::part_accounts::Touched>> {
        self.ask().touched(base, since)
    }

    fn last_held(&self, base: &str, path: &str) -> Option<String> {
        self.ask().last_held(base, path)
    }

    fn met(&self, base: &str, commit: &str) -> Option<String> {
        self.ask().met(base, commit)
    }

    fn is_here(&self, path: &str) -> bool {
        self.ask().is_here(path)
    }

    fn moved(&self, from: &str, to: &str) -> Option<Vec<(String, String)>> {
        self.ask().moved(from, to)
    }
}

impl rigger_domain::run::part_accounts::count::FileLine for LineSeen {
    fn reached(
        &self,
        _base: &str,
        since: &str,
        _names: &[rigger_domain::run::part_accounts::Named],
    ) -> Option<rigger_domain::run::part_accounts::count::Reached> {
        let at = self.history.iter().position(|commit| *commit == since)?;
        let after = self.history[at + 1..].iter();
        let commits = after.filter(|commit| self.changed.contains(commit));
        Some(rigger_domain::run::part_accounts::count::Reached {
            commits: commits.map(|commit| commit.to_string()).collect(),
            is_gone: self.is_gone,
        })
    }

    fn made(
        &self,
        _base: &str,
        _since: &str,
        commits: &[String],
        works: &[rigger_domain::run::landing::PieceWork],
    ) -> Option<Vec<Vec<usize>>> {
        let by = |commit: &String| {
            let is_its = |tip: &str| self.made.iter().any(|(of, by)| of == commit && *by == tip);
            let its = works
                .iter()
                .enumerate()
                .filter(|(_, work)| is_its(&work.tip));
            its.map(|(at, _)| at).collect()
        };
        Some(commits.iter().map(by).collect())
    }

    fn changed(
        &self,
        work: &rigger_domain::run::landing::PieceWork,
        _names: &[rigger_domain::run::part_accounts::Named],
    ) -> Option<bool> {
        Some(!self.spares.contains(&&*work.tip))
    }

    fn may_hold(&self, _base: &str, work: &rigger_domain::run::landing::PieceWork) -> bool {
        self.may_hold.contains(&&*work.tip)
    }
}
