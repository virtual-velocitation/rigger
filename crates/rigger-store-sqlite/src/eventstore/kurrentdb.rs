//! The KurrentDB EventStore adapter: it maps the async KurrentDB gRPC client onto
//! the (sync) eventstore interface via a tokio runtime, so a project can swap the
//! embedded SQLite store for a shared KurrentDB server with no change to the rest
//! of Rigger. It passes the same contract suite SQLite does (proxy fidelity).
//!
//! KurrentDB owns the event id and, for a record made on it, the recorded time; Rigger's `meta` and
//! bi-temporal `valid_from` ride in the event's custom metadata (an envelope), and the
//! per-stream `revision` maps to KurrentDB's event number. A record copied from another store
//! ([`Store::append_as_recorded`]) keeps the time it was recorded there in the envelope too, and every
//! read hands it back with that time.
//!
//! An agent's start ([`TYPE_SPAWN_REQUESTED`]) is nearly all of what a record grows by, so its data is
//! stored as one zstd frame ([`super::frame::framed`]), which the envelope says. Every read opens it
//! ([`to_event`]), so a caller is handed the data as it was appended, and a frame that does not open
//! fails the read, naming the record. A start whose envelope says no frame, as an older rigger wrote
//! it, is handed over as it stands, but for one whose data is a frame all the same: its envelope is
//! damaged, and it fails the read too.
//!
//! This backend implements NO content-identity suppression - it has no index over
//! event metadata to seek - so it appends every event through, which is the fail-safe
//! direction; it owns the interface's HONESTY obligation in full, and reports positions the
//! server issued rather than any it could derive.
//!
//! ## Group streams
//!
//! The group lookup ([`EventStore::latest_in_group`], spec 101) and the group read
//! ([`EventStore::read_group`]) are answered from one GROUP STREAM per identity (`rigger-group/<stream>/<group>`) holding KurrentDB link events (`$>`, the server's
//! own link type). An append whose events carry a group gives every event its id first, then links
//! each grouped event, in order, in its group's stream - the revision it will take together with its
//! id - then appends the events expecting exactly the revision it linked against.
//! A link answers only when its revision holds the very event it reserved: a crash, or a writer
//! that lost its revision to another, leaves a link whose revision holds nothing or another write -
//! even an older member of the same group - and the lookup skips it. Because every recording is
//! linked before it is written, and a later recording reads the stream only after an earlier one
//! landed, the links that hold their own event name the group's members in log order, the newest link
//! its newest member. No link
//! reaches a caller: every read and subscription skips a record whose type is a system (`$`) type.
//!
//! ## Type streams
//!
//! A read of named types ([`EventStore::read_stream_typed`], spec 243) is answered from one TYPE STREAM
//! per type of a stream (`rigger-type/<stream>/<type>`), holding a link to each record of the type, in
//! order, and from the stream itself past its MARK: the revision up to which every record has its link,
//! which the newest link of `rigger-typed/<stream>` names. No append writes either. A read that passes
//! over [`LINKED_AFTER`] records or more past the mark links them ([`ByType`]), so a record an older
//! rigger wrote is read, and then linked, like any other.
//!
//! ## Boundary normalization
//!
//! The [`EventStore`] trait fixes the `from` boundary convention (see its doc):
//! stream-scoped reads/subscriptions are inclusive of `from`, `$all`-scoped ones
//! are exclusive. KurrentDB's native boundaries differ from that and from each
//! other - a `read_*` from a position is inclusive while a `subscribe_*` from a
//! position is exclusive - so this adapter normalizes both onto the trait
//! convention rather than leaking KurrentDB's raw semantics.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use kurrentdb::{
    AppendToStreamOptions, Client, ClientSettings, CurrentRevision, EventData,
    Position as KdbPosition, ReadAllOptions, ReadStream, ReadStreamOptions, RecordedEvent,
    ResolvedEvent, StreamPosition, StreamState, SubscribeToAllOptions, SubscribeToStreamOptions,
    SubscriptionFilter, WriteResult,
};
use rigger_domain::run::stamp::Stamp;
use rigger_domain::spawn::TYPE_SPAWN_REQUESTED;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    from_nanos, to_nanos, Appended, Direction, Error, Event, EventBatchSink, EventStore,
    ExpectedRevision, Filter, GroupHead, Position, Revision, Subscription, TypeSelection,
    META_GROUP, NO_STREAM,
};

/// The envelope carrying Rigger's metadata and valid-time in KurrentDB's custom
/// event metadata, the time a record copied from another store was recorded there, and whether the
/// record's data is stored as a zstd frame: KurrentDB owns the id, and the recorded time of every other
/// record.
#[derive(Serialize, Deserialize, Default)]
struct Envelope {
    #[serde(default)]
    meta: BTreeMap<String, String>,
    #[serde(default)]
    valid_from_nanos: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recorded_at_nanos: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    zstd: bool,
}

/// Which time a write gives the records it appends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordedAt {
    /// The server's own clock at the append.
    Now,
    /// The one each event says, where it was first recorded.
    AsItWas,
}

/// How many records a read of named types passes over after the mark before it links them, so that no
/// read after it passes over them again.
const LINKED_AFTER: usize = 100;

/// How many records are linked at most before the mark moves past them, so that a linking ended halfway
/// loses no more than these.
const LINKED_AT_ONCE: usize = 1_000;

/// Store is the KurrentDB-backed EventStore.
pub struct Store {
    client: Client,
    rt: tokio::runtime::Runtime,
    /// [`LINKED_AFTER`], but in this adapter's own tests.
    links_after: usize,
}

impl Store {
    /// Connect to KurrentDB, e.g. "kurrentdb://localhost:2113?tls=false". A connect that fails as a
    /// connection is made once more, with a fresh client; any other failure is the caller's at once.
    ///
    /// The connection string is a SECRET wherever it appears (§48, secrets discipline): every error
    /// this function can surface names WHICH server it concerns for a useful diagnostic, but the
    /// message is scrubbed through the single [`redact_conn`](super::redact_conn) authority first, so
    /// the `user:password@` userinfo NEVER reaches an output path. That guards both the diagnostic we
    /// add (the redacted address) AND anything the underlying parse error might itself echo of the
    /// raw string. The string handed to the client is the verbatim `conn_string`, untouched -
    /// redaction lives on the error path only.
    pub fn open(conn_string: &str) -> Result<Self, Error> {
        // Scrub every message that could echo the connection string through the one redaction
        // authority, so a credential can never leak from a forgotten branch.
        let backend = |msg: String| Error::Backend(super::redact_conn(&msg));
        // The connection string is the adapter's ENTIRE topology input; it reaches the client
        // verbatim through `client_settings`, which injects no topology of its own (§48).
        let settings = Self::client_settings(conn_string)?;
        let connect = || {
            let rt =
                store_runtime().map_err(|e| Error::Backend(format!("kurrentdb: runtime: {e}")))?;
            // The client spawns background tasks on creation, so it must be built
            // inside the runtime context.
            let client = {
                let _guard = rt.enter();
                Client::new(settings.clone())
                    .map_err(|e| backend(format!("kurrentdb: client {conn_string}: {e}")))?
            };
            let store = Store {
                client,
                rt,
                links_after: LINKED_AFTER,
            };
            // Fail fast on an unreachable server (§8): a read of the log's last record forces the
            // lazy gRPC channel to connect now, not on the first append, whatever the log holds.
            Ok(store.head().map(|_| store))
        };
        let connected = match connect()? {
            // A server now and then drops a connect, and a client whose connect failed is spent.
            Err(kurrentdb::Error::GrpcConnectionError(_) | kurrentdb::Error::ConnectionClosed) => {
                connect()?
            }
            connected => connected,
        };
        connected.map_err(|e| {
            let e = failed("log head", e);
            backend(format!("kurrentdb: connect to {conn_string}: {e}"))
        })
    }

    /// Parse `conn_string` into the client's [`ClientSettings`] VERBATIM (§48, no topology
    /// opinions). The connection string is the adapter's ENTIRE topology input - host, port, TLS
    /// mode, credentials, and discovery all ride the string and reach the client through the
    /// settings this returns. The ONLY transformation is [`str::parse`]: the adapter injects
    /// nothing of its own - no default host, no localhost fallback, no forced-insecure downgrade,
    /// no dropped credential - so a centrally hosted deployment's remote, TLS-secured, credentialed
    /// address is honored exactly. On a parse failure the message is scrubbed through the single
    /// [`redact_conn`](super::redact_conn) authority, so a credential in the string never reaches
    /// an output path. A string that opens with no `scheme://` is refused repeating none of it: that
    /// authority finds a credential by the scheme before it, and the parser echoes what it took for one.
    fn client_settings(conn_string: &str) -> Result<ClientSettings, Error> {
        let of_a_scheme = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
        if !(conn_string.split_once("://"))
            .is_some_and(|(scheme, _)| !scheme.is_empty() && scheme.chars().all(of_a_scheme))
        {
            return Err(Error::Backend(
                "kurrentdb: the connection string names no scheme, as kurrentdb://<host>:<port> does"
                    .into(),
            ));
        }
        conn_string.parse().map_err(|e| {
            Error::Backend(super::redact_conn(&format!(
                "kurrentdb: parse connection string {conn_string}: {e}"
            )))
        })
    }
}

/// The runtime a [`Store`] drives its client on: every interface call blocks on it from the caller's
/// own thread, and the client's background tasks run on its one worker, which keeps them moving
/// between calls - a subscription's thread reaches the server through them. One worker, never
/// tokio's default of one per core: each thread costs a stack and an allocator arena of address
/// space, so a per-core runtime alone outgrows a capped process on a many-core host.
fn store_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
}

/// Map the server's authoritative `CurrentRevision` (from a conflict payload)
/// onto Rigger's [`Revision`]: an existing stream's last event number, or
/// [`NO_STREAM`] for a stream that does not exist.
fn current_revision_to_actual(current: CurrentRevision) -> Revision {
    match current {
        CurrentRevision::Current(n) => n as Revision,
        CurrentRevision::NoStream => NO_STREAM,
    }
}

fn to_stream_state(e: ExpectedRevision) -> StreamState {
    match e {
        ExpectedRevision::Any => StreamState::Any,
        ExpectedRevision::NoStream => StreamState::NoStream,
        ExpectedRevision::Exact(v) => StreamState::StreamRevision(v.max(0) as u64),
    }
}

/// Start position for a `$all` read from `from`. KurrentDB's `$all` position is a
/// `(commit, prepare)` pair; Rigger's [`Position`] carries the commit half (see
/// the [`Position`] doc for why that round-trips), so we rebuild the pair as
/// `(from, from)`. KurrentDB's read-from-position is *inclusive*, so callers that
/// need the trait's exclusive `$all` boundary drop the boundary event afterward.
fn all_position(from: Position) -> StreamPosition<KdbPosition> {
    if from == 0 {
        StreamPosition::Start
    } else {
        StreamPosition::Position(KdbPosition {
            commit: from,
            prepare: from,
        })
    }
}

/// Start position for an *inclusive*-`from` stream read: KurrentDB's
/// read-from-position is inclusive, so this points right at `from`.
fn stream_position(from: Revision) -> StreamPosition<u64> {
    if from <= 0 {
        StreamPosition::Start
    } else {
        StreamPosition::Position(from as u64)
    }
}

/// Start position for an *inclusive*-`from` stream subscription. KurrentDB's
/// subscribe-from-position is *exclusive* (it resumes after the checkpoint), so
/// to include `from` we anchor one revision earlier. This makes a catch-up
/// subscription replay the same boundary event a `read_stream(.., from, ..)`
/// returns, per the trait's inclusive stream-scope convention.
fn stream_subscribe_position(from: Revision) -> StreamPosition<u64> {
    if from <= 0 {
        StreamPosition::Start
    } else {
        StreamPosition::Position((from - 1) as u64)
    }
}

fn all_filter(filter: &Filter) -> SubscriptionFilter {
    let base = SubscriptionFilter::on_stream_name();
    match &filter.stream_prefix {
        Some(p) => base.add_prefix(p),
        None => base.regex("^[^$].*"), // exclude system ($) streams
    }
}

fn original(ev: &ResolvedEvent) -> Option<&RecordedEvent> {
    ev.event.as_ref().or(ev.link.as_ref())
}

/// The fields of a recorded event [`to_event`] decodes, as plain values: the one view of a server
/// record, so the decode and its delivery rules hold without a server.
struct Record<'a> {
    stream: &'a str,
    id: Uuid,
    event_type: &'a str,
    data: &'a [u8],
    custom_metadata: &'a [u8],
    created: SystemTime,
    commit: u64,
    revision: u64,
}

impl<'a> From<&'a RecordedEvent> for Record<'a> {
    fn from(rec: &'a RecordedEvent) -> Self {
        Record {
            stream: rec.stream_id(),
            id: rec.id,
            event_type: &rec.event_type,
            data: &rec.data,
            custom_metadata: &rec.custom_metadata,
            created: SystemTime::from(rec.created),
            commit: rec.position.commit,
            revision: rec.revision,
        }
    }
}

/// The envelope a record's custom metadata carries; an unreadable one carries nothing.
fn envelope(custom_metadata: &[u8]) -> Envelope {
    serde_json::from_slice(custom_metadata).unwrap_or_default()
}

/// Whether a record of `stream` of type `event_type` reaches a caller under `filter`: never a
/// system stream's record nor a system (`$`) record - a group stream's links among them - and only
/// a record of a stream the filter's prefix admits.
fn delivered(stream: &str, event_type: &str, filter: &Filter) -> bool {
    !stream.starts_with('$') && !event_type.starts_with('$') && filter.admits(stream)
}

/// Convert a recorded event, skipping every record [`delivered`] refuses. Data stored as a frame is
/// opened, and one that does not open is an error naming the record: the client's own for a record it
/// cannot read, so each read reports it as it does a failed pull. So is a start whose data is a frame
/// its envelope does not speak of, since no start's own data, which is JSON, opens as a frame does.
fn to_event<'a>(
    rec: impl Into<Record<'a>>,
    filter: &Filter,
) -> Result<Option<Event>, kurrentdb::Error> {
    let rec = rec.into();
    if !delivered(rec.stream, rec.event_type, filter) {
        return Ok(None);
    }
    let does_not_open = |why: &dyn std::fmt::Display| {
        kurrentdb::Error::InternalParsingError(format!(
            "the {} {} at revision {} of {:?} does not open: {why}",
            rec.event_type, rec.id, rec.revision, rec.stream
        ))
    };
    let env = envelope(rec.custom_metadata);
    let data = if env.zstd {
        super::frame::opened(rec.data).map_err(|e| does_not_open(&e))?
    } else if rec.event_type == TYPE_SPAWN_REQUESTED && super::frame::is_frame(rec.data) {
        let why = "it is a zstd frame and its envelope does not say so";
        return Err(does_not_open(&why));
    } else {
        rec.data.to_vec()
    };
    Ok(Some(Event {
        id: rec.id.to_string(),
        stream: rec.stream.to_string(),
        type_: rec.event_type.to_string(),
        data,
        meta: env.meta,
        valid_from: from_nanos(env.valid_from_nanos),
        recorded_at: env.recorded_at_nanos.map_or(rec.created, from_nanos),
        position: rec.commit as Position,
        revision: rec.revision as Revision,
    }))
}

/// The event a pulled record is to a caller under `filter` ([`to_event`]), if it is one.
fn event_of(ev: &ResolvedEvent, filter: &Filter) -> Result<Option<Event>, kurrentdb::Error> {
    original(ev).map_or(Ok(None), |rec| to_event(rec, filter))
}

/// The group stream holding `group`'s links for `stream` (spec 101).
fn group_stream(stream: &str, group: &str) -> String {
    format!("rigger-group/{stream}/{group}")
}

/// The type stream holding the links to `stream`'s records of type `type_` (spec 243).
fn type_stream(stream: &str, type_: &str) -> String {
    format!("rigger-type/{stream}/{type_}")
}

/// The stream whose newest link names `stream`'s mark (spec 243).
fn mark_stream(stream: &str) -> String {
    format!("rigger-typed/{stream}")
}

/// The metadata key under which a link carries the id of the event it names.
const META_LINKED_ID: &str = "linked-id";

/// The link event naming the event at `revision` of `stream`: the server's own `$>` link, whose
/// data is `<revision>@<stream>`, carrying the `id` of that event, which a group link reserves the
/// revision for.
fn link_event(stream: &str, revision: Revision, id: &str) -> Event {
    Event::new("$>", format!("{revision}@{stream}").into_bytes()).with_meta(META_LINKED_ID, id)
}

/// The id a group link reserved, read from the link record's custom metadata.
fn linked_id(custom_metadata: &[u8]) -> Option<String> {
    envelope(custom_metadata).meta.remove(META_LINKED_ID)
}

/// The revision a link's data names ([`link_event`]), if `link` is one.
fn linked_revision(link: Record) -> Option<Revision> {
    let (revision, _) = std::str::from_utf8(link.data).ok()?.split_once('@')?;
    revision.parse().ok()
}

/// The uuid an event with id `id` is written under: its own when `id` is one, a fresh one
/// otherwise.
fn event_id(id: &str) -> Uuid {
    Uuid::parse_str(id).unwrap_or_else(|_| Uuid::new_v4())
}

/// `events`, each carrying the id it will be written under ([`event_id`]), so a group link can
/// name the exact event it reserves before the write.
fn with_ids(events: &[Event]) -> Vec<Event> {
    events
        .iter()
        .map(|event| {
            let mut event = event.clone();
            event.id = event_id(&event.id).to_string();
            event
        })
        .collect()
}

/// The links an append of `events` after revision `last` takes: for each event that carries a
/// group, in order, its group, the revision it will take and its id.
fn group_links(last: Revision, events: &[Event]) -> Vec<(&str, Revision, &str)> {
    (last + 1..)
        .zip(events)
        .filter_map(|(revision, event)| {
            let group = event.meta.get(META_GROUP)?;
            Some((group.as_str(), revision, event.id.as_str()))
        })
        .collect()
}

/// THE GROUP-LINK PROTOCOL of an append whose events carry a group (spec 101), over the three
/// server calls it makes: read the stream's `last_revision`, `link` each grouped event's revision
/// and id in its group stream, then `write` the events pinned to that revision. An expectation the stream
/// does not meet is refused before anything is linked; a pinned write that conflicts is retried
/// from a fresh read when the caller expected `Any`, and is the caller's conflict otherwise.
fn append_linked(
    stream: &str,
    expected: ExpectedRevision,
    events: &[Event],
    mut last_revision: impl FnMut() -> Result<Revision, Error>,
    mut link: impl FnMut(&str, Revision, &str) -> Result<(), Error>,
    mut write: impl FnMut(ExpectedRevision) -> Result<Appended, Error>,
) -> Result<Appended, Error> {
    loop {
        let last = last_revision()?;
        if !expected.admits(last) {
            return Err(Error::Conflict {
                stream: stream.to_string(),
                expected,
                actual: last,
            });
        }
        for (group, revision, id) in group_links(last, events) {
            link(group, revision, id)?;
        }
        match write(ExpectedRevision::after(last)) {
            Err(Error::Conflict { .. }) if expected == ExpectedRevision::Any => continue,
            written => return written,
        }
    }
}

/// THE FIRST-MATCH SCAN over a newest-first read: the first record `pick` accepts, pulling
/// nothing past it. A stream the server does not know - at the open or mid-read - has no match;
/// any other server failure is an error naming `step`.
fn first_match<X, T>(
    records: impl IntoIterator<Item = Result<X, kurrentdb::Error>>,
    step: &str,
    pick: impl FnMut(X) -> Option<T>,
) -> Result<Option<T>, Error> {
    first_picked(records, pick).map_err(|e| failed(step, e))
}

/// The error naming `step` that the server's `e` is to a caller.
fn failed(step: &str, e: kurrentdb::Error) -> Error {
    Error::Backend(format!("kurrentdb: {step}: {e}"))
}

/// [`first_match`], its failure the client's own.
fn first_picked<X, T>(
    records: impl IntoIterator<Item = Result<X, kurrentdb::Error>>,
    mut pick: impl FnMut(X) -> Option<T>,
) -> Result<Option<T>, kurrentdb::Error> {
    for record in records {
        match record.map(&mut pick) {
            Ok(Some(found)) => return Ok(Some(found)),
            Ok(None) => {}
            Err(kurrentdb::Error::ResourceNotFound) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// THE PAGE over a forward `$all` pull that starts at `from` (the server's start is inclusive),
/// each record beside its commit position, which `decode` makes the event it delivers of, if any: the
/// delivered events of the records [`past`] `from`, up to `max` of them. The pull stops at the record
/// that ends the page, the one record it reads past it, and no record outside the page is decoded. A
/// failed pull, or a record that does not decode, ends the page in an error naming the read, never a
/// short page.
fn page_of<R>(
    records: impl IntoIterator<Item = Result<(Position, R), kurrentdb::Error>>,
    from: Position,
    max: usize,
    decode: impl Fn(&R) -> Result<Option<Event>, kurrentdb::Error>,
) -> Result<Vec<Event>, Error> {
    let mut page: Vec<Event> = Vec::new();
    for record in records {
        let (commit, record) = record.map_err(|e| failed("read all page", e))?;
        if !past(from, commit) {
            continue;
        }
        if page.len() >= max {
            break;
        }
        page.extend(decode(&record).map_err(|e| failed("read all page", e))?);
    }
    Ok(page)
}

/// Whether a record at `commit` lies past the trait's exclusive `$all` boundary `from`, which
/// the server's inclusive start reads too: a `from` of 0 is the log's start, so every record is
/// past it, one the server issued at commit 0 included.
fn past(from: Position, commit: Position) -> bool {
    from == 0 || commit > from
}

/// A link of a group stream: the id it reserved, and the event its revision holds.
type GroupLink = (Option<String>, Option<Event>);

/// The event a group link names: the one its revision holds, when that is exactly the event it
/// reserved, and none for a link whose revision holds nothing or another write.
fn reserved((linked, event): GroupLink) -> Option<Event> {
    event.filter(|event| linked.as_deref() == Some(event.id.as_str()))
}

/// The group lookup's scan over a group stream's newest-first links: the first that names its event
/// ([`reserved`]). A group stream the server does not know has no member.
fn newest_in_group(
    links: impl IntoIterator<Item = Result<GroupLink, kurrentdb::Error>>,
) -> Result<Option<GroupHead>, Error> {
    first_match(links, "latest in group", |link| {
        reserved(link).map(|event| GroupHead {
            position: event.position,
            type_: event.type_,
            meta: event.meta,
        })
    })
}

/// The group read's scan over the same newest-first links: the events they name past the position
/// `after`, in log order, pulling nothing older than the first at or before it.
fn group_past(
    links: impl IntoIterator<Item = Result<GroupLink, kurrentdb::Error>>,
    after: Position,
) -> Result<Vec<Event>, Error> {
    let mut members = Vec::new();
    first_match(links, "read group", |link| {
        let event = reserved(link)?;
        if !past(after, event.position) {
            return Some(());
        }
        members.push(event);
        None
    })?;
    members.reverse();
    Ok(members)
}

/// The calls a read of named types and its linking ([`ByType`]) make of a server, so that both hold
/// without one.
trait Streams {
    /// A record as the server holds it.
    type Stored;

    /// The last record of `stream`, a link as it stands.
    fn last(&self, stream: &str) -> Result<Option<Self::Stored>, kurrentdb::Error>;

    /// The records of `stream` from revision `from` (inclusive) on; none of a stream that does not
    /// exist.
    fn forward(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<Self::Stored, kurrentdb::Error>>;

    /// The links of `stream`, newest first, each with the record it names, for a caller that stops at
    /// the first to name `from` or a revision before it.
    fn links(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<(Self::Stored, Option<Self::Stored>), kurrentdb::Error>>;

    /// Make each append, its stream, the end expected of it and the events, in no order: an error where
    /// one of them fails, once all have ended.
    fn append_each(
        &self,
        appends: Vec<(String, ExpectedRevision, Vec<Event>)>,
    ) -> Result<(), Error>;
}

/// A STREAM'S RECORDS BY TYPE (spec 243): the read of named types and the linking it does on the way.
///
/// The links of a type stand in the order of the log, and its newest one says that every earlier record
/// of the type has one. Two rules keep that so, whoever links and wherever a linking ends: a linking
/// starts right after the mark, whatever revision its read was asked from, and it appends to a type's
/// links only records past the newest link there, on the condition that it still is the newest. The mark
/// moves once every link up to it has landed, so it says no more than is true.
struct ByType<'a, S> {
    server: &'a S,
    stream: &'a str,
    /// How many records a read passes over after the mark before it links them.
    links_after: usize,
}

/// What a linking holds from one record to the next.
#[derive(Default)]
struct Linking {
    /// The records passed over and not linked yet: the type, revision and id of each.
    waiting: Vec<(String, Revision, Uuid)>,
    /// Where the links of each type met so far end: the newest one's revision in its own stream, and the
    /// revision it names.
    ends: BTreeMap<String, (Revision, Revision)>,
    /// Whether it ended early: another reader was quicker, or a call failed.
    stopped: bool,
}

impl<S: Streams> ByType<'_, S>
where
    for<'r> &'r S::Stored: Into<Record<'r>>,
{
    /// The revision up to which every record has its link, or [`NO_STREAM`], before the first record,
    /// where no mark was made.
    fn mark(&self) -> Result<Revision, kurrentdb::Error> {
        let newest = self.server.last(&mark_stream(self.stream))?;
        let marked = newest.and_then(|link| linked_revision((&link).into()));
        Ok(marked.unwrap_or(NO_STREAM))
    }

    /// The events of `types` from revision `from` (inclusive) on, in order: those up to the mark from
    /// their types' links, and those past it from the stream itself. The mark is read first, so one that
    /// moves meanwhile hides no record, and the links before this read adds any. A linking that fails
    /// leaves the answer as it is, and only a record handed over is opened.
    fn read(&self, from: Revision, types: &[&str]) -> Result<Vec<Event>, kurrentdb::Error> {
        let mark = self.mark()?;
        let mut linked = Vec::new();
        if from <= mark {
            for type_ in BTreeSet::from_iter(types) {
                let links = type_stream(self.stream, type_);
                first_picked(self.server.links(&links, from), |(link, record)| {
                    let revision = linked_revision((&link).into())?;
                    if (from..=mark).contains(&revision) {
                        linked.extend(record);
                    }
                    (revision <= from).then_some(())
                })?;
            }
        }
        linked.sort_by_key(|record| Into::<Record>::into(record).revision);
        let opened = |record: &S::Stored| to_event(record, &Filter::default());
        let mut events = (linked.iter().map(opened))
            .filter_map(Result::transpose)
            .collect::<Result<Vec<_>, _>>()?;

        let start = from.max(mark + 1);
        let (mut linking, mut passed) = (Linking::default(), 0);
        let pulled = self.server.forward(self.stream, start).map(|pulled| {
            let stored = pulled?;
            passed += 1;
            let record: Record = (&stored).into();
            let asked = types.contains(&record.event_type);
            if start == mark + 1 {
                self.pass(&mut linking, record);
            }
            if asked {
                opened(&stored)
            } else {
                Ok(None)
            }
        });
        let past = pulled
            .filter_map(Result::transpose)
            .collect::<Result<Vec<_>, _>>();
        if passed >= self.links_after {
            if start == mark + 1 {
                self.link(&mut linking);
            } else {
                self.link_after(mark);
            }
        }
        events.extend(past?);
        Ok(events)
    }

    /// Link every record past `mark`, the stream's mark: a pass of its own, for a read that began later.
    fn link_after(&self, mark: Revision) {
        let mut linking = Linking::default();
        for record in self.server.forward(self.stream, mark + 1) {
            match record {
                Ok(record) if !linking.stopped => self.pass(&mut linking, (&record).into()),
                _ => return,
            }
        }
        self.link(&mut linking);
    }

    /// Take `record`, the next one of the stream, into `linking`, which links [`LINKED_AT_ONCE`]
    /// together.
    fn pass(&self, linking: &mut Linking, record: Record) {
        let revision = record.revision as Revision;
        let waits = (record.event_type.to_string(), revision, record.id);
        linking.waiting.push(waits);
        if linking.waiting.len() == LINKED_AT_ONCE {
            self.link(linking);
        }
    }

    /// Link the records that wait in `linking` and move the mark to the last of them, unless it stopped
    /// before; where a call fails, it stops here.
    fn link(&self, linking: &mut Linking) {
        let waiting = std::mem::take(&mut linking.waiting);
        if !linking.stopped {
            linking.stopped = self.link_all(waiting, &mut linking.ends).is_err();
        }
    }

    /// Append the links of `waiting` to their types' streams, where they end as `ends` says or, for a
    /// type not met before, as the server does; then the mark, whatever mark stands.
    fn link_all(
        &self,
        mut waiting: Vec<(String, Revision, Uuid)>,
        ends: &mut BTreeMap<String, (Revision, Revision)>,
    ) -> Result<(), Error> {
        let link = |revision, id: &Uuid| link_event(self.stream, revision, &id.to_string());
        let Some(mark) = waiting.last().map(|(_, last, id)| link(*last, id)) else {
            return Ok(());
        };
        // A stable sort, so the records of a type keep their order.
        waiting.sort_by(|(a, ..), (b, ..)| a.cmp(b));
        let mut appends = Vec::new();
        for records in waiting.chunk_by(|(a, ..), (b, ..)| a == b) {
            let type_ = &records[0].0;
            let links = type_stream(self.stream, type_);
            let (end, newest) = match ends.get(type_) {
                Some(ends) => *ends,
                None => {
                    let last = self.server.last(&links).map_err(|e| failed("link", e))?;
                    last.and_then(|last| {
                        let last = Into::<Record>::into(&last);
                        Some((last.revision as Revision, linked_revision(last)?))
                    })
                    .unwrap_or((NO_STREAM, NO_STREAM))
                }
            };
            let missing = records.iter().filter(|(_, revision, _)| *revision > newest);
            let missing: Vec<_> = missing.map(|(_, at, id)| link(*at, id)).collect();
            if let Some((_, last, _)) = records.last().filter(|_| !missing.is_empty()) {
                ends.insert(type_.clone(), (end + missing.len() as Revision, *last));
                appends.push((links, ExpectedRevision::after(end), missing));
            }
        }
        self.server.append_each(appends)?;
        let mark = (mark_stream(self.stream), ExpectedRevision::Any, vec![mark]);
        self.server.append_each(vec![mark])
    }
}

/// A read of a stream backward from its end.
fn from_the_end() -> ReadStreamOptions {
    ReadStreamOptions::default()
        .position(StreamPosition::End)
        .backwards()
}

/// The revision of a newest-first read's first record (each its revision, `None` for a record
/// carrying none), or [`NO_STREAM`] for a stream with none.
fn newest_revision(
    records: impl IntoIterator<Item = Result<Option<u64>, kurrentdb::Error>>,
) -> Result<Revision, Error> {
    Ok(first_match(records, "last revision", |revision| revision)?
        .map_or(NO_STREAM, |revision| revision as Revision))
}

impl Store {
    /// THE PULLER: the ONE read this adapter drives, of a stream ([`Store::pull`]) or of `$all`
    /// ([`Store::pull_all`]) - each record of the read `opened` pulled from the server only when
    /// the consumer asks for it, so a consumer that stops early reads nothing past where it
    /// stopped. A failure to open the read is its one item; a failure mid-read is the item it met.
    fn pulled(
        &self,
        opened: Result<ReadStream, kurrentdb::Error>,
    ) -> impl Iterator<Item = Result<ResolvedEvent, kurrentdb::Error>> + '_ {
        let mut read = opened.map_err(Some);
        std::iter::from_fn(move || match &mut read {
            Ok(rs) => self.rt.block_on(rs.next()).transpose(),
            Err(opened) => opened.take().map(Err),
        })
    }

    /// `stream` read as `opts` say, through the one puller ([`Store::pulled`]). The newest-first
    /// read, the read of the last record alone and the forward read are this pull with their own options
    /// ([`Store::newest_first`], [`Store::last_record`], [`Store::forward_records`]).
    fn pull(
        &self,
        stream: &str,
        opts: ReadStreamOptions,
    ) -> impl Iterator<Item = Result<ResolvedEvent, kurrentdb::Error>> + '_ {
        self.pulled(self.rt.block_on(self.client.read_stream(stream, &opts)))
    }

    /// `$all` read as `opts` say, through the one puller ([`Store::pulled`]): the global read, its
    /// page and the log's head are this pull with their own options.
    fn pull_all(
        &self,
        opts: &ReadAllOptions,
    ) -> impl Iterator<Item = Result<ResolvedEvent, kurrentdb::Error>> + '_ {
        self.pulled(self.rt.block_on(self.client.read_all(opts)))
    }

    /// One backward `$all` read of one record from the log's end: the commit of the last record
    /// the server holds, whatever stream or event it is, a system record included.
    fn head(&self) -> Result<Option<Position>, kurrentdb::Error> {
        let opts = ReadAllOptions::default()
            .position(StreamPosition::End)
            .backwards()
            .max_count(1);
        first_picked(self.pull_all(&opts), |ev| {
            original(&ev).map(|rec| rec.position.commit)
        })
    }

    /// THE NEWEST-FIRST READ: `stream` read backward from its end with links resolved (a stream
    /// holding none reads as it is), through the one puller ([`Store::pull`]), so a scan that
    /// stops at its first match reads nothing past it.
    fn newest_first(
        &self,
        stream: &str,
    ) -> impl Iterator<Item = Result<ResolvedEvent, kurrentdb::Error>> + '_ {
        self.pull(stream, from_the_end().resolve_link_tos())
    }

    /// The last record of `stream` alone. It is asked for by count, since a server reads some hundred
    /// records ahead of a newest-first read that stops at its first.
    fn last_record(
        &self,
        stream: &str,
    ) -> impl Iterator<Item = Result<ResolvedEvent, kurrentdb::Error>> + '_ {
        self.pull(stream, from_the_end().max_count(1))
    }

    /// The links of `group`'s group stream for `stream`, newest first ([`Store::newest_first`]), each
    /// with the event its revision holds; the stream itself is never read.
    fn group_links(
        &self,
        stream: &str,
        group: &str,
    ) -> impl Iterator<Item = Result<GroupLink, kurrentdb::Error>> + '_ {
        self.newest_first(&group_stream(stream, group))
            .map(|pulled| {
                pulled.and_then(|ev| {
                    let linked = ev.link.as_ref();
                    let held = ev.event.as_ref();
                    let held = held.map(|rec| to_event(rec, &Filter::default()));
                    Ok((
                        linked.and_then(|link| linked_id(&link.custom_metadata)),
                        held.transpose()?.flatten(),
                    ))
                })
            })
    }

    /// The revision of `stream`'s last event ([`newest_revision`] over [`Store::last_record`]), or
    /// [`NO_STREAM`] for a stream that does not exist.
    fn last_revision(&self, stream: &str) -> Result<Revision, Error> {
        newest_revision(
            self.last_record(stream)
                .map(|pulled| pulled.map(|ev| original(&ev).map(|rec| rec.revision))),
        )
    }

    /// THE FORWARD READ: the ONE forward read of a stream this adapter drives - `stream`'s
    /// records from revision `from` (inclusive) on, through the one puller ([`Store::pull`]), so a
    /// consumer holds no more than it keeps: a typed read takes them as they are, and the rest
    /// through [`Store::forward_records`]. A stream the server does not know,
    /// at the open or mid-stream, reads as ending there.
    fn forward_pulls(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<ResolvedEvent, kurrentdb::Error>> + '_ {
        self.pull(
            stream,
            ReadStreamOptions::default()
                .position(stream_position(from))
                .forwards(),
        )
        .take_while(|pulled| !matches!(pulled, Err(kurrentdb::Error::ResourceNotFound)))
    }

    /// The forward read ([`Store::forward_pulls`]) with its failure named `read stream`: the events
    /// of the interface's `read_stream` and `read_stream_batched` ([`Store::forward_events`]), and the
    /// positions of `read_stream_positions` and of the append's read-back
    /// ([`Store::forward_positions`]).
    fn forward_records(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<ResolvedEvent, Error>> + '_ {
        self.forward_pulls(stream, from)
            .map(|pulled| pulled.map_err(|e| failed("read stream", e)))
    }

    /// The events of `stream` from revision `from` (inclusive) on, each built from its record as
    /// the forward read ([`Store::forward_records`]) pulls it. `from` is an inclusive lower bound
    /// on revision and a read's direction only controls order (matching the SQLite sibling and the
    /// trait convention), so a backward read is this set reversed; KurrentDB's native
    /// `.backwards()` from End would discard `from` entirely.
    fn forward_events(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<Event, Error>> + '_ {
        self.forward_records(stream, from)
            .filter_map(move |pulled| {
                let event = pulled.and_then(|ev| {
                    event_of(&ev, &Filter::default()).map_err(|e| failed("read stream", e))
                });
                event
                    .map(|event| event.filter(|e| e.revision >= from))
                    .transpose()
            })
    }

    /// The positions the server issued for the records of `stream` from revision `from` (inclusive) on,
    /// each read off its record as the forward read ([`Store::forward_records`]) pulls it: no event is
    /// built and no payload or metadata is decoded, so a record whose data does not open has its place
    /// all the same.
    fn forward_positions(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<Position, Error>> + '_ {
        self.forward_records(stream, from).filter_map(|pulled| {
            pulled
                .map(|ev| original(&ev).map(|rec| rec.position.commit as Position))
                .transpose()
        })
    }

    /// The global positions the server issued for the `n` events a just-committed
    /// append landed at revisions `first ..= first + n - 1`, read back from the stream.
    ///
    /// A read that comes back short is a replica that has not caught up yet, so the
    /// read is retried within a short bound. If it still cannot be resolved the append
    /// is reported as an error that SAYS the write landed: fabricating the positions
    /// instead would stamp a fold at locations the server never issued, and the
    /// projection's applied ledger is keyed by position - a wrong one is permanent.
    fn read_back_positions(
        &self,
        stream: &str,
        first: Revision,
        n: usize,
    ) -> Result<Vec<Position>, Error> {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let got: Vec<Position> =
                (self.forward_positions(stream, first).take(n)).collect::<Result<_, _>>()?;
            if got.len() == n {
                return Ok(got);
            }
            if std::time::Instant::now() >= deadline {
                return Err(Error::Backend(format!(
                    "kurrentdb: append to {stream:?} COMMITTED {n} event(s) at revisions \
                     {first}..={} but only {} could be read back, so the positions the server \
                     issued cannot be reported; the events are durable in the log",
                    first + n as Revision - 1,
                    got.len()
                )));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Where a successful append ack lets the adapter say the batch landed - and nothing more
/// than that.
#[derive(Debug, PartialEq)]
enum AckPlacement {
    /// The ONE event's own commit position, issued by the server and reportable as is.
    Issued(Position),
    /// The batch occupies the `n` revisions ENDING at the ack's revision; the positions
    /// must be read back from the stream starting at this revision.
    ReadBackFrom(Revision),
}

/// Read a successful append ack for what the SERVER ISSUED, refusing anything it did not.
///
/// The client renders an ABSENT value as a zero in both fields of the ack it hands back:
/// its "no position" case maps to the start of the log (commit 0) and its "no stream"
/// case maps to revision 0. A zero is therefore ambiguous by construction - the server
/// saying "none" is spelled exactly like the first location in the log - and the adapter
/// must never resolve that ambiguity in its own favour, because both fabrications are
/// permanent once folded:
///
/// - a fabricated commit position of 0 is folded at position 0, which the projection's
///   applied ledger then marks applied FOREVER, swallowing the genuine event recorded
///   there;
/// - a fabricated revision under-runs the batch's first revision into the NEGATIVE, and
///   the forward read takes a negative `from` for the stream's start ([`stream_position`]),
///   so the read-back would return the stream's FIRST `n` events and report some
///   earlier append's placements as this one's.
///
/// Neither is ever resolved by GUESSING. The batch case resolves it by ASKING - the
/// positions are read back from the stream - and the single-event case does exactly the
/// same thing rather than answering the ambiguity on its own: an ack with no position is
/// read back from the revision the ack names, so the FIRST event ever written to a fresh
/// log (whose commit position genuinely is 0, and whose append would otherwise be
/// refused for succeeding) reports the position the server issued, like every other
/// append. One resolution for both shapes, and it is the server's.
///
/// What remains refused is the shape no read-back can resolve: an ack whose revision is
/// absent under a BATCH under-runs the batch's first revision into the NEGATIVE, and
/// the forward read takes a negative `from` for the stream's start ([`stream_position`]),
/// so the read would return the stream's FIRST `n` events and report some
/// earlier append's placements as this one's. The refusal says the write LANDED and only
/// the reporting failed - the same shape [`Store::read_back_positions`] uses for a
/// read-back it cannot resolve. A refusal is recoverable; a fabricated position is not.
fn placement_of_ack(
    stream: &str,
    n: usize,
    commit: u64,
    next_expected_version: u64,
) -> Result<AckPlacement, Error> {
    if n == 1 && commit != 0 {
        return Ok(AckPlacement::Issued(commit as Position));
    }
    let first = (next_expected_version as Revision) - (n as Revision - 1);
    if first < 0 {
        return Err(Error::Backend(format!(
            "kurrentdb: append to {stream:?} COMMITTED {n} event(s) but the ack reports \
             stream revision {next_expected_version}, which places the batch before \
             revision 0, so the positions the server issued cannot be reported; the \
             events are durable in the log"
        )));
    }
    Ok(AckPlacement::ReadBackFrom(first))
}

impl Store {
    /// Append `events` as [`EventStore::append`] does, each keeping the time it was recorded at in the
    /// store it is copied from ([`Event::recorded_at`]) in place of the server's: what a copy of a
    /// record from one store to another is made through, and nothing else.
    pub fn append_as_recorded(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        self.append_at(stream, expected, events, RecordedAt::AsItWas)
    }

    /// The append both [`EventStore::append`] and [`Store::append_as_recorded`] are, its records at the
    /// time `recorded` says. A batch holding a derived event is refused before anything is written, a
    /// group link included ([`super::refuse_derived`]). An append holding a grouped event gives every
    /// event its id ([`with_ids`]) and runs the group-link protocol ([`append_linked`]) around the
    /// write; any other is written as is.
    fn append_at(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
        recorded: RecordedAt,
    ) -> Result<Appended, Error> {
        super::refuse_derived(events)?;
        if events.iter().any(|e| e.meta.contains_key(META_GROUP)) {
            let events = with_ids(events);
            append_linked(
                stream,
                expected,
                &events,
                || self.last_revision(stream),
                |group, revision, id| {
                    self.append_raw(
                        &group_stream(stream, group),
                        ExpectedRevision::Any,
                        &[link_event(stream, revision, id)],
                        RecordedAt::Now,
                    )
                    .map(|_| ())
                },
                |pinned| self.append_raw(stream, pinned, &events, recorded),
            )
        } else {
            self.append_raw(stream, expected, events, recorded)
        }
    }

    /// The write of `events` to `stream` under `expected`, at the time `recorded` says, each with the
    /// data it was handed with, a start's as a frame ([`super::frame::framed`]): the one write this adapter
    /// makes, through [`Store::append_raw`] or several at once ([`Streams::append_each`]).
    fn write(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
        recorded: RecordedAt,
    ) -> Result<impl Future<Output = Result<WriteResult, Error>> + Send + 'static, Error> {
        let data = events
            .iter()
            .map(|e| {
                let id = event_id(&e.id);
                let zstd = e.type_ == TYPE_SPAWN_REQUESTED;
                let data = if zstd {
                    super::frame::framed(&e.data)?
                } else {
                    e.data.clone()
                };
                let env = Envelope {
                    meta: e.meta.clone(),
                    valid_from_nanos: to_nanos(e.valid_from),
                    recorded_at_nanos: (recorded == RecordedAt::AsItWas)
                        .then(|| to_nanos(e.recorded_at)),
                    zstd,
                };
                let meta_bytes = serde_json::to_vec(&env).unwrap_or_default();
                Ok(EventData::binary(e.type_.clone(), data.into())
                    .id(id)
                    .metadata(meta_bytes.into()))
            })
            .collect::<std::io::Result<Vec<EventData>>>()
            .map_err(|e| Error::Backend(format!("kurrentdb: append: compress a start: {e}")))?;
        let opts = AppendToStreamOptions::default().stream_state(to_stream_state(expected));
        let (client, stream) = (self.client.clone(), stream.to_string());
        Ok(async move {
            let written = client.append_to_stream(stream.as_str(), &opts, data).await;
            written.map_err(|e| match e {
                // The server already reports the stream's authoritative current
                // revision in the conflict payload; use it directly rather than
                // racing a second network read that could observe a newer (or, on a
                // delete, vanished) revision than the one the append conflicted with.
                kurrentdb::Error::WrongExpectedVersion { current, .. } => Error::Conflict {
                    stream,
                    expected,
                    actual: current_revision_to_actual(current),
                },
                e => Error::Backend(format!("kurrentdb: append: {e}")),
            })
        })
    }

    /// Write `events` to `stream` ([`Store::write`]), reporting the positions the server issued: what
    /// every append - and every group link - goes through.
    fn append_raw(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
        recorded: RecordedAt,
    ) -> Result<Appended, Error> {
        if events.is_empty() {
            return Ok(Appended::default());
        }
        let written = self.write(stream, expected, events, recorded)?;
        let w = self.rt.block_on(written)?;
        // This backend recognises nothing as already recorded, so it APPENDS THROUGH: every handed event is written
        // and reported written, which is the fail-safe direction (it can only ever
        // write more, never drop). Only the HONESTY half of the interface is owed here,
        // and it is owed in full: each reported position must be one the server
        // ISSUED for that event.
        //
        // A single-event append can take that from the write's own commit position,
        // but ONLY when the server actually issued one. The client renders an
        // absent position as a ZERO commit (its `NoPosition` case maps to the start
        // of the log), so a zero is the server saying it issued none - not a
        // location. Reporting it would hand the projection position 0, which its
        // applied ledger then marks applied forever, swallowing the genuine event
        // recorded there. So a zero is not answered here at all: it is READ BACK
        // from the revision the ack names, exactly as a batch's positions are. That
        // is also what keeps the first append to a fresh log - whose commit position
        // genuinely is 0 - from failing for having succeeded.
        //
        // A multi-event append cannot use the commit position at all: KurrentDB's
        // `$all` position is a byte offset, so the earlier events' positions are
        // not derivable from the last one by any arithmetic. They are READ BACK
        // from the stream - the batch occupies the `n` revisions ending at
        // `next_expected_version` - never invented. That arithmetic has the same
        // absent-value hazard: an ack carrying no stream revision renders as zero,
        // which for a batch computes a NEGATIVE first revision, and a negative
        // `from` is the stream's start to the forward read ([`stream_position`]) - so the
        // read-back would return the stream's FIRST n events and report another
        // append's placements as this one's. A first revision below zero is
        // therefore refused rather than read.
        match placement_of_ack(
            stream,
            events.len(),
            w.position.commit,
            w.next_expected_version,
        )? {
            AckPlacement::Issued(position) => Ok(Appended::all(vec![position])),
            AckPlacement::ReadBackFrom(first) => Ok(Appended::all(self.read_back_positions(
                stream,
                first,
                events.len(),
            )?)),
        }
    }
}

impl Streams for Store {
    type Stored = RecordedEvent;

    fn last(&self, stream: &str) -> Result<Option<RecordedEvent>, kurrentdb::Error> {
        first_picked(self.last_record(stream), |ev| ev.event)
    }

    fn forward(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<RecordedEvent, kurrentdb::Error>> {
        self.forward_pulls(stream, from)
            .filter_map(|pulled| pulled.map(|ev| ev.event).transpose())
    }

    /// From the stream's start every link is wanted, and one read takes them all. From a later revision
    /// they are asked for by count, since a server sends on while its caller looks at what came: by 32,
    /// which a server reads at a time, then by 64 and by 96, so that few calls read many links and a read
    /// of them passes over fewer than 100 records from before the revision.
    fn links(
        &self,
        stream: &str,
        from: Revision,
    ) -> impl Iterator<Item = Result<(RecordedEvent, Option<RecordedEvent>), kurrentdb::Error>>
    {
        let stream = stream.to_string();
        let mut next = Some(StreamPosition::End);
        let reads = (1..).map_while(move |read: usize| {
            let count = if from > 0 {
                32 * read.min(3)
            } else {
                usize::MAX
            };
            let asked = from_the_end().resolve_link_tos().max_count(count);
            let pulled = self.pull(&stream, asked.position(next.take()?));
            let links: Vec<_> = pulled.collect();
            let oldest = links.last()?.as_ref().ok().and_then(|ev| ev.link.as_ref());
            next = oldest
                .and_then(|link| Some(StreamPosition::Position(link.revision.checked_sub(1)?)));
            Some(links)
        });
        reads
            .flatten()
            .filter_map(|pulled| pulled.map(|ev| Some((ev.link?, ev.event))).transpose())
    }

    /// Every append is on its way at once, since a call to the server takes far longer than its work
    /// there. The positions the server issued for links are of no use, so none is read back.
    fn append_each(
        &self,
        appends: Vec<(String, ExpectedRevision, Vec<Event>)>,
    ) -> Result<(), Error> {
        let sent = (appends.iter())
            .map(|(stream, expected, events)| {
                let written = self.write(stream, *expected, events, RecordedAt::Now)?;
                Ok(self.rt.spawn(written))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let ended: Vec<_> = (sent.into_iter())
            .map(|written| self.rt.block_on(written))
            .collect();
        ended.into_iter().try_for_each(|written| {
            written.map_err(|e| Error::Backend(format!("kurrentdb: append: {e}")))??;
            Ok(())
        })
    }
}

impl EventStore for Store {
    /// Every record gets the server's time ([`Store::append_at`]).
    fn append(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        self.append_at(stream, expected, events, RecordedAt::Now)
    }

    fn read_stream(
        &self,
        stream: &str,
        from: Revision,
        dir: Direction,
    ) -> Result<Vec<Event>, Error> {
        let mut out: Vec<Event> = self
            .forward_events(stream, from)
            .collect::<Result<_, _>>()?;
        if matches!(dir, Direction::Backward) {
            out.reverse();
        }
        Ok(out)
    }

    fn read_all(
        &self,
        from: Position,
        dir: Direction,
        filter: &Filter,
    ) -> Result<Vec<Event>, Error> {
        // `$all` `from` is an exclusive lower bound on position and the direction
        // only controls order, so a backward read is the forward set reversed.
        // KurrentDB's read-from-position is *inclusive*, so we start the read at
        // `from` and drop the boundary event (`position > from`) to honor the
        // trait's exclusive `$all` convention. Reading forward and reversing
        // honors `from` in both directions; KurrentDB's native `.backwards()`
        // from End would discard `from`.
        let opts = ReadAllOptions::default()
            .position(all_position(from))
            .forwards();
        let mut out = Vec::new();
        for pulled in self.pull_all(&opts) {
            let ev = pulled.map_err(|e| failed("read all", e))?;
            if let Some(rec) = original(&ev).filter(|rec| past(from, rec.position.commit)) {
                out.extend(to_event(rec, filter).map_err(|e| failed("read all", e))?);
            }
        }
        if matches!(dir, Direction::Backward) {
            out.reverse();
        }
        Ok(out)
    }

    /// A forward `$all` read from `from` the SERVER filters on stream name ([`all_filter`]), so a
    /// record of another prefix never leaves it, each record pulled as [`page_of`] asks: the read
    /// stops at the record that ends the page, so a page past a long run of events reads the page
    /// and never the run.
    fn read_all_page(
        &self,
        from: Position,
        filter: &Filter,
        max: usize,
    ) -> Result<Vec<Event>, Error> {
        let opts = ReadAllOptions::default()
            .position(all_position(from))
            .forwards()
            .filter(all_filter(filter));
        let records = self.pull_all(&opts).filter_map(|pulled| {
            pulled
                .map(|ev| {
                    original(&ev)
                        .map(|rec| rec.position.commit)
                        .map(|commit| (commit, ev))
                })
                .transpose()
        });
        page_of(records, from, max, |ev| event_of(ev, filter))
    }

    fn log_head(&self) -> Result<Option<Position>, Error> {
        self.head().map_err(|e| failed("log head", e))
    }

    fn subscribe_all(&self, from: Position, filter: &Filter) -> Result<Subscription, Error> {
        let client = self.client.clone();
        let filter = filter.clone();
        let (tx, rx) = channel();
        let err = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop_t, err_t) = (Arc::clone(&stop), Arc::clone(&err));
        let handle = std::thread::spawn(move || {
            let rt = match current_thread_rt(&err_t) {
                Some(rt) => rt,
                None => return,
            };
            rt.block_on(async {
                // KurrentDB's subscribe-from-position is *exclusive*, which is
                // already the trait's `$all` convention - no boundary adjustment
                // needed. So `subscribe_all(p)` and `read_all(p, ..)` from the
                // same `p` replay the identical set (events after `p`).
                let opts = SubscribeToAllOptions::default()
                    .position(all_position(from))
                    .filter(all_filter(&filter));
                let mut sub = client.subscribe_to_all(&opts).await;
                forward_loop(&mut sub, &stop_t, &tx, &err_t, &filter).await;
            });
        });
        Ok(Subscription::new(rx, err, stop, handle))
    }

    fn subscribe_stream(&self, stream: &str, from: Revision) -> Result<Subscription, Error> {
        let client = self.client.clone();
        let stream = stream.to_string();
        let (tx, rx) = channel();
        let err = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (stop_t, err_t) = (Arc::clone(&stop), Arc::clone(&err));
        let handle = std::thread::spawn(move || {
            let rt = match current_thread_rt(&err_t) {
                Some(rt) => rt,
                None => return,
            };
            rt.block_on(async {
                // Anchor one revision before `from` because KurrentDB's
                // subscribe-from-position is exclusive but the trait's
                // stream-scope convention is inclusive - so the subscription
                // replays the same boundary event `read_stream(.., from, ..)`
                // returns.
                let opts =
                    SubscribeToStreamOptions::default().start_from(stream_subscribe_position(from));
                let mut sub = client.subscribe_to_stream(stream.as_str(), &opts).await;
                forward_loop(&mut sub, &stop_t, &tx, &err_t, &Filter::default()).await;
            });
        });
        Ok(Subscription::new(rx, err, stop, handle))
    }

    /// The newest-first read ([`Store::newest_first`]) scanned for the first event of
    /// `event_type` ([`newest_of_type`]): the server has no index over event types, so the bound
    /// is that first match, and only the events after it are ever read.
    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        let records = self.newest_first(stream).filter_map(|pulled| {
            pulled
                .map(|ev| original(&ev).map(|rec| (rec.event_type.clone(), rec.revision)))
                .transpose()
        });
        newest_of_type(records, event_type)
    }

    /// Every type except some is read off the stream itself from revision `from`
    /// ([`Store::forward_pulls`]), since it hands back nearly all it passes over; a refused record is
    /// dropped on its type name, never opened. Named types are read from their links up to the mark, and
    /// off the stream past it ([`ByType::read`]).
    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        let read = if let TypeSelection::Only(types) = selection {
            let by_type = ByType {
                server: self,
                stream,
                links_after: self.links_after,
            };
            by_type.read(from, types)
        } else {
            let admitted = |ev: ResolvedEvent| match original(&ev) {
                Some(rec) if selection.admits(&rec.event_type) => event_of(&ev, &Filter::default()),
                _ => Ok(None),
            };
            (self.forward_pulls(stream, from))
                .filter_map(|pulled| pulled.and_then(admitted).transpose())
                .collect()
        };
        read.map_err(|e| failed("read typed", e))
    }

    /// The positions of the whole stream ([`Store::forward_positions`]). The server's read protocol
    /// has no positions-only form, so each record's bytes still cross the wire; they are dropped as the
    /// record is read, never held past it. A stream the server does not know hands nothing.
    fn read_stream_positions(
        &self,
        stream: &str,
        batch: usize,
        sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        super::in_batches(self.forward_positions(stream, 0), batch, sink)
    }

    /// The stream's head is the position of its last record ([`Store::last_record`]); then the forward
    /// read from `from` ([`Store::forward_events`]), each record pulled from the server only as the batch
    /// needs it, so no more than one batch of events is ever held.
    fn read_stream_batched(
        &self,
        stream: &str,
        from: Revision,
        batch: usize,
        sink: &mut EventBatchSink,
    ) -> Result<(), Error> {
        let head = first_match(
            self.last_record(stream)
                .map(|pulled| pulled.map(|ev| original(&ev).map(|rec| rec.position.commit))),
            "stream head",
            |position| position,
        )?;
        let Some(head) = head else {
            return Ok(());
        };
        super::in_batches(self.forward_events(stream, from), batch, &mut |events| {
            sink(events, head as Position)
        })
    }
    /// The server indexes no event's data, so the stream's `types` are read by type
    /// ([`Self::read_stream_typed`]) and only the events holding the record id are handed back.
    fn read_by_record_id(
        &self,
        stream: &str,
        types: &[&str],
        id: &str,
    ) -> Result<Vec<Event>, Error> {
        super::record_read_by_types(self, stream, types, id)
    }

    /// The server indexes no event's data, so every decision of the stream is read by type and only
    /// those that concern a question are handed back.
    fn read_question_records(&self, stream: &str) -> Result<Vec<Event>, Error> {
        rigger_domain::questions::question_records_by_type(self, stream)
    }

    fn whose(&self) -> Option<&Stamp> {
        None
    }

    /// The group's links ([`Store::group_links`]) up to the newest that names its event
    /// ([`newest_in_group`]).
    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        newest_in_group(self.group_links(stream, group))
    }

    /// The group's links ([`Store::group_links`]) back to the first at or before `after`
    /// ([`group_past`]).
    fn read_group(&self, stream: &str, group: &str, after: Position) -> Result<Vec<Event>, Error> {
        group_past(self.group_links(stream, group), after)
    }
}

/// The boundary scan over a newest-first read's `(event type, revision)` records: the revision
/// of the FIRST record of `event_type`, pulling nothing past it. A stream the server does not
/// know - at the open or mid-read - has no boundary; any other server failure is an error.
fn newest_of_type<I>(records: I, event_type: &str) -> Result<Option<Revision>, Error>
where
    I: IntoIterator<Item = Result<(String, u64), kurrentdb::Error>>,
{
    first_match(records, "last position", |(t, revision)| {
        (t == event_type).then_some(revision as Revision)
    })
}

fn current_thread_rt(err: &Arc<Mutex<Option<String>>>) -> Option<tokio::runtime::Runtime> {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => Some(rt),
        Err(e) => {
            *err.lock().unwrap() = Some(e.to_string());
            None
        }
    }
}

/// Drive a KurrentDB subscription until stopped, converting and forwarding events. A record that does
/// not convert ends it in that error, as a failed pull does.
async fn forward_loop(
    sub: &mut kurrentdb::Subscription,
    stop: &Arc<AtomicBool>,
    tx: &std::sync::mpsc::Sender<Event>,
    err: &Arc<Mutex<Option<String>>>,
    filter: &Filter,
) {
    while !stop.load(Ordering::Relaxed) {
        let pulled = tokio::time::timeout(Duration::from_millis(200), sub.next()).await;
        match pulled.map(|pulled| pulled.and_then(|ev| event_of(&ev, filter))) {
            Ok(Ok(Some(e))) => {
                if tx.send(e).is_err() {
                    return;
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => {
                *err.lock().unwrap() = Some(e.to_string());
                return;
            }
            Err(_) => {} // timeout; re-check stop
        }
    }
}

/// The append ack is read WITHOUT a server, because that is the only way this can be
/// covered at all: every other test in this module needs a live KurrentDB in a container
/// and skips itself when there is none, so the honesty obligation would otherwise be
/// pinned by nothing on an ordinary run.
#[cfg(test)]
mod ack {
    use super::*;

    /// Holds each `(n, commit, next_expected_version, placed)` case: an append of `n` events
    /// whose ack carries that commit position and next revision is placed exactly as `placed`.
    fn assert_placements(cases: &[(usize, u64, u64, AckPlacement)]) {
        for (n, commit, next, placed) in cases {
            assert_eq!(
                &placement_of_ack("run", *n, *commit, *next).unwrap(),
                placed
            );
        }
    }

    crate::test_cases! {
        a_single_event_reports_the_position_the_server_issued:
            assert_placements(&[(1, 4096, 7, AckPlacement::Issued(4096))]);
        a_batch_reports_the_revision_span_the_ack_names: assert_placements(&[
            (3, 4096, 9, AckPlacement::ReadBackFrom(7)),
            // The whole stream, starting at its very first revision, is a legitimate span.
            (3, 4096, 2, AckPlacement::ReadBackFrom(0)),
        ]);
    }

    /// An absent position is ASKED ABOUT, never answered from here. A zero commit is
    /// ambiguous by construction - "the server said none" is spelled exactly like "the
    /// start of the log" - and the batch path already resolves that ambiguity by reading
    /// the stream back. The single-event path takes the SAME route rather than a
    /// judgement of its own, which is also what stops the very first append to a fresh
    /// log (whose commit position genuinely is 0) from failing for having succeeded.
    #[test]
    fn a_single_event_whose_ack_carries_no_position_is_read_back_not_answered_here() {
        assert!(
            matches!(
                placement_of_ack("run", 1, 0, 7),
                Ok(AckPlacement::ReadBackFrom(7))
            ),
            "the position is read back from the revision the ack names"
        );
        // Nothing here can be folded at a fabricated 0.
        assert!(!matches!(
            placement_of_ack("run", 1, 0, 7),
            Ok(AckPlacement::Issued(_))
        ));
        // The stream's very first revision is a legitimate span for one event too.
        assert!(matches!(
            placement_of_ack("run", 1, 0, 0),
            Ok(AckPlacement::ReadBackFrom(0))
        ));
    }

    #[test]
    fn a_batch_whose_ack_carries_no_revision_is_refused_not_read_back_from_a_negative() {
        // The "no stream" ack renders as revision 0; for a batch of 3 that arithmetic
        // yields -2, and a negative `from` is admitted by the stream read, which would
        // report the stream's FIRST three positions as this append's.
        let err = placement_of_ack("run", 3, 4096, 0).expect_err("a batch cannot end at 0");
        let message = err.to_string();
        assert!(
            message.contains("COMMITTED 3 event") && message.contains("durable"),
            "the refusal must say the write LANDED and only the reporting failed: {message}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_ready(store: &Store) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if store
                .read_all(0, Direction::Forward, &Filter::default())
                .is_ok()
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("KurrentDB never became ready");
    }

    /// A store's address space does not grow with the host's core count. Every thread a process
    /// holds costs a stack and an allocator arena of address space, so a runtime with one worker
    /// per core (tokio's default) outgrows the test runner's per-process cap on a many-core host
    /// before a single event is appended; a store's runtime runs exactly one worker.
    #[test]
    fn a_store_runtime_runs_one_worker_whatever_the_core_count() {
        let rt = store_runtime().expect("a store runtime");
        assert_eq!(rt.metrics().num_workers(), 1);
    }

    /// The container fixture's runtime adds no worker thread either: it only starts and removes
    /// the server, so it runs on the thread that blocks on it, whatever the core count.
    #[test]
    fn the_container_fixture_runtime_runs_on_the_calling_thread() {
        let rt = crate::test_support::container_runtime();
        assert_eq!(
            rt.handle().runtime_flavor(),
            tokio::runtime::RuntimeFlavor::CurrentThread
        );
    }

    // Runs the backend-agnostic contract suite against a real KurrentDB in a
    // container. Skips if no container runtime is available.
    #[test]
    fn passes_the_contract() {
        crate::test_support::with_kurrentdb(|conn| {
            let store = Store::open(conn).expect("open the ready server");
            wait_ready(&store);
            crate::eventstore::contract::assert_contract(&store);
            a_link_whose_revision_holds_another_event_is_skipped(&store);
            a_record_appended_as_recorded_keeps_the_time_it_had(&store);
            // The last, since it leaves a record on the server that no read of the log opens.
            a_start_is_stored_compressed_and_a_damaged_one_fails_each_read_of_it(&store, conn);
        });
    }

    /// The contract again, on a server of its own, over a store that links from the first record a read
    /// of named types passes over, since the contract's streams are shorter than a store lets go unlinked.
    #[test]
    fn passes_the_contract_linking_from_the_first_record() {
        crate::test_support::with_kurrentdb(|conn| {
            let mut store = Store::open(conn).expect("open the ready server");
            store.links_after = 1;
            wait_ready(&store);
            crate::eventstore::contract::assert_contract(&store);
            a_read_from_a_later_revision_passes_over_next_to_nothing_in_vain(&store, conn);
            a_link_the_server_refuses_is_an_error_and_the_others_land(&store);
            a_damaged_start_is_linked_and_fails_the_reads_that_reach_it_alone(&store, conn);
        });
    }

    /// A READ FROM A LATER REVISION costs what it hands back, however many types it names (spec 243): on a
    /// linked log of 15 types, by the server's own count, every read of one, three, ten or all of them
    /// hands back what the stream holds of them from there on, whole, and passes over those records, their
    /// links and two more at most, where the criterion allows fewer than 100 in vain.
    fn a_read_from_a_later_revision_passes_over_next_to_nothing_in_vain(store: &Store, conn: &str) {
        use crate::test_support::{ev, records_the_server_read};
        let stream = "k-many-types";
        let types: Vec<String> = (0..15).map(|n| format!("KType{n}")).collect();
        let types: Vec<&str> = types.iter().map(String::as_str).collect();
        let mut events: Vec<Event> = (0..1_000).map(|n| ev(types[n % 15], "{}")).collect();
        events.extend((0..250).map(|_| ev("KWork", "{}")));
        for batch in events.chunks(1_000) {
            store.append(stream, ExpectedRevision::Any, batch).unwrap();
        }
        let whole = store.read_stream(stream, 0, Direction::Forward).unwrap();
        let read = |from, types| {
            let only = TypeSelection::Only(types);
            store.read_stream_typed(stream, from, only).unwrap()
        };
        assert_eq!(read(0, &["KWork"]).len(), 250, "the read that links them");
        for asked in [&types[..1], &types[..3], &types[..10], &types] {
            // Among the newest, past the last of these types, at their last, and at the edges of a page.
            for from in [1_249, 1_210, 1_000, 999, 900, 899, 850, 1, 0] {
                let case = format!("{} types from {from}", asked.len());
                let before = records_the_server_read(conn);
                let read = read(from, asked);
                let passed = records_the_server_read(conn) - before;
                let wanted = |e: &&Event| e.revision >= from && asked.contains(&&e.type_[..]);
                let cut: Vec<Event> = whole.iter().filter(wanted).cloned().collect();
                assert_eq!(read, cut, "{case}");
                let in_vain = passed - 2 * read.len() as u64;
                assert!(in_vain <= 2, "{case}: {in_vain} in vain");
            }
        }
    }

    /// A LINK THE SERVER REFUSES is an error of the appends made at once with it, naming what it met, and
    /// each other one lands (spec 243): the mark moves only where there is none.
    fn a_link_the_server_refuses_is_an_error_and_the_others_land(store: &Store) {
        let link = |stream: &str| {
            let link = Event::new("$>", b"0@k-refused".to_vec());
            (stream.to_string(), ExpectedRevision::NoStream, vec![link])
        };
        store.append_each(vec![link("k-held")]).unwrap();
        let ended = store.append_each(vec![link("k-held"), link("k-free")]);
        assert!(
            matches!(&ended, Err(Error::Conflict { stream, actual: 0, .. }) if stream == "k-held"),
            "{ended:?}"
        );
        for stream in ["k-held", "k-free"] {
            assert_eq!(store.last_revision(stream).unwrap(), 0, "{stream}");
        }
    }

    /// A DAMAGED START THAT IS LINKED (spec 243): a read of another type links past it and succeeds, and
    /// of the reads of starts after that, answered from the links, each that reaches it fails, naming it,
    /// and one from the revision right after it hands back the sound start there.
    fn a_damaged_start_is_linked_and_fails_the_reads_that_reach_it_alone(
        store: &Store,
        conn: &str,
    ) {
        use crate::eventstore::contract::a_long_start;
        use crate::test_support::{a_stored_start, ev, put_on_a_server};
        let stream = "k-linked-starts";
        let append = |events: &[Event]| {
            store.append(stream, ExpectedRevision::Any, events).unwrap();
        };
        append(&[ev("KWork", "{}"), a_long_start("implementer", 0)]);
        // Bytes that are no frame, though the envelope says they are.
        let id = Uuid::new_v4();
        let damaged = a_stored_start(id, b"{}".to_vec(), br#"{"zstd":true}"#.to_vec());
        put_on_a_server(conn, stream.to_string(), vec![damaged]);
        let sound = a_long_start("implementer", 1);
        append(&[sound.clone(), ev("KWork", "{}")]);

        let read = |from, type_| -> Result<Vec<(Revision, Vec<u8>)>, Error> {
            let read = store.read_stream_typed(stream, from, TypeSelection::Only(&[type_]))?;
            Ok(read.into_iter().map(|e| (e.revision, e.data)).collect())
        };
        let work = [(0, b"{}".to_vec()), (4, b"{}".to_vec())];
        assert_eq!(read(0, "KWork").unwrap(), work);
        let ends = |stream: String| -> Option<(Revision, Revision)> {
            let last = Streams::last(store, &stream).unwrap()?;
            Some((last.revision as Revision, linked_revision((&last).into())?))
        };
        assert_eq!(ends(mark_stream(stream)), Some((0, 4)), "one mark, past it");
        let starts = type_stream(stream, TYPE_SPAWN_REQUESTED);
        assert_eq!(
            ends(starts),
            Some((2, 3)),
            "three links, the sound one's last"
        );

        for from in [0, 1, 2] {
            let Err(Error::Backend(said)) = read(from, TYPE_SPAWN_REQUESTED) else {
                panic!("the read from {from} must fail on the damaged start")
            };
            let named = format!(
                "kurrentdb: read typed: Internal parsing error: the SpawnRequested {id} at \
                 revision 2 of \"k-linked-starts\" does not open: "
            );
            assert!(said.starts_with(&named), "from {from}: {said}");
        }
        assert_eq!(read(3, TYPE_SPAWN_REQUESTED).unwrap(), [(3, sound.data)]);
        assert_eq!(read(4, TYPE_SPAWN_REQUESTED).unwrap(), []);
    }

    /// A START ON A SERVER (spec 237): it takes under half its bytes in the stream, whichever append
    /// wrote it, and what is stored is no start to a rigger that hands it on as it is. One written
    /// with its data as it was reads the same beside it. One whose stored bytes are damaged fails each
    /// read that reaches it, naming the record, and no read that does not.
    fn a_start_is_stored_compressed_and_a_damaged_one_fails_each_read_of_it(
        store: &Store,
        conn: &str,
    ) {
        use crate::eventstore::contract::a_long_start;
        use crate::test_support::{a_stored_start, put_on_a_server};
        use rigger_domain::spawn::{SpawnEvent, SpawnRequest, TYPE_SPAWN_REQUESTED};
        let stream = "k-starts";
        let starts = [0, 1, 2].map(|attempt| a_long_start("implementer", attempt));
        store
            .append(stream, ExpectedRevision::NoStream, &starts[..1])
            .unwrap();
        store
            .append_as_recorded(stream, ExpectedRevision::Exact(0), &starts[1..2])
            .unwrap();
        // The stored bytes of the record at `revision`, its data and its envelope.
        let stored = |revision: Revision| {
            let record = store.forward_records(stream, revision).next();
            let record = record.unwrap().unwrap();
            let record = original(&record).unwrap();
            (record.data.to_vec(), record.custom_metadata.to_vec())
        };
        for (revision, start) in (0..).zip(&starts[..2]) {
            let (data, _) = stored(revision);
            assert!(
                data.len() * 2 < start.data.len(),
                "the start at {revision} takes {} bytes of its {}",
                data.len(),
                start.data.len()
            );
            let handed_on = Event {
                data,
                ..start.clone()
            };
            let refused = SpawnRequest::from_event(&handed_on).unwrap_err();
            assert_eq!(refused.to_string(), "expected value at line 1 column 1");
        }

        // Put a start on the stream as its bytes are, past the adapter.
        let put = |id: &str, data, envelope| {
            let start = a_stored_start(event_id(id), data, envelope);
            put_on_a_server(conn, stream.to_string(), vec![start]);
        };
        let older = br#"{"meta":{},"valid_from_nanos":7000}"#;
        put(&starts[2].id, starts[2].data.clone(), older.to_vec());
        assert_eq!(stored(2), (starts[2].data.clone(), older.to_vec()));
        let read = store.read_stream(stream, 0, Direction::Forward).unwrap();
        let same = read
            .iter()
            .map(|e| &e.data)
            .eq(starts.iter().map(|e| &e.data));
        assert!(
            same,
            "each start reads as it was given, however it is stored"
        );

        // The last byte of a frame is its checksum's.
        let (mut damaged, envelope) = stored(0);
        *damaged.last_mut().unwrap() ^= 1;
        let id = Uuid::new_v4().to_string();
        let group = "gc/k.rs";
        let link = link_event(stream, 3, &id);
        store
            .append_raw(
                &group_stream(stream, group),
                ExpectedRevision::Any,
                &[link],
                RecordedAt::Now,
            )
            .unwrap();
        put(&id, damaged, envelope);

        let filter = Filter {
            stream_prefix: Some(stream.to_string()),
        };
        let at = store.log_head().unwrap().unwrap();
        let only = TypeSelection::Only(&[TYPE_SPAWN_REQUESTED]);
        let ended = |sub: Result<Subscription, Error>| {
            let sub = sub?;
            let got = std::iter::from_fn(|| sub.recv_timeout(Duration::from_secs(10)));
            assert_eq!(got.count(), 3, "the starts before the damaged one");
            Err(Error::Backend(sub.err().expect("the subscription ended")))
        };
        let (forward, backward) = (Direction::Forward, Direction::Backward);
        for (step, read) in [
            ("read stream: ", store.read_stream(stream, 0, forward)),
            ("read stream: ", store.read_stream(stream, 3, backward)),
            ("read all: ", store.read_all(0, forward, &filter)),
            ("read all page: ", store.read_all_page(0, &filter, 4)),
            ("read typed: ", store.read_stream_typed(stream, 0, only)),
            (
                "read stream: ",
                store
                    .read_stream_batched(stream, 0, 9, &mut |_, _| Ok(()))
                    .map(|()| Vec::new()),
            ),
            (
                "read typed: ",
                store.read_by_record_id(stream, &[TYPE_SPAWN_REQUESTED], "none"),
            ),
            ("read group: ", store.read_group(stream, group, 0)),
            (
                "latest in group: ",
                store.latest_in_group(stream, group).map(|_| Vec::new()),
            ),
            ("", ended(store.subscribe_all(0, &filter))),
            ("", ended(store.subscribe_stream(stream, 0))),
        ] {
            let Err(Error::Backend(said)) = read else {
                panic!("{step}a damaged start must fail the read")
            };
            let client = if step.is_empty() { "" } else { "kurrentdb: " };
            assert_eq!(
                said,
                format!(
                    "{client}{step}Internal parsing error: the SpawnRequested {id} at revision 3 \
                     of \"k-starts\" does not open: Restored data doesn't match checksum"
                )
            );
        }
        // A read that hands the record over to nobody does not open it, one that asks for its place
        // alone included.
        let damaged = store.forward_records(stream, 3).next().unwrap().unwrap();
        let place = original(&damaged).unwrap().position.commit;
        assert_eq!(store.read_back_positions(stream, 3, 1).unwrap(), [place]);
        let others = TypeSelection::Except(&[TYPE_SPAWN_REQUESTED]);
        assert_eq!(store.read_stream_typed(stream, 3, others).unwrap(), []);
        let page = store.read_all_page(0, &filter, 3).unwrap();
        assert_eq!(page.len(), 3, "a page that ends before it");
        assert_eq!(store.read_all(at, forward, &filter).unwrap(), []);
        assert_eq!(store.read_all_page(at, &filter, 9).unwrap(), []);
        let elsewhere = Filter {
            stream_prefix: Some("k-as-recorded".to_string()),
        };
        assert_eq!(store.read_all(0, forward, &elsewhere).unwrap().len(), 3);
    }

    /// Spec 217, WHEN A RECORD WAS MADE: records appended as recorded, one of them in a group, read
    /// back at the times they had, whichever read hands them over, and a record appended after them on
    /// the same stream at the server's time.
    fn a_record_appended_as_recorded_keeps_the_time_it_had(store: &Store) {
        let stream = "k-as-recorded";
        let recorded = |nanos: u64| SystemTime::UNIX_EPOCH + Duration::from_nanos(nanos);
        let mut copied = [
            Event::new("KWork", b"1".to_vec()).with_meta("k", "v"),
            Event::new("KWork", b"2".to_vec()).with_meta(META_GROUP, "gc/k.rs"),
        ];
        copied[0].recorded_at = recorded(1_000_000_007);
        copied[1].recorded_at = recorded(9_000_000_001);
        store
            .append_as_recorded(stream, ExpectedRevision::NoStream, &copied)
            .unwrap();
        let before = SystemTime::now();
        let mut own = Event::new("KWork", b"3".to_vec());
        own.recorded_at = recorded(5);
        store
            .append(stream, ExpectedRevision::Exact(1), &[own])
            .unwrap();

        let filter = Filter {
            stream_prefix: Some(stream.to_string()),
        };
        let only = TypeSelection::Only(&["KWork"]);
        for (read, events) in [
            (
                "its stream",
                store.read_stream(stream, 0, Direction::Forward),
            ),
            ("the log", store.read_all(0, Direction::Forward, &filter)),
            ("a page", store.read_all_page(0, &filter, 9)),
            ("by type", store.read_stream_typed(stream, 0, only)),
        ] {
            let events = events.unwrap();
            let times: Vec<_> = events.iter().map(|e| e.recorded_at).collect();
            assert_eq!(times[..2], copied.clone().map(|e| e.recorded_at), "{read}");
            let apart = Duration::from_secs(120);
            assert!(
                times[2] > before - apart && times[2] < before + apart,
                "{read}"
            );
            let kept: Vec<_> = events.iter().map(|e| (&e.data[..], e.revision)).collect();
            assert_eq!(kept, [(&b"1"[..], 0), (b"2", 1), (b"3", 2)], "{read}");
        }
        let newest = store.latest_in_group(stream, "gc/k.rs").unwrap().unwrap();
        assert_eq!(newest.meta, copied[1].meta, "the group's newest member");
    }

    /// A READ OF EVERY TYPE EXCEPT SOME (spec 243) passes over the project's own stream from the
    /// revision asked and nothing else, by the server's own count of the records it read; past the
    /// stream's end and on no stream it reads empty, and a refused record is never opened.
    #[test]
    fn a_read_of_every_type_except_some_passes_over_its_own_stream_from_the_revision_alone() {
        use crate::test_support::{
            a_stored_start, put_on_a_server, records_the_server_read, with_kurrentdb,
        };
        with_kurrentdb(|conn| {
            let store = Store::open(conn).expect("open the ready server");
            let any = ExpectedRevision::Any;
            let of = |type_: &str| Event::new(type_, b"{}".to_vec());
            store.append("k-own", any, &[of("KWork")]).unwrap();
            for _ in 0..20 {
                let batch = vec![of("KWork"); 1000];
                store.append("k-other", any, &batch).unwrap();
            }
            let three = [of("KWork"), of("KLesson"), of("KWork")];
            store.append("k-own", any, &three).unwrap();
            let read = |stream: &str, from, refused: &str| -> Vec<(Revision, String)> {
                let refused = [refused];
                let except = TypeSelection::Except(&refused);
                let events = store.read_stream_typed(stream, from, except).unwrap();
                events.into_iter().map(|e| (e.revision, e.type_)).collect()
            };
            let handed = |records: &[(Revision, &str)]| -> Vec<(Revision, String)> {
                let owned = records.iter().map(|(r, t)| (*r, t.to_string()));
                owned.collect()
            };

            let four = [(0, "KWork"), (1, "KWork"), (2, "KLesson"), (3, "KWork")];
            for (stream, from, records) in [
                ("k-own", 0, &four[..]),
                // The other project's last record, 19,999 of its stream before it.
                ("k-other", 19_999, &[(19_999, "KWork")]),
            ] {
                let before = records_the_server_read(conn);
                for _ in 0..20 {
                    assert_eq!(read(stream, from, "KDerived"), handed(records));
                }
                let passed = records_the_server_read(conn) - before;
                assert!(
                    passed < 20_000,
                    "20 reads of {stream} from {from} passed over {passed} records"
                );
            }

            for (stream, from) in [("k-own", 4), ("k-own", 100), ("k-none", 0), ("k-none", 3)] {
                assert_eq!(read(stream, from, "KDerived"), [], "{stream} from {from}");
            }

            // A start whose stored bytes are no frame, though its envelope says they are.
            store.append("k-damaged", any, &[of("KWork")]).unwrap();
            let envelope = br#"{"zstd":true}"#.to_vec();
            let damaged = a_stored_start(Uuid::new_v4(), b"{}".to_vec(), envelope);
            put_on_a_server(conn, "k-damaged".to_string(), vec![damaged]);
            store.append("k-damaged", any, &[of("KWork")]).unwrap();
            assert_eq!(
                read("k-damaged", 0, TYPE_SPAWN_REQUESTED),
                handed(&[(0, "KWork"), (2, "KWork")])
            );
        });
    }

    /// A READ OF NAMED TYPES (spec 243) costs what it hands back, by the server's own count of the
    /// records it read: on a log an older rigger wrote, once one read has linked it, whichever way it is
    /// asked; and once that log has grown, from a revision past the mark, by the one read that links what
    /// it grew by. Each read hands back its own stream's records of those types, whole.
    #[test]
    fn a_read_of_named_types_passes_over_the_log_once_and_then_only_what_it_hands_back() {
        use crate::test_support::{ev, records_the_server_read, with_kurrentdb};
        with_kurrentdb(|conn| {
            let store = Store::open(conn).expect("open the ready server");
            let append = |stream: &str, events: &[Event]| {
                for batch in events.chunks(1000) {
                    store.append(stream, ExpectedRevision::Any, batch).unwrap();
                }
            };
            let others = |count| -> Vec<Event> { (0..count).map(|_| ev("KWork", "{}")).collect() };
            append(
                "k-own",
                &[
                    ev("KWork", "{}"),
                    ev("KRare", r#"{"id":"r1"}"#),
                    ev("KLesson", r#"{"id":"l1"}"#),
                    ev("KWork", "{}"),
                    ev("KLesson", r#"{"id":"l2"}"#),
                    ev("KRare", r#"{"id":"r2"}"#),
                    ev("KRare", r#"{"id":"r1"}"#),
                ],
            );
            append("k-own", &others(9_998));
            append("k-other", &[ev("KRare", r#"{"id":"r1"}"#)]);
            append("k-other", &others(9_999));
            // What 20 reads, each through a store opened for it, have the server read.
            let passed_by = |read: &dyn Fn(&Store, usize)| {
                let before = records_the_server_read(conn);
                for turn in 0..20 {
                    read(&Store::open(conn).unwrap(), turn);
                }
                records_the_server_read(conn) - before
            };

            let whole = store.read_stream("k-own", 0, Direction::Forward).unwrap();
            let at = |revisions: &[usize]| -> Vec<Event> {
                revisions.iter().map(|&r| whole[r].clone()).collect()
            };
            let typed = |store: &Store, types: &[&str]| {
                let only = TypeSelection::Only(types);
                store.read_stream_typed("k-own", 0, only).unwrap()
            };
            assert_eq!(typed(&store, &["KRare"]), at(&[1, 5, 6]), "the first read");
            let passed = passed_by(&|store, turn| match turn % 4 {
                0 => assert_eq!(typed(store, &["KRare"]), at(&[1, 5, 6])),
                1 => assert_eq!(typed(store, &["KRare", "KLesson"]), at(&[1, 2, 4, 5, 6])),
                2 => assert_eq!(typed(store, &["KNever"]), []),
                _ => {
                    let held = store.read_by_record_id("k-own", &["KRare", "KLesson"], "r1");
                    assert_eq!(held.unwrap(), at(&[1, 6]));
                }
            });
            assert!(passed < 20_000, "20 reads passed over {passed} records");

            append("k-own", &others(5_000));
            append("k-own", &[ev("KRare", r#"{"id":"r3"}"#)]);
            append("k-own", &others(5_000));
            // The newest record linked is the last of `whole`.
            let from = whole.len() as Revision - 1 + 1_000;
            let rare = store.read_stream("k-own", 15_005, Direction::Forward);
            let rare = &rare.unwrap()[..1];
            assert_eq!((&rare[0].type_[..], rare[0].revision), ("KRare", 15_005));
            let only = TypeSelection::Only(&["KRare"]);
            let passed = passed_by(&|store, _| {
                let read = store.read_stream_typed("k-own", from, only).unwrap();
                assert_eq!(read, rare);
            });
            assert!(
                passed < 50_000,
                "20 reads from a revision past the mark passed over {passed} records"
            );
        });
    }

    /// The records a backward read hands back, newest first, as `(event type, revision)`.
    fn newest_first<'a>(
        records: &'a [(&'a str, u64)],
    ) -> impl Iterator<Item = Result<(String, u64), kurrentdb::Error>> + 'a {
        records.iter().map(|(t, r)| Ok((t.to_string(), *r)))
    }

    /// Spec 101 criterion 1, the KurrentDB half: the boundary scan answers the FIRST match of the
    /// newest-first read and pulls nothing past it - a record after the match panics - so the
    /// server read it drives stops there instead of walking the stream.
    #[test]
    fn the_boundary_scan_answers_the_first_match_and_pulls_nothing_past_it() {
        let read = newest_first(&[("Work", 7), ("Work", 6), ("RunStarted", 5)]).chain(
            std::iter::from_fn(|| -> Option<Result<(String, u64), kurrentdb::Error>> {
                panic!("the scan pulled a record past the first match")
            }),
        );
        assert_eq!(newest_of_type(read, "RunStarted").unwrap(), Some(5));
        assert_eq!(
            newest_of_type(newest_first(&[("RunStarted", 9)]), "RunStarted").unwrap(),
            Some(9),
            "the newest record itself is a match"
        );
        assert_eq!(
            newest_of_type(
                newest_first(&[("Work", 4), ("RunStarted", 3), ("RunStarted", 0)]),
                "Work"
            )
            .unwrap(),
            Some(4),
            "any type answers its own newest revision"
        );
    }

    /// A stream that never recorded the type, an empty stream, and a stream the server does not
    /// know (at the open or mid-read) all have no boundary; any other server failure is an error
    /// naming the lookup, never a fabricated boundary.
    #[test]
    fn the_boundary_scan_answers_none_for_an_absent_type_or_stream_and_errors_on_a_failure() {
        assert_eq!(
            newest_of_type(newest_first(&[("Work", 1), ("Work", 0)]), "RunStarted").unwrap(),
            None
        );
        assert_eq!(
            newest_of_type(newest_first(&[]), "RunStarted").unwrap(),
            None
        );
        assert_eq!(
            newest_of_type([Err(kurrentdb::Error::ResourceNotFound)], "RunStarted").unwrap(),
            None
        );
        let mid_read_gone = newest_first(&[("Work", 3)])
            .chain([Err(kurrentdb::Error::ResourceNotFound)])
            .chain(newest_first(&[("RunStarted", 1)]));
        assert_eq!(newest_of_type(mid_read_gone, "RunStarted").unwrap(), None);
        let failed = newest_first(&[("Work", 3)])
            .chain([Err(kurrentdb::Error::AccessDenied)])
            .chain(newest_first(&[("RunStarted", 1)]));
        match newest_of_type(failed, "RunStarted") {
            Err(Error::Backend(msg)) => {
                assert_eq!(msg, "kurrentdb: last position: Access denied error")
            }
            other => panic!("a server failure must be a backend error, got {other:?}"),
        }
    }

    /// The records a forward `$all` read hands back, oldest first, as `(commit, the type of the
    /// event it delivers)` - `None` for a record no caller is delivered - each delivered event
    /// stamped at its record's commit.
    fn oldest_first<'a>(
        records: &'a [(u64, Option<&'a str>)],
    ) -> impl Iterator<Item = Result<(Position, Option<Event>), kurrentdb::Error>> + 'a {
        records.iter().map(|(commit, t)| {
            let event = t.map(|t| {
                let mut event = Event::new(t, Vec::new());
                event.position = *commit;
                event
            });
            Ok((*commit, event))
        })
    }

    /// A log of single-event commits at 10, 20, 30 and 40, with a record no caller is delivered
    /// (25) between the second and the third.
    const PAGED_LOG: &[(u64, Option<&str>)] = &[
        (10, Some("A")),
        (20, Some("B")),
        (25, None),
        (30, Some("C")),
        (40, Some("D")),
    ];

    /// Spec 124, the server half of the page: from `from` (exclusive) at most `max` delivered
    /// events, and the read pulls no record past the one that ends the page.
    #[test]
    fn a_page_holds_at_most_max_events_past_from_and_stops_at_the_record_ending_it() {
        type Row<'a> = (
            &'a [(u64, Option<&'a str>)],
            Position,
            usize,
            &'a [(&'a str, Position)],
            usize,
        );
        let rows: &[Row] = &[
            // A bound of 0 reads nothing, pulling only the record that ends the page.
            (PAGED_LOG, 0, 0, &[], 1),
            (PAGED_LOG, 0, 1, &[("A", 10)], 2),
            // A page ends at the record past its `max`-th event, an undelivered one included; a
            // page still short of `max` at the undelivered record reads across it to the next
            // event.
            (PAGED_LOG, 0, 2, &[("A", 10), ("B", 20)], 3),
            (PAGED_LOG, 0, 3, &[("A", 10), ("B", 20), ("C", 30)], 5),
            // A bound past the log reads every event of it, pulling every record.
            (
                PAGED_LOG,
                0,
                5,
                &[("A", 10), ("B", 20), ("C", 30), ("D", 40)],
                5,
            ),
            // `from` is exclusive: the record at it and every record before it are passed over.
            (PAGED_LOG, 10, 1, &[("B", 20)], 3),
            (PAGED_LOG, 20, 1, &[("C", 30)], 5),
            (PAGED_LOG, 40, 1, &[], 5),
            // A `from` of 0 is the log's start, so a record the server issued at commit 0 is read.
            (&[(0, Some("Z"))], 0, 1, &[("Z", 0)], 1),
        ];
        for (log, from, max, page, pulls) in rows {
            let pulled = std::cell::Cell::new(0);
            let read = oldest_first(log).inspect(|_| pulled.set(pulled.get() + 1));
            let got: Vec<(String, Position)> =
                page_of(read, *from, *max, |event| Ok(event.clone()))
                    .unwrap()
                    .into_iter()
                    .map(|e| (e.type_, e.position))
                    .collect();
            let want: Vec<(String, Position)> =
                page.iter().map(|(t, p)| (t.to_string(), *p)).collect();
            assert_eq!(
                (got, pulled.get()),
                (want, *pulls),
                "the page of {log:?} from {from} bounded at {max}, and the records it pulled"
            );
        }
    }

    /// A server failure mid-read ends the page in an error naming the read, never a short page.
    #[test]
    fn a_page_whose_read_fails_is_an_error_naming_the_read() {
        let failed = oldest_first(&[(10, Some("A"))]).chain([Err(kurrentdb::Error::AccessDenied)]);
        match page_of(failed, 0, 4, |event| Ok(event.clone())) {
            Err(Error::Backend(msg)) => {
                assert_eq!(msg, "kurrentdb: read all page: Access denied error")
            }
            other => panic!("a server failure must be a backend error, got {other:?}"),
        }
    }

    /// A store over a server that never answers.
    fn unreachable_store() -> Store {
        // One thread, not a worker per core: the test runner caps the address space.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let settings = Store::client_settings(
            "kurrentdb://127.0.0.1:1?tls=false&maxDiscoverAttempts=1&discoveryInterval=10&gossipTimeout=200&defaultDeadline=2000",
        )
        .unwrap();
        let client = {
            let _guard = rt.enter();
            Client::new(settings).unwrap()
        };
        Store {
            client,
            rt,
            links_after: LINKED_AFTER,
        }
    }

    /// `result` is the backend error an unreachable server surfaces, naming `step`.
    fn assert_names_step<T: std::fmt::Debug>(what: &str, result: Result<T, Error>, step: &str) {
        match result {
            Err(Error::Backend(msg)) => assert!(
                msg.starts_with(step),
                "{what}: the error names its step {step:?}: {msg}"
            ),
            other => panic!("{what}: an unreachable server must be a backend error, got {other:?}"),
        }
    }

    /// The adapter's lookup reaches the server and reports its failure: over a server that never
    /// answers it is an error naming the lookup, never a fabricated `None` or revision.
    #[test]
    fn the_boundary_lookup_reports_an_unreachable_server_as_an_error() {
        assert_names_step(
            "the boundary lookup",
            unreachable_store().last_position("run", "RunStarted"),
            "kurrentdb: last position: ",
        );
    }

    /// A typed read that the server fails names the typed read, whichever types it asks for and from the
    /// stream's start and a later revision alike.
    #[test]
    fn a_typed_read_reports_an_unreachable_server_as_a_typed_read() {
        for selection in [TypeSelection::Only(&["E"]), TypeSelection::Except(&["E"])] {
            for from in [0, 3] {
                assert_names_step(
                    &format!("the read of {selection:?} from {from}"),
                    unreachable_store().read_stream_typed("run", from, selection),
                    "kurrentdb: read typed: ",
                );
            }
        }
    }

    /// What a stand-in server does with one connection made to it.
    #[derive(Clone, Copy, Debug)]
    enum Meets {
        /// It closes the connection unanswered.
        Drops,
        /// It serves, ending each read with this gRPC status and no record.
        EndsReads(u8),
    }

    /// Serve `connection` as HTTP/2: the first call, which asks what the server supports, is answered that
    /// the server does not say (gRPC status 12), and each later one with the status `read`.
    fn end_reads(mut connection: std::net::TcpStream, read: u8) -> std::io::Result<()> {
        use std::io::{Read, Write};
        const HEADERS: u8 = 1;
        const SETTINGS: u8 = 4;
        // END_STREAM and END_HEADERS: the headers are the whole answer.
        const WHOLE: u8 = 5;
        let frame = |kind: u8, flags: u8, stream: [u8; 4], body: &[u8]| {
            let mut frame = vec![0, 0, body.len() as u8, kind, flags];
            frame.extend(stream);
            frame.extend(body);
            frame
        };
        connection.write_all(&frame(SETTINGS, 0, [0; 4], &[]))?;
        connection.read_exact(&mut [0; b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".len()])?;
        let mut status = 12;
        loop {
            let mut head = [0; 9];
            connection.read_exact(&mut head)?;
            let [a, b, c, kind, _, stream @ ..] = head;
            let length = u32::from_be_bytes([0, a, b, c]);
            connection.read_exact(&mut vec![0; length as usize])?;
            if kind == HEADERS {
                // `:status: 200` by its index, then each header as a name and a value with their lengths.
                let mut headers = vec![0x88];
                let status = std::mem::replace(&mut status, read).to_string();
                for (name, value) in [
                    ("content-type", "application/grpc"),
                    ("grpc-status", status.as_str()),
                ] {
                    headers.push(0);
                    for text in [name, value] {
                        headers.push(text.len() as u8);
                        headers.extend(text.as_bytes());
                    }
                }
                connection.write_all(&frame(HEADERS, WHOLE, stream, &headers))?;
            }
        }
    }

    /// AN OPEN WHOSE CONNECT IS DROPPED CONNECTS ONCE MORE, and one the server answered with an error does
    /// not: given what the server does with each connection, whether the store opens and how many
    /// connections it made.
    #[test]
    fn an_open_connects_once_more_after_a_dropped_connect_and_after_no_other_error() {
        use Meets::{Drops, EndsReads};
        let (ok, denied) = (0, 7);
        for (meets, opens, made) in [
            (vec![EndsReads(ok)], true, 1),
            (vec![Drops, EndsReads(ok)], true, 2),
            (vec![Drops, Drops, EndsReads(ok)], false, 2),
            (vec![EndsReads(denied), EndsReads(ok)], false, 1),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (count, told) = (connections.clone(), format!("{meets:?}"));
            std::thread::spawn(move || {
                for meets in meets {
                    let (connection, _) = listener.accept().unwrap();
                    count.fetch_add(1, Ordering::SeqCst);
                    if let EndsReads(status) = meets {
                        std::thread::spawn(move || end_reads(connection, status));
                    }
                }
            });
            let conn = format!("kurrentdb://127.0.0.1:{port}?tls=false&discoveryInterval=1");
            let opened = Store::open(&conn).map(drop);
            assert_eq!(opened.is_ok(), opens, "{told}: {opened:?}");
            assert_eq!(connections.load(Ordering::SeqCst), made, "{told}");
        }
    }

    /// Spec 124: the page read and the head read reach the server and report its failure, each
    /// naming its step - never an empty page or an absent head that would read as an empty log.
    #[test]
    fn the_page_and_head_reads_report_an_unreachable_server_as_an_error_naming_their_step() {
        let store = unreachable_store();
        assert_names_step(
            "the page read",
            store.read_all_page(0, &Filter::default(), 4),
            "kurrentdb: read all page: ",
        );
        assert_names_step("the head read", store.log_head(), "kurrentdb: log head: ");
    }

    /// Spec 101: every group-lookup shell reaches the server through its own step. An append with
    /// no grouped event is the plain write; one holding a grouped event - wherever in the batch -
    /// first reads the stream's last revision; the group lookup and the group read read the group stream. Each reports
    /// the unreachable server as an error naming that step, never a fabricated answer.
    #[test]
    fn each_group_shell_reports_an_unreachable_server_as_an_error_naming_its_step() {
        let store = unreachable_store();
        let plain = Event::new("X", Vec::new());
        let grouped = plain.clone().with_meta(META_GROUP, "gc/a.rs");
        assert_names_step(
            "an ungrouped append",
            store.append("s", ExpectedRevision::Any, &[plain.clone(), plain.clone()]),
            "kurrentdb: append: ",
        );
        assert_names_step(
            "a grouped append",
            store.append("s", ExpectedRevision::Any, &[plain, grouped]),
            "kurrentdb: last revision: ",
        );
        assert_names_step(
            "the group lookup",
            store.latest_in_group("s", "gc/a.rs"),
            "kurrentdb: latest in group: ",
        );
        assert_names_step(
            "the group read",
            store.read_group("s", "gc/a.rs", 0),
            "kurrentdb: read group: ",
        );
    }

    /// Spec 101, on the server: a group link whose revision holds an event other than the one it
    /// reserved - here the group's OLDER member - is skipped, so the lookup answers the newest
    /// member; the link record itself carries the reserved id through the server's resolution.
    fn a_link_whose_revision_holds_another_event_is_skipped(store: &Store) {
        let stream = "stale-link-probe";
        let member = |generation: &str| {
            Event::new("X", Vec::new())
                .with_meta(META_GROUP, "gc/a.rs")
                .with_meta("gen", generation)
        };
        store
            .append(stream, ExpectedRevision::Any, &[member("h3"), member("h4")])
            .unwrap();
        let newest = store.latest_in_group(stream, "gc/a.rs").unwrap().unwrap();
        assert_eq!(newest.meta.get("gen").map(String::as_str), Some("h4"));
        // A stalled writer's link: it reserved revision 0 for an event that was never written.
        store
            .append_raw(
                &group_stream(stream, "gc/a.rs"),
                ExpectedRevision::Any,
                &[link_event(stream, 0, &Uuid::new_v4().to_string())],
                RecordedAt::Now,
            )
            .unwrap();
        assert_eq!(
            store.latest_in_group(stream, "gc/a.rs").unwrap(),
            Some(newest),
            "the stale link resolves to the older h3 and is skipped"
        );
    }

    /// Spec 48 - NO TOPOLOGY OPINIONS. The connection string is the adapter's ENTIRE topology
    /// input: host, port, TLS mode, and credentials all ride the string and reach the client
    /// VERBATIM through `client_settings` (the exact step `Store::open` uses to turn the string
    /// into the client's settings). The adapter injects nothing of its own - no default host, no
    /// localhost fallback, no forced-insecure downgrade, no dropped credential. This drives that
    /// seam with a REMOTE host, TLS explicitly on, a non-default port, and real credentials - none
    /// of which a local-container assumption would produce - and asserts every field survives
    /// unaltered. Hermetic: `client_settings` only parses, so no server or container is needed, and
    /// it runs identically in both feature lanes.
    #[test]
    fn client_settings_pass_host_tls_and_credentials_through_verbatim() {
        use kurrentdb::Credentials;
        let conn = "kurrentdb://app:s3cr3t@events.internal.example:2113?tls=true";
        let settings = Store::client_settings(conn).expect("a well-formed conn parses");

        let hosts = settings.hosts();
        assert_eq!(
            hosts.len(),
            1,
            "the single named host reaches the client, nothing added"
        );
        assert_eq!(
            hosts[0].host, "events.internal.example",
            "the remote host reaches the client verbatim - no localhost injected"
        );
        assert_eq!(hosts[0].port, 2113, "the port reaches the client verbatim");
        assert!(
            settings.is_secure_mode_enabled(),
            "TLS reaches the client verbatim - no insecure downgrade injected"
        );
        assert_eq!(
            settings.default_authenticated_user(),
            &Some(Credentials::new("app".to_string(), "s3cr3t".to_string())),
            "the credentials reach the client verbatim - none dropped or rewritten"
        );
    }

    /// Spec 48 - NO TOPOLOGY OPINIONS, the "no insecure assumption injected" clause specifically.
    /// When the connection string is SILENT on TLS, the adapter adds no opinion of its own: it does
    /// not append `?tls=false` or otherwise downgrade the connection. The parsed settings keep the
    /// client's own secure-by-default posture, proving the adapter injects no insecure default. A
    /// regression that forced insecurity before parsing would flip this assertion to false.
    #[test]
    fn client_settings_inject_no_insecure_default_when_the_string_is_silent_on_tls() {
        let conn = "kurrentdb://events.internal.example:2113";
        let settings = Store::client_settings(conn).expect("a well-formed conn parses");
        assert!(
            settings.is_secure_mode_enabled(),
            "a TLS-silent conn stays secure - the adapter injects no insecure downgrade"
        );
    }
}

/// The group-link protocol and the group lookup's scan are pinned WITHOUT a server (spec 101):
/// which revision each group links, the order the three server calls run in, when a conflict is
/// retried and when it is the caller's, and which resolved link answers the lookup.
#[cfg(test)]
mod group_links {
    use super::*;
    use std::cell::RefCell;

    fn member(group: Option<&str>) -> Event {
        let event = Event::new("X", Vec::new());
        match group {
            Some(group) => event.with_meta(META_GROUP, group),
            None => event,
        }
    }

    /// `member` carrying the fixed id `id`.
    fn member_id(group: Option<&str>, id: &str) -> Event {
        let mut event = member(group);
        event.id = id.to_string();
        event
    }

    const A1: &str = "00000000-0000-0000-0000-0000000000a1";
    const A2: &str = "00000000-0000-0000-0000-0000000000a2";
    const B1: &str = "00000000-0000-0000-0000-0000000000b1";

    #[test]
    fn each_grouped_event_links_its_revision_and_id_in_order() {
        let events = [
            member_id(Some("gc/b.rs"), B1),
            member_id(None, A1),
            member_id(Some("gc/a.rs"), A1),
            member_id(Some("gc/b.rs"), A2),
        ];
        assert_eq!(
            group_links(4, &events),
            [("gc/b.rs", 5, B1), ("gc/a.rs", 7, A1), ("gc/b.rs", 8, A2)],
            "revisions count on from the stream's last one, an ungrouped event taking its own"
        );
        assert_eq!(
            group_links(NO_STREAM, &events[..1]),
            [("gc/b.rs", 0, B1)],
            "a stream that does not exist starts at revision 0"
        );
        assert!(group_links(4, &[member(None)]).is_empty());
    }

    #[test]
    fn a_pinned_write_expects_exactly_the_revision_it_linked_against() {
        assert_eq!(
            ExpectedRevision::after(NO_STREAM),
            ExpectedRevision::NoStream
        );
        assert_eq!(ExpectedRevision::after(0), ExpectedRevision::Exact(0));
        assert_eq!(ExpectedRevision::after(7), ExpectedRevision::Exact(7));
    }

    #[test]
    fn the_group_stream_and_the_link_name_the_event_they_resolve_to() {
        assert_eq!(
            group_stream("proj-x-rigger", "gc/a.rs"),
            "rigger-group/proj-x-rigger/gc/a.rs"
        );
        let link = link_event("proj-x-rigger", 12, A1);
        assert_eq!(link.type_, "$>");
        assert_eq!(link.data, b"12@proj-x-rigger".to_vec());
        assert_eq!(
            link.meta,
            BTreeMap::from([(META_LINKED_ID.to_string(), A1.to_string())]),
            "the link names the id of the event it reserves, and nothing else"
        );
        assert!(
            !delivered("rigger-group/s/gc/a.rs", &link.type_, &Filter::default()),
            "a link never reaches a caller, whatever stream holds it"
        );
    }

    #[test]
    fn a_link_records_its_reserved_id_in_the_envelope_the_lookup_reads_back() {
        let written = serde_json::to_vec(&Envelope {
            meta: link_event("s", 3, A1).meta,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(linked_id(&written), Some(A1.to_string()));
        assert_eq!(
            linked_id(b""),
            None,
            "a record with no envelope reserves nothing"
        );
        let unlinked = serde_json::to_vec(&Envelope::default()).unwrap();
        assert_eq!(linked_id(&unlinked), None, "an envelope naming no id");
    }

    #[test]
    fn every_event_of_a_grouped_append_carries_the_uuid_it_is_written_under() {
        assert_eq!(event_id(A1).to_string(), A1, "an event's own uuid is kept");
        assert_eq!(
            event_id("00000000-0000-0000-0000-0000000000A1").to_string(),
            A1,
            "and written in the one spelling the read decodes"
        );
        let (fresh, other) = (event_id(""), event_id("not-a-uuid"));
        assert_ne!(fresh, Uuid::nil(), "an event without one gets a fresh uuid");
        assert_ne!(fresh, other, "each fresh uuid is distinct");

        let handed = [member_id(Some("gc/a.rs"), A1), member(None)];
        let ided = with_ids(&handed);
        assert_eq!(ided.len(), 2);
        assert_eq!(ided[0].id, A1);
        assert_eq!(ided[0].meta, handed[0].meta);
        assert_eq!(
            Uuid::parse_str(&ided[1].id).map(|u| u.to_string()).ok(),
            Some(ided[1].id.clone())
        );
        assert_ne!(ided[1].id, Uuid::nil().to_string());
    }

    #[test]
    fn only_a_non_system_record_of_an_admitted_stream_is_delivered() {
        let all = Filter::default();
        let scoped = Filter {
            stream_prefix: Some("proj-a-".into()),
        };
        assert!(delivered("rigger", "X", &all));
        assert!(!delivered("$stats", "X", &all), "a system stream");
        assert!(!delivered("rigger", "$>", &all), "a system record");
        assert!(delivered("proj-a-rigger", "X", &scoped));
        assert!(
            !delivered("proj-b-rigger", "X", &scoped),
            "a stream outside the prefix"
        );
        assert!(!delivered("proj-a-rigger", "$metadata", &scoped));
    }

    /// A recorded event as the server hands it, in the plain view [`to_event`] decodes.
    fn record<'a>(stream: &'a str, event_type: &'a str, custom_metadata: &'a [u8]) -> Record<'a> {
        Record {
            stream,
            id: Uuid::parse_str(A1).unwrap(),
            event_type,
            data: b"{\"k\":1}",
            custom_metadata,
            created: SystemTime::UNIX_EPOCH + Duration::from_secs(5),
            commit: 42,
            revision: 3,
        }
    }

    #[test]
    fn a_delivered_record_decodes_to_the_event_it_carries_and_any_other_to_nothing() {
        let envelope = serde_json::to_vec(&Envelope {
            meta: BTreeMap::from([(META_GROUP.to_string(), "gc/a.rs".to_string())]),
            valid_from_nanos: 7_000,
            recorded_at_nanos: None,
            zstd: false,
        })
        .unwrap();
        let event = to_event(
            record("proj-a-rigger", "Work", &envelope),
            &Filter::default(),
        )
        .unwrap()
        .expect("an ordinary record is delivered");
        assert_eq!(
            (
                event.id.as_str(),
                event.stream.as_str(),
                event.type_.as_str(),
                event.data.as_slice(),
                event.position,
                event.revision
            ),
            (A1, "proj-a-rigger", "Work", b"{\"k\":1}".as_slice(), 42, 3)
        );
        assert_eq!(
            event.meta,
            BTreeMap::from([(META_GROUP.to_string(), "gc/a.rs".to_string())])
        );
        assert_eq!(event.valid_from, from_nanos(7_000));
        assert_eq!(
            event.recorded_at,
            SystemTime::UNIX_EPOCH + Duration::from_secs(5)
        );
        assert!(
            to_event(
                record("proj-a-rigger", "Work", b"not json"),
                &Filter::default()
            )
            .unwrap()
            .is_some_and(|e| e.meta.is_empty()),
            "an unreadable envelope decodes to no metadata, never to a dropped event"
        );
        let scoped = Filter {
            stream_prefix: Some("proj-a-".into()),
        };
        assert!(to_event(record("proj-a-rigger", "Work", b""), &scoped)
            .unwrap()
            .is_some());
        for (stream, type_, filter) in [
            ("rigger-group/s/gc/a.rs", "$>", &Filter::default()),
            ("$stats", "Work", &Filter::default()),
            ("proj-b-rigger", "Work", &scoped),
        ] {
            assert!(
                to_event(record(stream, type_, b""), filter)
                    .unwrap()
                    .is_none(),
                "{type_} on {stream} never reaches a caller"
            );
        }
    }

    /// A FRAME NEVER READS AS OTHER DATA (spec 237): with any one byte of it inverted, or cut short
    /// anywhere, reading it is an error naming the record; of a stream the read does not admit it is
    /// not opened. A few single bits of a frame change nothing it says, so with one bit changed it is
    /// that error or the data it was made of.
    #[test]
    fn a_damaged_frame_is_an_error_naming_the_record_and_never_other_data() {
        let data = crate::test_support::prose(1).into_bytes();
        let frame = crate::eventstore::frame::framed(&data).unwrap();
        let read = |frame: &[u8], filter: &Filter| {
            let envelope = br#"{"meta":{},"valid_from_nanos":7000,"zstd":true}"#;
            let record = Record {
                data: frame,
                ..record("proj-a-run", TYPE_SPAWN_REQUESTED, envelope)
            };
            to_event(record, filter).map(|event| event.map(|e| e.data))
        };
        let all = Filter::default();
        assert_eq!(read(&frame, &all).unwrap().as_ref(), Some(&data));
        let with = |at: usize, bits: u8| {
            let mut frame = frame.clone();
            frame[at] ^= bits;
            frame
        };
        let other = Filter {
            stream_prefix: Some("proj-b-".into()),
        };
        let named = format!(
            "Internal parsing error: the SpawnRequested {A1} at revision 3 of \"proj-a-run\" does \
             not open: "
        );
        for at in 0..frame.len() {
            for (damage, frame) in [("inverted", with(at, 0xff)), ("cut", frame[..at].to_vec())] {
                let said = read(&frame, &all).map(|_| ()).unwrap_err().to_string();
                assert!(said.starts_with(&named), "{damage} at {at}: {said}");
                assert_eq!(read(&frame, &other).unwrap(), None, "{damage} at {at}");
            }
            for bit in 0..8 {
                match read(&with(at, 1 << bit), &all) {
                    Ok(read) => assert!(read.as_ref() == Some(&data), "bit {bit} of byte {at}"),
                    Err(e) => assert!(e.to_string().starts_with(&named), "{e}"),
                }
            }
        }
    }

    /// A FRAME NO ENVELOPE SPEAKS OF IS NOT HANDED ON AS A START'S DATA (spec 237): where the envelope is
    /// damaged or gone, so that it says no frame, a start whose data is one is an error naming the record.
    /// A start that is no frame reads as it stands, as an older rigger wrote it, and so does a record of
    /// any other type, whatever its data begins with.
    #[test]
    fn a_start_whose_envelope_says_no_frame_is_refused_where_its_data_is_one() {
        let data = crate::test_support::prose(1).into_bytes();
        let frame = crate::eventstore::frame::framed(&data).unwrap();
        let refused = format!(
            "Internal parsing error: the SpawnRequested {A1} at revision 3 of \"proj-a-run\" does \
             not open: it is a zstd frame and its envelope does not say so"
        );
        let envelopes: [&[u8]; 5] = [
            br#"{"meta":{},"valid_from_nanos":7000}"#,
            br#"{"meta":{},"valid_from_nanos":7000,"zstd":false}"#,
            br#"{"meta":{},"valid_from_nanos":7000,"zstc":true}"#,
            br#"{"meta":{},"valid_from_nanos":7000,"zstd":true"#,
            b"",
        ];
        for envelope in envelopes {
            let read = |type_: &str, data: &[u8]| {
                let record = Record {
                    data,
                    ..record("proj-a-run", type_, envelope)
                };
                let event = to_event(record, &Filter::default());
                event
                    .map(|event| event.unwrap().data)
                    .map_err(|e| e.to_string())
            };
            let case = String::from_utf8_lossy(envelope);
            let start = TYPE_SPAWN_REQUESTED;
            assert_eq!(read(start, &frame), Err(refused.clone()), "{case}");
            assert_eq!(read(start, &frame[..4]), Err(refused.clone()), "{case}");
            assert_eq!(read(start, &frame[..3]), Ok(frame[..3].to_vec()), "{case}");
            assert_eq!(read(start, &data).as_ref(), Ok(&data), "{case}");
            assert_eq!(read("Work", &frame).as_ref(), Ok(&frame), "{case}");
        }
    }

    /// WHEN A RECORD WAS MADE (spec 217): at the time its envelope says, the epoch itself included, and
    /// by the server's clock where the envelope says none, as one written by any plain append does.
    #[test]
    fn a_record_was_made_when_its_envelope_says_and_else_when_the_server_wrote_it() {
        let written = SystemTime::UNIX_EPOCH + Duration::from_secs(5);
        for (envelope, recorded_at) in [
            (
                r#"{"valid_from_nanos":7000,"recorded_at_nanos":3000}"#,
                from_nanos(3_000),
            ),
            (
                r#"{"valid_from_nanos":7000,"recorded_at_nanos":0}"#,
                from_nanos(0),
            ),
            (
                r#"{"valid_from_nanos":7000,"recorded_at_nanos":null}"#,
                written,
            ),
            (r#"{"meta":{},"valid_from_nanos":7000}"#, written),
            ("", written),
        ] {
            let record = record("proj-a-run", "Work", envelope.as_bytes());
            let event = to_event(record, &Filter::default()).unwrap().unwrap();
            assert_eq!(event.recorded_at, recorded_at, "{envelope}");
        }
    }

    /// The protocol's calls, in order, over a scripted server: `lasts` answers each read of the
    /// stream's last revision, `writes` each pinned write.
    fn drive(
        expected: ExpectedRevision,
        lasts: Vec<Revision>,
        writes: Vec<Result<Appended, Error>>,
    ) -> (Result<Appended, Error>, Vec<String>) {
        let calls = RefCell::new(Vec::new());
        let lasts = RefCell::new(lasts.into_iter());
        let writes = RefCell::new(writes.into_iter());
        let events = [
            member_id(Some("gc/a.rs"), B1),
            member_id(Some("gc/a.rs"), A1),
        ];
        let result = append_linked(
            "s",
            expected,
            &events,
            || {
                calls.borrow_mut().push("last".to_string());
                Ok(lasts.borrow_mut().next().expect("a scripted last revision"))
            },
            |group, revision, id| {
                let member = if id == B1 { "first" } else { "second" };
                calls
                    .borrow_mut()
                    .push(format!("link {group} {revision} {member}"));
                Ok(())
            },
            |pinned| {
                calls.borrow_mut().push(format!("write {pinned:?}"));
                writes.borrow_mut().next().expect("a scripted write")
            },
        );
        (result, calls.into_inner())
    }

    fn conflict() -> Result<Appended, Error> {
        Err(Error::Conflict {
            stream: "s".into(),
            expected: ExpectedRevision::Exact(3),
            actual: 4,
        })
    }

    #[test]
    fn the_link_is_written_before_the_events_it_names() {
        let (result, calls) = drive(
            ExpectedRevision::Any,
            vec![3],
            vec![Ok(Appended::all(vec![9, 10]))],
        );
        assert_eq!(result.unwrap().last(), Some(10));
        assert_eq!(
            calls,
            [
                "last",
                "link gc/a.rs 4 first",
                "link gc/a.rs 5 second",
                "write Exact(3)"
            ]
        );
    }

    #[test]
    fn an_any_append_that_loses_its_pinned_revision_re_reads_and_re_links() {
        let (result, calls) = drive(
            ExpectedRevision::Any,
            vec![3, 4],
            vec![conflict(), Ok(Appended::all(vec![11, 12]))],
        );
        assert_eq!(result.unwrap().last(), Some(12));
        assert_eq!(
            calls,
            [
                "last",
                "link gc/a.rs 4 first",
                "link gc/a.rs 5 second",
                "write Exact(3)",
                "last",
                "link gc/a.rs 5 first",
                "link gc/a.rs 6 second",
                "write Exact(4)"
            ]
        );
    }

    #[test]
    fn a_pinned_callers_conflict_is_the_callers_and_is_not_retried() {
        let (result, calls) = drive(ExpectedRevision::Exact(3), vec![3], vec![conflict()]);
        assert!(matches!(result, Err(Error::Conflict { actual: 4, .. })));
        assert_eq!(
            calls,
            [
                "last",
                "link gc/a.rs 4 first",
                "link gc/a.rs 5 second",
                "write Exact(3)"
            ]
        );
    }

    #[test]
    fn an_expectation_the_stream_does_not_meet_is_refused_before_anything_is_linked() {
        for (expected, last) in [
            (ExpectedRevision::Exact(2), 3),
            (ExpectedRevision::NoStream, 0),
        ] {
            let (result, calls) = drive(expected, vec![last], Vec::new());
            match result {
                Err(Error::Conflict {
                    stream,
                    expected: named,
                    actual,
                }) => {
                    assert_eq!((stream.as_str(), named, actual), ("s", expected, last));
                }
                other => panic!("{expected:?} over {last} must conflict: {other:?}"),
            }
            assert_eq!(calls, ["last"], "nothing is linked or written");
        }
        let (result, calls) = drive(
            ExpectedRevision::NoStream,
            vec![NO_STREAM],
            vec![Ok(Appended::all(vec![1, 2]))],
        );
        assert!(result.is_ok());
        assert_eq!(
            calls,
            [
                "last",
                "link gc/a.rs 0 first",
                "link gc/a.rs 1 second",
                "write NoStream"
            ]
        );
    }

    #[test]
    fn a_failed_revision_read_or_link_ends_the_append_before_the_write() {
        let failed = append_linked(
            "s",
            ExpectedRevision::Any,
            &[member(Some("gc/a.rs"))],
            || Err(Error::Backend("down".into())),
            |_, _, _| panic!("nothing is linked"),
            |_| panic!("nothing is written"),
        );
        assert!(matches!(failed, Err(Error::Backend(m)) if m == "down"));
        let failed = append_linked(
            "s",
            ExpectedRevision::Any,
            &[member(Some("gc/a.rs"))],
            || Ok(0),
            |_, _, _| Err(Error::Backend("link down".into())),
            |_| panic!("an unlinked recording is never written"),
        );
        assert!(matches!(failed, Err(Error::Backend(m)) if m == "link down"));
    }

    /// A group link as the lookup reads it: the id it reserves and the event its revision holds.
    fn link(
        linked: Option<&str>,
        holds: Option<(&str, u64)>,
    ) -> Result<GroupLink, kurrentdb::Error> {
        Ok((
            linked.map(str::to_string),
            holds.map(|(id, position)| {
                let mut event = member_id(Some("gc/a.rs"), id);
                event.position = position;
                event
            }),
        ))
    }

    #[test]
    fn the_lookup_answers_the_newest_link_whose_revision_holds_the_event_it_reserved() {
        let links = vec![
            link(Some(A1), None),           // a dangling link: its revision holds nothing
            link(Some(A1), Some((B1, 90))), // a stale link: its revision holds another write
            link(None, Some((A2, 80))),     // a record reserving no id
            link(Some(A2), Some((A2, 60))), // the answer
            Err(kurrentdb::Error::ResourceNotFound), // never pulled
        ];
        let head = newest_in_group(links).unwrap().unwrap();
        assert_eq!((head.position, head.type_.as_str()), (60, "X"));
        assert_eq!(
            head.meta.get(META_GROUP).map(String::as_str),
            Some("gc/a.rs")
        );
    }

    #[test]
    fn a_group_with_no_resolving_link_or_no_group_stream_has_no_member() {
        assert_eq!(newest_in_group(vec![link(Some(A1), None)]).unwrap(), None);
        assert_eq!(
            newest_in_group(vec![Err(kurrentdb::Error::ResourceNotFound)]).unwrap(),
            None
        );
        match newest_in_group(vec![
            link(Some(A1), None),
            Err(kurrentdb::Error::AccessDenied),
        ]) {
            Err(Error::Backend(msg)) => {
                assert_eq!(msg, "kurrentdb: latest in group: Access denied error")
            }
            other => panic!("a server failure must be a backend error, got {other:?}"),
        }
    }

    /// THE GROUP READ: the events the newest-first links name, past a position, in log order. A link
    /// holding another write is skipped wherever it stands, the scan ends at the first member at or
    /// before the position, 0 is before every one, one at position 0 included, and a server failure
    /// is an error, never a short answer.
    #[test]
    fn the_group_read_answers_the_members_past_a_position_in_log_order() {
        let links = || {
            [
                link(Some(A1), None),
                link(Some(B1), Some((B1, 90))),
                link(Some(A1), Some((A2, 60))), // stale: its revision holds an older member
                link(Some(A2), Some((A2, 60))),
                link(Some(A1), Some((A1, 0))),
            ]
        };
        let at = |links: Vec<_>, after| {
            let members = group_past(links, after).unwrap();
            members.iter().map(|e| e.position).collect::<Vec<_>>()
        };
        for (after, positions) in [
            (0, &[0, 60, 90][..]),
            (59, &[60, 90]),
            (60, &[90]),
            (89, &[90]),
            (90, &[]),
        ] {
            assert_eq!(at(links().into(), after), positions, "past {after}");
        }
        let unpulled = || link(None, None).map(|_| panic!("pulled past the first it had read"));
        let ends = links().into_iter().take(4);
        let ends = ends.chain(std::iter::once_with(unpulled));
        assert_eq!(group_past(ends, 60).unwrap().len(), 1);
        let unknown = vec![Err(kurrentdb::Error::ResourceNotFound)];
        assert!(at(unknown, 0).is_empty());
        let failed = [
            link(Some(B1), Some((B1, 90))),
            Err(kurrentdb::Error::AccessDenied),
        ];
        match group_past(failed, 0) {
            Err(Error::Backend(msg)) => {
                assert_eq!(msg, "kurrentdb: read group: Access denied error")
            }
            other => panic!("a server failure must be a backend error, got {other:?}"),
        }
    }

    #[test]
    fn the_last_revision_is_the_newest_records_and_a_missing_stream_has_none() {
        let read = [Ok(None), Ok(Some(7)), Ok(Some(6))]
            .into_iter()
            .chain(std::iter::from_fn(
                || -> Option<Result<Option<u64>, kurrentdb::Error>> {
                    panic!("the scan pulled a record past the newest one")
                },
            ));
        assert_eq!(newest_revision(read).unwrap(), 7);
        assert_eq!(newest_revision([Ok(Some(0))]).unwrap(), 0);
        assert_eq!(newest_revision(std::iter::empty()).unwrap(), NO_STREAM);
        assert_eq!(
            newest_revision([Err(kurrentdb::Error::ResourceNotFound)]).unwrap(),
            NO_STREAM
        );
        match newest_revision([Err(kurrentdb::Error::AccessDenied)]) {
            Err(Error::Backend(msg)) => {
                assert_eq!(msg, "kurrentdb: last revision: Access denied error")
            }
            other => panic!("a server failure must be a backend error, got {other:?}"),
        }
    }

    /// An in-memory server running the group-link protocol: one project stream, and its group
    /// links as `(group, revision, reserved id)` in the order they were written.
    #[derive(Default)]
    struct Server {
        stream: RefCell<Vec<Event>>,
        links: RefCell<Vec<(String, Revision, String)>>,
    }

    impl Server {
        fn last(&self) -> Revision {
            self.stream.borrow().len() as Revision - 1
        }

        /// `events` appended under `expected` through [`append_linked`], `stall` running after
        /// each read of the stream's last revision - where a slow writer loses the race.
        fn append(
            &self,
            expected: ExpectedRevision,
            events: &[Event],
            mut stall: impl FnMut(),
        ) -> Result<Appended, Error> {
            let events = with_ids(events);
            append_linked(
                "s",
                expected,
                &events,
                || {
                    let last = self.last();
                    stall();
                    Ok(last)
                },
                |group, revision, id| {
                    self.links
                        .borrow_mut()
                        .push((group.to_string(), revision, id.to_string()));
                    Ok(())
                },
                |pinned| {
                    let last = self.last();
                    if !pinned.admits(last) {
                        return Err(Error::Conflict {
                            stream: "s".into(),
                            expected: pinned,
                            actual: last,
                        });
                    }
                    let mut stream = self.stream.borrow_mut();
                    let mut positions = Vec::new();
                    for event in &events {
                        let mut event = event.clone();
                        event.revision = stream.len() as Revision;
                        event.position = 100 + stream.len() as Position;
                        positions.push(event.position);
                        stream.push(event);
                    }
                    Ok(Appended::all(positions))
                },
            )
        }

        /// What the lookup answers for `group`: its links newest first, each resolved to the
        /// event its revision holds.
        fn latest(&self, group: &str) -> Option<GroupHead> {
            let stream = self.stream.borrow();
            let links = self.links.borrow();
            newest_in_group(
                links
                    .iter()
                    .rev()
                    .filter(|(linked, _, _)| linked == group)
                    .map(|(_, revision, id)| {
                        Ok((Some(id.clone()), stream.get(*revision as usize).cloned()))
                    }),
            )
            .unwrap()
        }
    }

    fn generation(generation: &str) -> Event {
        member(Some("gc/a.rs")).with_meta("gen", generation)
    }

    /// THE STALE LINKER (spec 101): P reads the stream's end and stalls; Q records `gc/a.rs` at
    /// h3 and R at h4; P then links the revision it read - which now holds Q's older member of the
    /// SAME group - and its pinned write conflicts, so P's link is the group's newest and dangles
    /// onto Q's event. The lookup must still answer R's h4: a link answers only when its revision
    /// holds the very event it reserved.
    #[test]
    fn a_stale_linker_whose_write_conflicts_never_answers_an_older_member_of_its_group() {
        let server = Server::default();
        server
            .append(ExpectedRevision::Any, &vec![member(None); 5], || {})
            .unwrap();
        let mut raced = false;
        let stalled = server.append(ExpectedRevision::Exact(4), &[generation("h2")], || {
            if !std::mem::replace(&mut raced, true) {
                for gen in ["h3", "h4"] {
                    server
                        .append(
                            ExpectedRevision::Any,
                            &[generation(gen), generation(gen)],
                            || {},
                        )
                        .unwrap();
                }
            }
        });
        assert!(
            matches!(stalled, Err(Error::Conflict { actual: 8, .. })),
            "the stalled writer's pinned write conflicts: {stalled:?}"
        );
        assert_eq!(
            server
                .links
                .borrow()
                .iter()
                .map(|(_, revision, _)| *revision)
                .collect::<Vec<_>>(),
            [5, 6, 7, 8, 5],
            "the stalled writer's link is the newest, and names Q's first event"
        );
        let head = server.latest("gc/a.rs").expect("the group has a member");
        assert_eq!(
            (head.position, head.meta.get("gen").map(String::as_str)),
            (108, Some("h4")),
            "the newest member is R's last event"
        );

        // The same writer expecting `Any` re-reads, re-links and lands; the lookup then answers it.
        server
            .append(ExpectedRevision::Any, &[generation("h2")], || {})
            .unwrap();
        let head = server.latest("gc/a.rs").unwrap();
        assert_eq!(
            (head.position, head.meta.get("gen").map(String::as_str)),
            (109, Some("h2"))
        );
    }
}

/// The steps of a read of named types and of the linking ([`ByType`]) are pinned WITHOUT a server (spec
/// 243): what a read hands back whatever part of the log is linked, when and from where it links, and
/// that no order of two readers' calls, and no end a linking comes to, leaves a link twice, out of order
/// or missing below the mark.
#[cfg(test)]
mod type_links {
    use super::*;
    use std::collections::VecDeque;
    use std::ops::Range;
    use std::sync::Condvar;

    /// The project's stream.
    const OWN: &str = "proj-a-run";

    /// A record as the in-memory server holds it.
    #[derive(Clone)]
    struct Stored {
        stream: String,
        id: Uuid,
        event_type: String,
        data: Vec<u8>,
        custom_metadata: Vec<u8>,
        commit: u64,
        revision: u64,
    }

    impl<'a> From<&'a Stored> for Record<'a> {
        fn from(stored: &'a Stored) -> Self {
            Record {
                stream: &stored.stream,
                id: stored.id,
                event_type: &stored.event_type,
                data: &stored.data,
                custom_metadata: &stored.custom_metadata,
                created: SystemTime::UNIX_EPOCH,
                commit: stored.commit,
                revision: stored.revision,
            }
        }
    }

    /// The streams of an in-memory server, and what it was asked for.
    #[derive(Clone, Default)]
    struct Log {
        streams: BTreeMap<String, Vec<Stored>>,
        /// How many records it holds, each at the commit this was when it came.
        held: u64,
        /// How many records the forward reads of a project's stream passed over.
        passed: usize,
        /// How many appends it was asked for.
        appends: usize,
        /// Which of them, counted from 0, it refuses.
        refuses: Range<usize>,
        /// How many of them met another end than the one they expected.
        conflicts: usize,
        /// Whose call it takes next, where two readers share it ([`Reader::call`]).
        order: VecDeque<usize>,
        /// The readers that are done.
        done: Vec<usize>,
    }

    impl Log {
        /// A log whose own stream holds a record of each of `types`, in order, as an older rigger wrote it.
        fn of<'t>(types: impl IntoIterator<Item = &'t str>) -> Self {
            let mut log = Log::default();
            log.grow(OWN, types);
            log
        }

        /// A record of each of `types` lands on `stream`, in order, and no link.
        fn grow<'t>(&mut self, stream: &str, types: impl IntoIterator<Item = &'t str>) {
            for type_ in types {
                let data = format!(r#"{{"n":{}}}"#, self.held).into_bytes();
                self.put(stream, type_, Uuid::new_v4(), data, Envelope::default());
            }
        }

        fn put(&mut self, stream: &str, type_: &str, id: Uuid, data: Vec<u8>, envelope: Envelope) {
            let records = self.streams.entry(stream.to_string()).or_default();
            records.push(Stored {
                stream: stream.to_string(),
                id,
                event_type: type_.to_string(),
                data,
                custom_metadata: serde_json::to_vec(&envelope).unwrap(),
                commit: self.held,
                revision: records.len() as u64,
            });
            self.held += 1;
        }

        fn records(&self, stream: &str) -> &[Stored] {
            self.streams.get(stream).map_or(&[], Vec::as_slice)
        }

        /// One append as a server takes it: all of it, or none where it is refused or the stream ends
        /// elsewhere than expected.
        fn append(
            &mut self,
            stream: &str,
            expected: ExpectedRevision,
            events: &[Event],
        ) -> Result<(), Error> {
            self.appends += 1;
            if self.refuses.contains(&(self.appends - 1)) {
                return Err(Error::Backend("refused".into()));
            }
            let actual = self.records(stream).len() as Revision - 1;
            if !expected.admits(actual) {
                self.conflicts += 1;
                return Err(Error::Conflict {
                    stream: stream.to_string(),
                    expected,
                    actual,
                });
            }
            for event in events {
                let envelope = Envelope {
                    meta: event.meta.clone(),
                    ..Default::default()
                };
                let (id, data) = (event_id(&event.id), event.data.clone());
                self.put(stream, &event.type_, id, data, envelope);
            }
            Ok(())
        }

        /// What a read of `types` from `from` answers: the project's stream cut to them.
        fn cut(&self, from: Revision, types: &[&str]) -> Vec<Event> {
            let asked = self.records(OWN).iter().filter(|stored| {
                stored.revision as Revision >= from && types.contains(&&stored.event_type[..])
            });
            let events = asked.map(|stored| to_event(stored, &Filter::default()).unwrap());
            events.map(Option::unwrap).collect()
        }

        /// The revisions the links of `stream` name, in order.
        fn named(&self, stream: &str) -> Vec<Revision> {
            let links = self.records(stream).iter();
            links.map(|l| linked_revision(l.into()).unwrap()).collect()
        }

        /// The mark, once what it says is held true: the links of each type name its first records, each
        /// once, in order and by its id, and every one up to the mark; and no other stream is a type's.
        fn mark(&self, case: &str) -> Revision {
            let mark = self.named(&mark_stream(OWN)).last().copied();
            let mark = mark.unwrap_or(NO_STREAM);
            let mut of_type: BTreeMap<String, Vec<&Stored>> = BTreeMap::new();
            for stored in self.records(OWN) {
                let links = type_stream(OWN, &stored.event_type);
                of_type.entry(links).or_default().push(stored);
            }
            let linked = |stream: &&String| stream.starts_with(&type_stream(OWN, ""));
            for links in self.streams.keys().filter(linked) {
                assert!(of_type.contains_key(links), "{case}: {links}");
            }
            for (links, records) in of_type {
                let held: Vec<_> = (self.records(&links).iter())
                    .map(|l| {
                        (
                            linked_revision(l.into()).unwrap(),
                            linked_id(&l.custom_metadata),
                        )
                    })
                    .collect();
                let first: Vec<_> = (records.iter().take(held.len()))
                    .map(|r| (r.revision as Revision, Some(r.id.to_string())))
                    .collect();
                assert_eq!(held, first, "{case}: {links}");
                let marked = (records.iter()).filter(|r| r.revision as Revision <= mark);
                assert!(marked.count() <= held.len(), "{case}: {links} below {mark}");
            }
            mark
        }
    }

    /// An in-memory server that two readers may share, each call of theirs taken in the log's `order`.
    struct Server {
        log: Mutex<Log>,
        taken: Condvar,
    }

    /// One reader of a server.
    struct Reader<'a> {
        server: &'a Server,
        me: usize,
    }

    impl Reader<'_> {
        /// `asks` of the log, once every call ordered before this reader's next one was taken: a reader
        /// that is done has none left.
        fn call<T>(&self, asks: impl FnOnce(&mut Log) -> T) -> T {
            let mut log = self.server.log.lock().unwrap();
            while let Some(&next) = log.order.front() {
                if next == self.me {
                    log.order.pop_front();
                    break;
                }
                if log.done.contains(&next) {
                    log.order.pop_front();
                } else {
                    log = self.server.taken.wait(log).unwrap();
                }
            }
            let answer = asks(&mut log);
            self.server.taken.notify_all();
            answer
        }
    }

    impl Streams for Reader<'_> {
        type Stored = Stored;

        fn last(&self, stream: &str) -> Result<Option<Stored>, kurrentdb::Error> {
            Ok(self.call(|log| log.records(stream).last().cloned()))
        }

        fn forward(
            &self,
            stream: &str,
            from: Revision,
        ) -> impl Iterator<Item = Result<Stored, kurrentdb::Error>> {
            let records = self.call(|log| log.records(stream).to_vec());
            let records = records.into_iter().skip(from.max(0) as usize);
            records.map(|stored| {
                self.server.log.lock().unwrap().passed += 1;
                Ok(stored)
            })
        }

        fn links(
            &self,
            stream: &str,
            _: Revision,
        ) -> impl Iterator<Item = Result<(Stored, Option<Stored>), kurrentdb::Error>> {
            let resolved = |log: &Log, link: &Stored| {
                let at = linked_revision(link.into()).unwrap();
                let named = log.records(OWN).get(at as usize).cloned();
                Ok((link.clone(), named))
            };
            let links: Vec<_> = self.call(|log| {
                let links = log.records(stream).iter().rev();
                links.map(|link| resolved(log, link)).collect()
            });
            let unknown = links.is_empty();
            let unknown = unknown.then_some(Err(kurrentdb::Error::ResourceNotFound));
            links.into_iter().chain(unknown)
        }

        fn append_each(
            &self,
            appends: Vec<(String, ExpectedRevision, Vec<Event>)>,
        ) -> Result<(), Error> {
            let landed: Vec<_> = (appends.iter())
                .map(|(stream, expected, events)| {
                    self.call(|log| log.append(stream, *expected, events))
                })
                .collect();
            landed.into_iter().collect()
        }
    }

    impl Server {
        fn holding(log: Log) -> Self {
            Server {
                log: Mutex::new(log),
                taken: Condvar::new(),
            }
        }

        /// What the reader `me` is handed of `types` from `from`, which links once it has passed over
        /// `links_after` records.
        fn read_by(
            &self,
            me: usize,
            links_after: usize,
            from: Revision,
            types: &[&str],
        ) -> Result<Vec<Event>, kurrentdb::Error> {
            let server = &Reader { server: self, me };
            let by_type = ByType {
                server,
                stream: OWN,
                links_after,
            };
            by_type.read(from, types)
        }
    }

    impl Log {
        /// What one read of `types` from `from` answers, and how many records of the project's stream it
        /// passed over outside its links; the log is then as the read left it.
        fn read(
            &mut self,
            links_after: usize,
            from: Revision,
            types: &[&str],
        ) -> (Result<Vec<Event>, String>, usize) {
            self.passed = 0;
            let server = Server::holding(std::mem::take(self));
            let read = server.read_by(0, links_after, from, types);
            *self = server.log.into_inner().unwrap();
            (read.map_err(|e| e.to_string()), self.passed)
        }

        /// The log once its records are linked, in as many appends as the server takes before it refuses.
        fn linked_by(mut self, appends: usize) -> Self {
            self.refuses = self.appends + appends..usize::MAX;
            self.read(1, 0, &["A"]).0.unwrap();
            self.refuses = 0..0;
            self
        }
    }

    /// `count` records, mostly of type A, each third one a B.
    fn grown(count: usize) -> impl Iterator<Item = &'static str> {
        (0..count).map(|n| if n % 3 == 2 { "B" } else { "A" })
    }

    #[test]
    fn a_types_links_and_the_mark_stand_in_streams_named_for_the_projects() {
        let own = "proj-x-rigger";
        assert_eq!(
            type_stream(own, "DecisionMade"),
            "rigger-type/proj-x-rigger/DecisionMade"
        );
        assert_eq!(mark_stream(own), "rigger-typed/proj-x-rigger");
    }

    /// WHEN A READ LINKS: once it has passed over 100 records after the mark, all of them from right
    /// after it, and a read after it passes over none. Each row is how many records stand after the mark,
    /// how far past the mark the read is asked from and whether it links; over a log with no mark, whose
    /// mark is before its first record, and over one with a mark, twice over.
    #[test]
    fn a_read_links_the_stretch_after_the_mark_once_it_has_passed_over_a_hundred_records() {
        for (after, past, links) in [
            (99, 0, false),
            (99, 1, false),
            (100, -1, true),
            (100, 0, true),
            (100, 1, true),
            (100, 2, false),
            (101, 2, true),
            (101, 3, false),
        ] {
            let mut log = Log::default();
            for before in [0, after] {
                let case = format!("{after} after {before}, from {past} past the mark");
                log.grow(OWN, grown(after));
                let mark = before as Revision - 1;
                assert_eq!(log.mark(&case), mark, "{case}: premise");
                let from = mark + past;
                let asked = after - (past.max(1) - 1) as usize;
                let (read, passed) = log.read(LINKED_AFTER, from, &["B"]);
                assert_eq!(read.unwrap(), log.cut(from, &["B"]), "{case}");
                // One from later than right after the mark reads on from the mark itself.
                let again = if links && past > 1 { after } else { 0 };
                assert_eq!(passed, asked + again, "{case}");

                let marked = if links {
                    mark + after as Revision
                } else {
                    mark
                };
                assert_eq!(log.mark(&case), marked, "{case}");
                let appends = log.appends;
                let (read, passed) = log.read(LINKED_AFTER, from, &["B"]);
                assert_eq!(read.unwrap(), log.cut(from, &["B"]), "{case}");
                assert_eq!(passed, if links { 0 } else { asked }, "{case}");
                assert_eq!(log.appends, appends, "{case}");
                if !links {
                    break;
                }
            }
        }
    }

    /// A linking goes 1,000 records at a time, moving the mark after each, and the rest at its end.
    #[test]
    fn a_log_is_linked_a_thousand_records_at_a_time() {
        for (records, marks) in [
            (1_000, &[999][..]),
            (1_001, &[999, 1_000]),
            (2_500, &[999, 1_999, 2_499]),
        ] {
            let mut log = Log::of(grown(records));
            let (_, passed) = log.read(LINKED_AFTER, 0, &["A"]);
            assert_eq!(passed, records, "one pass over the stream");
            assert_eq!(log.named(&mark_stream(OWN)), marks);
            assert_eq!(log.mark("linked"), records as Revision - 1);
        }
    }

    /// THE SAME ANSWERS: whatever part of a log is linked, a read from each revision hands back the
    /// project's stream from there cut to the types asked, whole, whether or not it links, and so does
    /// the read after it.
    #[test]
    fn a_read_hands_back_the_stream_from_its_revision_cut_to_its_types_whatever_is_linked() {
        let types = ["A", "B", "A", "C", "B", "A"];
        let linked = || Log::of(types).linked_by(4);
        let with = |mut log: Log, stream: &str| {
            log.grow(stream, types);
            log
        };
        let mut shared = Log::default();
        for stream in ["proj-b-run", OWN, "proj-b-run", OWN] {
            shared.grow(stream, types);
        }
        // The mark of a slower reader, moved back after a quicker one's.
        let mut moved_back = with(linked(), OWN).linked_by(4);
        let back = link_event(OWN, 2, &moved_back.records(OWN)[2].id.to_string());
        let any = ExpectedRevision::Any;
        moved_back.append(&mark_stream(OWN), any, &[back]).unwrap();
        for (log, mark, case) in [
            (Log::default(), -1, "an empty log"),
            (Log::of(types), -1, "one with no links"),
            (linked(), 5, "one linked whole"),
            (with(linked(), OWN), 5, "one linked in part"),
            (Log::of(types).linked_by(2), -1, "links and no mark yet"),
            (
                with(with(linked(), OWN).linked_by(1), OWN),
                5,
                "links past the mark, and an older rigger's records after them",
            ),
            (moved_back, 2, "a mark that says less than is true"),
            (shared.clone(), -1, "two projects, none linked"),
            (with(shared.linked_by(4), OWN), 11, "two, one linked"),
        ] {
            assert_eq!(log.mark(case), mark, "{case}: premise");
            let end = log.records(OWN).len() as Revision;
            for links_after in [1, 4, LINKED_AFTER] {
                for from in -1..=end + 1 {
                    for asked in [&["A"][..], &["B", "C"], &["C", "A", "C"], &["Never"], &[]] {
                        let case = format!("{case}: {asked:?} from {from}, linking {links_after}");
                        let mut log = log.clone();
                        for read in ["first", "second"] {
                            let (handed, _) = log.read(links_after, from, asked);
                            assert_eq!(handed.unwrap(), log.cut(from, asked), "{read}, {case}");
                            assert!(log.mark(&case) >= mark, "{case}");
                        }
                    }
                }
            }
        }
    }

    /// A LINKING THAT ENDS ANYWHERE: with the appends from any one on refused, as where the reader was
    /// stopped there, or any one of them alone, the read answers as it does, the record reads the same,
    /// and the next read links the rest. So for a read from before the mark's place and one from later.
    #[test]
    fn a_linking_stopped_after_any_append_leaves_the_record_as_it_reads_and_the_next_finishes_it() {
        // A type met at each step, one at each but the last, and one in the middle alone.
        let types = (0..2_100).map(|n| match n {
            1_500 => "C",
            n if n % 3 == 2 && n < 2_000 => "B",
            _ => "A",
        });
        let whole = Log::of(types);
        // A, B and the mark; A, B, C and the mark; A and the mark.
        const APPENDS: usize = 9;
        let asked = ["B", "C"];
        for from in [0, 1_200] {
            let alone = (0..APPENDS).map(|at| at..at + 1);
            for refuses in (0..=APPENDS).map(|at| at..usize::MAX).chain(alone) {
                let case = format!("from {from}, refusing {refuses:?}");
                let mut log = whole.clone();
                log.refuses = refuses.clone();
                let (read, _) = log.read(LINKED_AFTER, from, &asked);
                assert_eq!(read.unwrap(), log.cut(from, &asked), "{case}");
                let mark = match refuses.start {
                    0..3 => NO_STREAM,
                    3..7 => 999,
                    7..9 => 1_999,
                    _ => 2_099,
                };
                assert_eq!(log.mark(&case), mark, "{case}");

                log.refuses = 0..0;
                let (read, _) = log.read(LINKED_AFTER, 0, &asked);
                assert_eq!(read.unwrap(), log.cut(0, &asked), "{case}");
                assert_eq!(log.mark(&case), 2_099, "{case}");
                let linked = type_stream(OWN, "A");
                assert_eq!(log.records(&linked).len(), log.cut(0, &["A"]).len());
            }
        }
    }

    /// TWO READERS AT ONCE, one of them from a later revision, each linking the same records, with their
    /// calls taken in every order there is: both answer rightly, no link stands twice or out of order,
    /// and the next read finds every record linked or links it.
    #[test]
    fn two_readers_that_link_at_once_answer_rightly_and_leave_each_link_once_in_every_order() {
        let log = Log::of(["A", "B", "B", "A"]);
        // Each reads the mark and the stream, where the links of both types end, and appends to both and
        // then the mark; the later one reads the stream again, from the mark.
        let readers = [(0, 7), (2, 8)];
        for (me, (from, calls)) in readers.into_iter().enumerate() {
            let mut alone = log.clone();
            alone.order = VecDeque::from(vec![me; 99]);
            let server = Server::holding(alone);
            server.read_by(me, 1, from, &["B"]).unwrap();
            let order = &server.log.lock().unwrap().order;
            assert_eq!(99 - order.len(), calls, "premise: the calls of reader {me}");
        }
        let calls = readers.map(|(_, calls)| calls).iter().sum::<usize>();
        let orders =
            (0..1_u32 << calls).filter(|order| order.count_ones() as usize == readers[1].1);
        let mut conflicts = 0;
        for order in orders {
            let mut log = log.clone();
            log.order = (0..calls)
                .map(|call| (order >> call & 1) as usize)
                .collect();
            let case = format!("{:?}", log.order);
            let server = Server::holding(log);
            let read = |me: usize| {
                let read = server.read_by(me, 1, readers[me].0, &["B"]);
                server.log.lock().unwrap().done.push(me);
                server.taken.notify_all();
                read.unwrap()
            };
            let (first, later) = std::thread::scope(|scope| {
                let later = scope.spawn(|| read(1));
                (read(0), later.join().unwrap())
            });
            let mut log = server.log.into_inner().unwrap();
            assert_eq!(first, log.cut(0, &["B"]), "{case}");
            assert_eq!(later, log.cut(2, &["B"]), "{case}");
            log.mark(&case);
            conflicts += log.conflicts;
            log.order.clear();
            assert_eq!(log.read(1, 0, &["B"]).0.unwrap(), first, "{case}");
            assert_eq!(log.mark(&case), 3, "{case}");
        }
        assert!(conflicts > 0, "premise: in some order one was quicker");
    }

    /// A RECORD THAT DOES NOT OPEN fails the reads that hand it over, naming the first of them, and no
    /// other: one pulled only to be linked, or to find where a read of links ends, is not opened. What
    /// such a read passed over before it failed is linked all the same.
    #[test]
    fn a_damaged_record_is_linked_unopened_and_fails_the_reads_that_hand_it_over_alone() {
        let start = TYPE_SPAWN_REQUESTED;
        let mut log = Log::of(grown(120));
        for id in [1, 2] {
            let envelope = Envelope {
                zstd: true,
                ..Default::default()
            };
            let id = Uuid::from_u128(id);
            log.put(OWN, start, id, b"{}".to_vec(), envelope);
            log.grow(OWN, ["A", start]);
        }
        let fails = |log: &mut Log, from, id, at| {
            let (read, _) = log.read(LINKED_AFTER, from, &[start, "B"]);
            let said = read.unwrap_err();
            let named = format!("the {start} {} at revision {at} of", Uuid::from_u128(id));
            assert!(said.contains(&named), "{said}");
        };
        fails(&mut log, 0, 1, 120);
        assert_eq!(log.mark("passed over by the read that failed"), 120);
        let (read, _) = log.read(1, 0, &["A"]);
        assert_eq!(read.unwrap(), log.cut(0, &["A"]));
        assert_eq!(log.mark("linked by the read of another type"), 125);
        for (from, id, at) in [(0, 1, 120), (120, 1, 120), (121, 2, 123), (123, 2, 123)] {
            fails(&mut log, from, id, at);
        }
        let (read, _) = log.read(LINKED_AFTER, 124, &[start]);
        assert_eq!(read.unwrap(), log.cut(124, &[start]));
    }
}
