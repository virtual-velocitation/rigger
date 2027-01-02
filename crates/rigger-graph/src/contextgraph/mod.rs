//! The context graph's sqlite adapter: the `Projector` that folds the event log into
//! bi-temporal node and edge tables ([`sqlite`]), and the payload shapes only its fold
//! (`sqlite::event_fold`) reads. The model, the `RecordFold` interface and the query engine live in
//! `rigger-domain`'s `contextgraph`, re-exported here so the fold names them by their historical
//! paths.

// The sqlite projector is the concrete adapter Design names as `store`-gated, so it is excluded
// from the `core` lane (same predicate as every other store-gated module - see the root
// `lib.rs`'s own doc).
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod sqlite;

#[cfg(any(feature = "store", not(feature = "core")))]
use serde::de::DeserializeOwned;
#[cfg(any(feature = "store", not(feature = "core")))]
use serde::Deserialize;

#[cfg(any(feature = "store", not(feature = "core")))]
use crate::eventstore::{Event, EventStore, TypeSelection};
#[cfg(any(feature = "store", not(feature = "core")))]
use crate::spawn::{unit_role_of, META_SPAWN};
pub use rigger_domain::contextgraph::*;
#[cfg(any(feature = "store", not(feature = "core")))]
use rigger_domain::{
    code_view::Head,
    run::{
        self,
        accounts::PartKind,
        part_accounts::{parts, Refusal},
    },
};

#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Deserialize)]
struct DecisionMade {
    id: String,
    #[serde(default)]
    summary: String,
    #[serde(default, deserialize_with = "referenced_ids")]
    governs: Vec<String>,
    #[serde(default)]
    supersedes: String,
}
// De-noise (spec 43): the FileTouched / GateVerdict / UnitStarted fold DTOs are gone. Their fold
// arms project only harness machinery (agent/unit/gate nodes and TOUCHES/ASSIGNED_TO/BLOCKS/
// GATED_BY edges), which the graph no longer models - so those arms are now graph no-ops that
// deserialize nothing. The events themselves stay in the log, read by metrics and the run-tree.
#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Deserialize)]
struct UnitIntegrated {
    // The conductor emits UNIT_INTEGRATED with an `id` key (`{"id": <unit>, "commit": ...}`),
    // unlike UNIT_STARTED which redundantly carries both `id` and `unit`. Accept `id` as an
    // alias so this fold parses what production actually records; without it the fold fails to
    // deserialize every real event and its disposition-expiry effect is dead in production. Only
    // the unit id is read (to drive disposition-expiry); the commit is not projected (de-noise).
    #[serde(alias = "id")]
    unit: String,
}
#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Deserialize)]
struct AliasUnresolved {
    mention: String,
}
#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Deserialize)]
struct LessonLearned {
    id: String,
    #[serde(default)]
    summary: String,
    #[serde(default, deserialize_with = "referenced_ids")]
    about: Vec<String>,
    #[serde(default, deserialize_with = "referenced_file")]
    file: Option<String>,
}
#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Deserialize)]
struct ReviewFinding {
    id: String,
    #[serde(default)]
    by: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    summary: String,
    #[serde(default, deserialize_with = "referenced_ids")]
    about: Vec<String>,
    #[serde(default, deserialize_with = "referenced_file")]
    file: Option<String>,
    /// The reviewer's sign-off mark, judged here as a bool so a mistyped one is refused at emit;
    /// the fold does not read it, the peers ranking does.
    #[serde(default, rename = "sign_off")]
    _sign_off: bool,
}

/// A record's references - a decision's `governs`, a lesson's or finding's `about` - each read as
/// the node id it names ([`query::referenced_id`]): a reference citing lines of a file folds onto
/// that file's node, so every reader seeding by the file reaches the record.
#[cfg(any(feature = "store", not(feature = "core")))]
fn referenced_ids<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Vec::<String>::deserialize(d)?
        .iter()
        .map(|r| query::referenced_id(r).to_string())
        .collect())
}

/// A lesson's or finding's `file`, the location it names beside or in place of `about`, read as
/// the node id it names as each `about` reference is ([`referenced_ids`]), so a file cited with a
/// line (`path:line`) folds onto that file's node; an empty one names nothing.
#[cfg(any(feature = "store", not(feature = "core")))]
fn referenced_file<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(d)?
        .filter(|f| !f.is_empty())
        .map(|f| query::referenced_id(&f).to_string()))
}

/// Every location a lesson or finding names: each `about` reference, then its `file`. The fold
/// ties the record ABOUT each one (`sqlite::event_fold`), and the emit guard refuses a record naming none
/// ([`check_emit`]).
#[cfg(any(feature = "store", not(feature = "core")))]
fn locations<'a>(
    about: &'a [String],
    file: &'a Option<String>,
) -> impl Iterator<Item = &'a String> {
    about.iter().chain(file)
}

/// Checks that `data` has the payload shape the fold reads for an event of type `type_`, by
/// deserializing it into the fold's own payload type: the one shape definition, so the check can
/// never drift from what the fold applies. It answers for every type whose payload the fold reads,
/// so it is the one judge of a payload the fold deterministically rejects: the emit guard every
/// emit surface runs ([`check_emit`]) calls it BEFORE appending, so such an event never reaches the
/// log through one, and a rebuild passes over the events it rejects - any other fold failure is
/// the store's, not the payload's. The error names the offending field and the shape expected;
/// a type whose payload the fold does not read passes unchecked. Two callers read it: the emit
/// guard, which every emit surface reaches it through - `rigger emit` and the `rigger_emit` tool,
/// and the conductor's in-process agent emit; and a fold pass, for the cause it passes a rejected
/// payload over with ([`sqlite::log_position::rejection`]). It compiles in the store lane, as the emit guard and
/// the fold (`sqlite::event_fold`) do.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn check_fold_payload(type_: &str, data: &[u8]) -> Result<(), String> {
    // The fold parses with `serde_json::from_slice`, which also refuses bytes trailing the value,
    // so the judge ends the same parse the same way.
    fn shape<T: DeserializeOwned>(type_: &str, data: &[u8]) -> Result<(), String> {
        let mut de = serde_json::Deserializer::from_slice(data);
        serde_path_to_error::deserialize::<_, T>(&mut de)
            .map_err(|e| {
                let why = e.inner().to_string().replace("a sequence", "an array");
                match path_field(e.path()) {
                    None => format!("{type_} payload: {why}"),
                    Some(field) => format!("{type_} payload field `{field}`: {why}"),
                }
            })
            .and_then(|_| de.end().map_err(|e| format!("{type_} payload: {e}")))
    }
    match type_ {
        TYPE_DECISION_MADE => shape::<DecisionMade>(type_, data),
        TYPE_LESSON_LEARNED => shape::<LessonLearned>(type_, data),
        TYPE_REVIEW_FINDING => shape::<ReviewFinding>(type_, data),
        TYPE_UNIT_INTEGRATED => shape::<UnitIntegrated>(type_, data),
        TYPE_CODE_ENTITY_EXTRACTED => shape::<CodeEntityExtracted>(type_, data),
        TYPE_EDGE_INFERRED => shape::<EdgeInferred>(type_, data),
        TYPE_DOC_CONCEPT_EXTRACTED => shape::<DocConceptExtracted>(type_, data),
        TYPE_DOC_LINK_EXTRACTED => shape::<DocLinkExtracted>(type_, data),
        TYPE_ALIAS_DEFINED => shape::<AliasDefined>(type_, data),
        TYPE_ALIAS_UNRESOLVED => shape::<AliasUnresolved>(type_, data),
        TYPE_COMMUNITY_ASSIGNED => shape::<CommunityAssigned>(type_, data),
        TYPE_CONCEPT_DERIVED => shape::<ConceptDerived>(type_, data),
        TYPE_CONCEPT_REALIZED => shape::<ConceptRealized>(type_, data),
        // A ledger entry of perception is judged by the one parse its fold reads it with.
        rigger_domain::retention::TYPE_GENERATION_INGESTED => {
            rigger_domain::retention::GenerationIngested::parse(data).map(drop)
        }
        _ => Ok(()),
    }
}

/// THE EMIT GUARD: what every emit surface runs on an event, built with its stamps, before
/// appending it to `stream` - `rigger emit` and the `rigger_emit` tool, and the conductor's
/// in-process emit callback - so no surface lands what another refuses. It refuses a payload that is
/// no JSON object, whose id no by-id read would find though the fold reads an array by position,
/// then one the fold cannot apply ([`check_fold_payload`]), which would sit in the log passed over by every
/// fold, then a lesson or finding naming no location ([`refuse_a_record_naming_no_location`]),
/// then a decision carrying a message to other orchestrators or a choice to listen, whoever emits it
/// ([`rigger_domain::messages::refuse_emit`]),
/// then a decision whose `account` is malformed, blank, or not its piece's writer's or its run's
/// check-in's, or, of a correction, the owner's, or whose answers about files or accounts of parts of the
/// project cannot be read, and a decision an agent made that would end a correction of his
/// ([`rigger_domain::run::accounts::refuse_emit`]),
/// then a decision whose `landed` is malformed, a run's agent's or of a run whose landing is never read
/// ([`rigger_domain::run::landing::refuse_emit`]),
/// then a decision whose `owed` is malformed or leaves a field empty, and a record a run's spawn
/// wrote that takes or closes an obligation that is not its own, opens a closed one again, says something
/// else under its own open one's id, or is an account carrying `owed`
/// ([`rigger_domain::obligations::refuse_emit`]),
/// then a question about a spec that lacks a part, rules something, takes the id of a decision,
/// lesson or finding that is no question, restates a question an answer stands for, or, from a
/// run's spawn, takes an earlier run's question's id, an answer to one that a run's spawn wrote,
/// that lacks a part, claims or rules something, takes the id of any record, names no question, hands
/// the owner a question an answer stands for, or is another's while an answer of the owner's stands,
/// and a claim on one already asked that names no question, rules something or takes the id of any
/// record ([`rigger_domain::questions::refuse_emit`]),
/// then a record whose id another author's kept record holds ([`refuse_another_authors_id`]), then an
/// account of a part that names a member of none, or of several, or the part of another
/// ([`run::part_accounts::parts::recorded`]), and last an account that says something of a file or a part whose
/// correction by the owner exists for its writer and does not name that, or that names one where another thing,
/// or nothing, does ([`run::part_accounts::refuse_unseen`]), the one refusal that says of each such entry what
/// exists and whether the id it names was ever a correction of that ([`Refusal::unseen`]). A
/// stamped emit of one of the three record types reads the run once ([`run::read::read_run`]),
/// and the account, obligation, question and id steps all judge over that read, the id step beside every
/// run's start, which it reads only where another author's record has the id, since one of another
/// clone's newest run holds it too (spec 215). A question that is whole
/// and rules nothing, stamped or not, also reads the records its id holds, and an unstamped one
/// whose id a question holds then reads the run as well; an unstamped answer that is whole and
/// rules nothing, and a claim on a question already asked that names one and rules nothing, stamped
/// or not, read those of its own id and of the question's it names
/// ([`run::read::read_records`]), and one that hands its question to the owner or is not his own then reads the run as well. A landing reads every run's start. Any other emit reads nothing. The error reads "refusing to
/// emit ..."; each surface prefixes its own name.
///
/// Of an account it refuses nothing of that answers about files, it records with each answer which account of
/// that file, or which correction of the owner's, existed for its writer
/// ([`run::accounts::say_what_existed`]), as `line` shows what of every run's work is on the main line and what
/// the writer's tree renamed; that one emit reads what every run told of those files besides
/// ([`run::part_accounts::existing`]). So of one that tells what parts of the
/// project are for, with the members each group and concept has ([`run::accounts::say_of_parts`]) in the
/// writer's tree, what its work added included ([`run::part_accounts::parts::Tree`]), by the graph, which
/// `head` opens for that emit alone; where it cannot be read the emit is taken and says so.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn check_emit(
    store: &dyn EventStore,
    stream: &str,
    event: &mut Event,
    line: &dyn run::part_accounts::MainLine,
    head: &dyn Fn() -> Result<Head, String>,
) -> Result<(), Refusal> {
    if !serde_json::from_slice::<serde_json::Value>(&event.data).is_ok_and(|data| data.is_object())
    {
        let why = format!(
            "refusing to emit: {} payload: not a JSON object",
            event.type_
        );
        return Err(why.into());
    }
    check_fold_payload(&event.type_, &event.data).map_err(|e| format!("refusing to emit: {e}"))?;
    refuse_a_record_naming_no_location(event)?;
    rigger_domain::messages::refuse_emit(event)?;
    let starts = || {
        let starts = TypeSelection::Only(&[run::TYPE_RUN_STARTED]);
        let starts = store.read_stream_typed(stream, 0, starts);
        starts.map_err(|e| e.to_string())
    };
    let stamped =
        seat(event).filter(|_| run::read::CARRY_OVER_TYPES.contains(&event.type_.as_str()));
    let read_run = || run::read::read_run(store, stream).map_err(|e| e.to_string());
    let read = stamped
        .map(|emitter| read_run().map(|events| (emitter, events)))
        .transpose()?;
    let run = read.as_ref().map(|(_, events)| &events[..]);
    run::accounts::refuse_emit(event, run)?;
    run::landing::refuse_emit(event, starts)?;
    rigger_domain::obligations::refuse_emit(event, run)?;
    let held = |id: &str| run::read::read_records(store, stream, id).map_err(|e| e.to_string());
    rigger_domain::questions::refuse_emit(event, run, held, read_run)?;
    // An account is a run's spawn's, so what it says is of the run read; a correction answers nothing here.
    let (answers, told) = (
        run::accounts::answers_of(event),
        run::accounts::parts_of(event),
    );
    let writer = (!answers.is_empty() || !told.is_empty())
        .then(|| run::part_accounts::Writer::of(line, run.unwrap_or_default()));
    if let Some((emitter, events)) = read {
        refuse_another_authors_id(&emitter, event, events, starts)?;
    }
    let Some(writer) = writer else {
        return Ok(());
    };
    let has_members = told.iter().any(|one| one.of != PartKind::System);
    let head = has_members.then(head).and_then(Result::ok);
    let tree = head.as_ref().and_then(parts::Tree::of);
    let graph = tree.as_ref().map(parts::Tree::parts);
    let recorded = match told.is_empty() {
        true => Vec::new(),
        false => {
            let recorded = parts::recorded(store, stream, line, &writer, graph.as_ref(), &told);
            let recorded = recorded.map_err(|e| e.to_string())?;
            recorded.map_err(|why| run::accounts::refuse_parts(event, &why))?
        }
    };
    let paths: Vec<&str> = answers.iter().map(|answer| &*answer.path).collect();
    let exists = match paths.is_empty() {
        true => Vec::new(),
        false => run::part_accounts::existing(store, stream, line, &writer, &paths)
            .map_err(|e| e.to_string())?,
    };
    let of_files = answers.iter().zip(&exists);
    let of_files = of_files.map(|(answer, exists)| {
        let path = rigger_domain::prompt_surface::debug_escaped(&answer.path);
        (path, answer.correction.as_deref(), exists)
    });
    let of_parts = told.iter().zip(&recorded);
    let of_parts = of_parts.map(|(part, (_, exists))| {
        let named = rigger_domain::prompt_surface::debug_escaped(&part.named());
        (named, part.correction.as_deref(), exists)
    });
    let was_his = |at: usize, id: &str| {
        let was = match at.checked_sub(paths.len()) {
            None => {
                let path = paths[at];
                run::part_accounts::was_corrected_by(store, stream, line, &writer, path, id)
            }
            Some(at) => {
                let (graph, told) = (graph.as_ref(), &told[at]);
                parts::was_corrected_by(store, stream, line, &writer, graph, told, id)
            }
        };
        was.map_err(|e| e.to_string())
    };
    run::part_accounts::refuse_unseen(event, of_files.chain(of_parts), was_his)?;
    let recorded: Vec<_> = (recorded.into_iter())
        .map(|(members, exists)| (members, exists.existed()))
        .collect();
    run::accounts::say_of_parts(event, &recorded);
    run::accounts::say_what_existed(event, |path| {
        let at = paths.iter().position(|of| *of == path);
        at.map_or_else(Default::default, |at| exists[at].existed())
    });
    Ok(())
}

/// The `{unit}/{role}` seat of `event`'s [`META_SPAWN`] stamp ([`unit_role_of`]), the attempt
/// left out; `None` for an unstamped event, the operator's.
#[cfg(any(feature = "store", not(feature = "core")))]
fn seat(event: &Event) -> Option<String> {
    event
        .meta
        .get(META_SPAWN)
        .filter(|s| !s.is_empty())
        .map(|s| unit_role_of(s).to_string())
}

/// Refuse a lesson or finding that names no location - an empty `about` and no `file`
/// ([`locations`]) - since no read of the graph, each seeded by a file or a node, reaches it. The
/// refusal is the emit guard's alone: [`check_fold_payload`] accepts such a payload, so a rebuild
/// still folds every one the log already holds as a node. It runs on a payload
/// [`check_fold_payload`] has just accepted, so its parse of the fold's own type succeeds.
#[cfg(any(feature = "store", not(feature = "core")))]
fn refuse_a_record_naming_no_location(event: &Event) -> Result<(), String> {
    let record =
        match event.type_.as_str() {
            TYPE_LESSON_LEARNED => serde_json::from_slice::<LessonLearned>(&event.data)
                .map(|l| (l.id, l.about, l.file)),
            TYPE_REVIEW_FINDING => serde_json::from_slice::<ReviewFinding>(&event.data)
                .map(|f| (f.id, f.about, f.file)),
            _ => return Ok(()),
        };
    let (id, about, file) = record.map_err(|e| format!("refusing to emit: {e}"))?;
    if locations(&about, &file).any(|at| !at.is_empty()) {
        return Ok(());
    }
    Err(format!(
        "refusing to emit {typ} {id:?}: it names no location, so no read of the graph reaches it \
         - list the files or node ids it is about in `about`",
        typ = event.type_,
    ))
}

/// Refuse a record whose id a kept record of ANOTHER author holds ([`run::kept_holder`]): the
/// graph keeps one node per record id, so landing it would leave the holder reachable only by
/// reading the log. The author is the `{unit}/{role}` seat of the [`META_SPAWN`] stamp
/// ([`seat`]), so a unit's role re-emitting its own record across attempts and respawns is the
/// update path, the later record winning. [`check_emit`] calls it only for a stamped emit of one
/// of the three record types, the `emitter` seat, over the run it read once; `starts` answers every
/// run's start, by which a record of another run than the newest is kept, and is asked only where
/// another author's record has the id. An unstamped emit -
/// the operator's - is never refused, while an unstamped holder is another author to every
/// stamped emit.
#[cfg(any(feature = "store", not(feature = "core")))]
fn refuse_another_authors_id(
    emitter: &str,
    event: &Event,
    events: Vec<Event>,
    starts: impl FnOnce() -> Result<Vec<Event>, String>,
) -> Result<(), String> {
    let Some(id) = run::graph_node_id(event) else {
        return Ok(());
    };
    let anothers = |e: &Event| seat(e).as_deref() != Some(emitter);
    if !(events.iter()).any(|e| anothers(e) && run::graph_node_id(e).as_ref() == Some(&id)) {
        return Ok(());
    }
    let events = run::read::merged_by_position(events, starts()?);
    let Some(holder) = run::kept_holder(&events, &id).filter(|holder| anothers(holder)) else {
        return Ok(());
    };
    Err(format!(
        "refusing to emit {typ} {id:?} as {emitter}: the {held} at position {pos}, recorded by \
         {author}, holds that id, and the graph keeps one record per id, so this one would hide \
         it. Pick a new id; a DecisionMade that replaces that record names it in `supersedes`.",
        typ = event.type_,
        held = holder.type_,
        pos = holder.position,
        author = seat(holder).as_deref().unwrap_or("an unstamped emit"),
    ))
}

#[cfg(all(test, any(feature = "store", not(feature = "core"))))]
mod tests {
    use super::*;

    /// Every type whose payload the fold reads has its payload judged - so a rebuild passes over
    /// the events whose payload the fold rejects, a ledger entry of perception among them - and a
    /// type whose payload the fold does not read passes unchecked.
    #[test]
    fn every_type_whose_payload_the_fold_reads_is_judged_and_no_other() {
        let judged = [
            TYPE_DECISION_MADE,
            TYPE_LESSON_LEARNED,
            TYPE_REVIEW_FINDING,
            TYPE_UNIT_INTEGRATED,
            TYPE_CODE_ENTITY_EXTRACTED,
            TYPE_EDGE_INFERRED,
            TYPE_DOC_CONCEPT_EXTRACTED,
            TYPE_DOC_LINK_EXTRACTED,
            TYPE_ALIAS_DEFINED,
            TYPE_ALIAS_UNRESOLVED,
            TYPE_COMMUNITY_ASSIGNED,
            TYPE_CONCEPT_DERIVED,
            TYPE_CONCEPT_REALIZED,
            rigger_domain::retention::TYPE_GENERATION_INGESTED,
        ];
        assert_eq!(
            judged
                .iter()
                .map(|t| check_fold_payload(t, b"not json"))
                .collect::<Vec<_>>(),
            judged
                .iter()
                .map(|t| Err(format!("{t} payload: expected ident at line 1 column 2")))
                .collect::<Vec<_>>(),
            "each is refused, naming its type"
        );
        // One object carrying every field any judged type requires, so each type accepts it -
        // and the same object followed by trailing bytes, which the fold's own parse
        // (`serde_json::from_slice`) rejects, so the judge must too.
        let every_field = br#"{"id":"i","mention":"m","file":"f","name":"n","kind":"k","line":1,"from":"a","to":"b","rel":"r","alias":"a","canonical":"c","node":"n","community":"c","concept":"c","prefix":"gc","generation":"h1","blob":"","excluded":false}"#;
        let trailing = [&every_field[..], b" x"].concat();
        assert_eq!(
            judged
                .iter()
                .map(|t| (
                    check_fold_payload(t, every_field),
                    check_fold_payload(t, &trailing)
                ))
                .collect::<Vec<_>>(),
            judged
                .iter()
                .map(|t| (
                    Ok(()),
                    Err(format!(
                        "{t} payload: trailing characters at line 1 column {}",
                        every_field.len() + 2
                    ))
                ))
                .collect::<Vec<_>>(),
            "a payload the fold's parse rejects for its trailing bytes is refused, naming its type"
        );
        assert_eq!(
            [TYPE_FILE_TOUCHED, TYPE_GATE_VERDICT, "Unheard"].map(|t| check_fold_payload(t, b"x")),
            [Ok(()), Ok(()), Ok(())],
            "a type whose payload the fold does not read passes unchecked"
        );
    }

    /// What the emit guard says of `event`, which needs no graph, over `log`, no run's work being on the
    /// main line.
    fn judge(log: &dyn EventStore, event: &Event) -> Result<(), String> {
        let line = crate::test_support::LineSeen::default();
        check_emit(
            log,
            "run",
            &mut event.clone(),
            &line,
            &crate::test_support::no_head,
        )
        .map_err(|refused| refused.why)
    }

    /// A RECORD IS A JSON OBJECT: the emit guard refuses a payload that is any other value, an
    /// array the fold would read by position included, since no by-id read finds the id in one. So
    /// it refuses it for a type the fold never reads, and lands an object as before.
    #[test]
    fn an_emit_whose_payload_is_no_json_object_is_refused() {
        let log = crate::test_support::HandBuiltLog::new("run", vec![]);
        for type_ in [TYPE_DECISION_MADE, "UnitProposed"] {
            let judged =
                |payload: &str| judge(&log, &Event::new(type_, payload.as_bytes().to_vec()));
            for payload in crate::test_support::NOT_OBJECTS {
                let refusal = crate::test_support::not_an_object(type_);
                assert_eq!(judged(payload), Err(refusal), "{type_} of {payload}");
            }
            assert_eq!(judged(r#"{"id":"d-1","summary":"s"}"#), Ok(()), "{type_}");
        }
    }

    /// The emit guard refuses a lesson or finding naming no location - an empty `about` and no
    /// `file` - in words naming `about`, and passes one naming either; a decision, judged by its
    /// own shape only, passes without one (op-105-every-finding-reaches-the-graph).
    #[test]
    fn an_emit_naming_no_location_is_refused_naming_about() {
        let log = crate::test_support::HandBuiltLog::new("run", vec![]);
        let refused = |type_: &str, id: &str| {
            Err(format!(
                "refusing to emit {type_} {id:?}: it names no location, so no read of the graph \
                 reaches it - list the files or node ids it is about in `about`"
            ))
        };
        for (row, type_, payload, outcome) in [
            (
                "a finding with no about and no file",
                TYPE_REVIEW_FINDING,
                r#"{"id":"f1","summary":"s"}"#,
                refused(TYPE_REVIEW_FINDING, "f1"),
            ),
            (
                "a finding with an empty about and an empty file",
                TYPE_REVIEW_FINDING,
                r#"{"id":"f2","summary":"s","about":[],"file":""}"#,
                refused(TYPE_REVIEW_FINDING, "f2"),
            ),
            (
                "a lesson with an empty about",
                TYPE_LESSON_LEARNED,
                r#"{"id":"l1","summary":"s","about":[]}"#,
                refused(TYPE_LESSON_LEARNED, "l1"),
            ),
            (
                "a finding about a file",
                TYPE_REVIEW_FINDING,
                r#"{"id":"f3","summary":"s","about":["src/a.rs"]}"#,
                Ok(()),
            ),
            (
                "a finding naming its file and line",
                TYPE_REVIEW_FINDING,
                r#"{"id":"f4","summary":"s","file":"src/a.rs","line":3}"#,
                Ok(()),
            ),
            (
                "a lesson naming a cited file",
                TYPE_LESSON_LEARNED,
                r#"{"id":"l2","summary":"s","file":"src/a.rs:3"}"#,
                Ok(()),
            ),
            (
                "a decision governing nothing",
                TYPE_DECISION_MADE,
                r#"{"id":"d1","summary":"s"}"#,
                Ok(()),
            ),
        ] {
            let event = Event::new(type_, payload.as_bytes().to_vec());
            assert_eq!(judge(&log, &event), outcome, "{row}");
        }
    }

    /// AN ID ANOTHER CLONE'S RUN HOLDS IS HELD (spec 215): given two clones' runs interleaved on one
    /// log, when an agent of the newest run emits under an id, then it is refused while a record of
    /// the other clone's newest run holds it, though that run started before the newest, and passes
    /// once that clone has started another run, and once the emitter's own later record holds it.
    #[test]
    fn an_id_a_record_of_another_clones_newest_run_holds_is_refused() {
        use crate::test_support::{of_run, run_started};
        let start = |run: &str, clone: &str| of_run(run_started(run, &[]), run, clone);
        let decided = |spawn: &str| {
            Event::new(
                TYPE_DECISION_MADE,
                br#"{"id":"d-x","summary":"s"}"#.to_vec(),
            )
            .with_meta(META_SPAWN, spawn)
        };
        let theirs = of_run(decided("u1/implementer#0"), "a-1", "/a");
        let log = |starts: Vec<Event>| {
            let mut events = vec![start("a-1", "/a"), theirs.clone()];
            events.extend(starts);
            crate::test_support::HandBuiltLog::new("run", events)
        };
        let ours = of_run(decided("u1/adversary#0"), "b-1", "/b");
        assert_eq!(
            [
                judge(&log(vec![start("b-1", "/b")]), &ours),
                judge(&log(vec![start("a-2", "/a"), start("b-1", "/b")]), &ours),
                judge(&log(vec![start("b-1", "/b"), ours.clone()]), &ours),
            ],
            [
                Err(
                    "refusing to emit DecisionMade \"d-x\" as u1/adversary: the DecisionMade at \
                     position 2, recorded by u1/implementer, holds that id, and the graph keeps \
                     one record per id, so this one would hide it. Pick a new id; a DecisionMade \
                     that replaces that record names it in `supersedes`."
                        .to_string()
                ),
                Ok(()),
                Ok(()),
            ]
        );
    }

    /// WHICH ACCOUNT OF A FILE EXISTED IS RECORDED BY THE EMIT THAT ANSWERS ABOUT IT (spec 221): that emit
    /// says it of each of its answers, and reads the decisions of every run, and the records of those
    /// that told of its files, beside what every agent's emit reads; an account that answers about no file,
    /// and one the guard refuses, is left as it was given and reads none of that.
    #[test]
    fn an_account_that_answers_about_files_is_told_which_account_of_each_existed() {
        use crate::test_support::{
            of_run, run_started, CountedRead, HandBuiltLog, LineSeen, ReadCountingStore,
        };
        use rigger_domain::ledger::{TYPE_UNIT_INTEGRATED, TYPE_UNIT_STATUS};
        use serde_json::{json, Value};
        let record = |type_: &str, body: &Value| Event::new(type_, body.to_string().into_bytes());
        let account = |id: &str, files: Value| {
            let mut account = json!({"of": "piece", "unit": "u", "not_done": ""});
            if !files.is_null() {
                account["files"] = files;
            }
            let body = json!({"id": id, "summary": "s", "account": account});
            record(TYPE_DECISION_MADE, &body).with_meta(META_SPAWN, "u/implementer#0")
        };
        let green = record(TYPE_UNIT_STATUS, &json!({"id": "u", "status": "green"}))
            .with_meta(crate::eventstore::META_REPLAY_KEY, "u/green#0");
        let theirs = [
            run_started("a-1", &[]),
            account(
                "a",
                json!([{"path": "told.rs", "account": "x", "over": "none"}]),
            ),
            green,
            record(TYPE_UNIT_INTEGRATED, &json!({"id": "u", "commit": "tip"})),
        ];
        let mut events = theirs.map(|event| of_run(event, "a-1", "/a")).to_vec();
        events.push(of_run(run_started("b-1", &[]), "b-1", "/b"));
        let log = HandBuiltLog::new("run", events);
        let line = LineSeen {
            brought: vec![("tip", "merge")],
            history: vec!["tip", "merge"],
            ..LineSeen::default()
        };
        let asked = |counting: &ReadCountingStore| -> Vec<CountedRead> {
            let reads = counting.reads();
            reads.iter().map(CountedRead::uncounted).collect()
        };
        // What the guard says of our account answering `files`, the answers it then holds, and its reads.
        let emitted = |files: Value| {
            let counting = ReadCountingStore::new(&log);
            let mut event = of_run(account("b", files), "b-1", "/b");
            let said = check_emit(
                &counting,
                "run",
                &mut event,
                &line,
                &crate::test_support::no_head,
            );
            let body: Value = event.decode().unwrap();
            (said, body["account"]["files"].clone(), asked(&counting))
        };

        let (said, files, as_every_emit) = emitted(Value::Null);
        assert_eq!((said, files), (Ok(()), Value::Null));

        let answers = |over: [Option<Value>; 2]| {
            let mut answers = [
                json!({"path": "told.rs", "holds": true}),
                json!({"path": "untold.rs", "account": "y"}),
            ];
            for (answer, over) in answers.iter_mut().zip(over) {
                if let Some(over) = over {
                    answer["over"] = over;
                }
            }
            json!(answers)
        };
        let (said, files, reads) = emitted(answers([None, None]));
        let existed = json!({"account": {"run": "a-1", "unit": "u"}});
        let recorded = answers([Some(existed), Some(json!("none"))]);
        assert_eq!((said, files), (Ok(()), recorded));
        let paths = ["told.rs", "untold.rs"];
        let counting = ReadCountingStore::new(&log);
        run::part_accounts::Accounts::read(&counting, "run", &line, &paths).unwrap();
        assert_eq!(reads, [as_every_emit.clone(), asked(&counting)].concat());

        // The file the last answer is about has the account of the path its writer renamed it from.
        let renamed = LineSeen {
            in_tree: vec![("", vec![("untold.rs", "told.rs")])],
            brought: line.brought.clone(),
            history: line.history.clone(),
            ..LineSeen::default()
        };
        let mut event = of_run(account("b", answers([None, None])), "b-1", "/b");
        check_emit(
            &log,
            "run",
            &mut event,
            &renamed,
            &crate::test_support::no_head,
        )
        .unwrap();
        let body: Value = event.decode().unwrap();
        let of_the_old = json!({"account": {"run": "a-1", "unit": "u"}});
        let recorded = answers([Some(of_the_old.clone()), Some(of_the_old)]);
        assert_eq!(body["account"]["files"], recorded);

        let refused = json!([{"path": "told.rs"}]);
        let (said, files, reads) = emitted(refused.clone());
        assert!(said.is_err(), "an answer that says nothing is refused");
        assert_eq!((files, reads), (refused, as_every_emit));
    }

    /// WHAT A PART HELD AND WHICH ACCOUNT OF IT EXISTED IS RECORDED BY THE EMIT THAT TELLS WHAT IT IS FOR (spec
    /// 221): that emit opens the writer's graph once, where it tells of a group or a concept, and else not at
    /// all; where the graph cannot be read, or does not describe the writer's tree, it is taken and says so;
    /// and one that names a member of no such part is refused, and left as it was given.
    #[test]
    fn an_account_of_a_part_is_recorded_with_its_members_and_the_account_that_existed() {
        use crate::test_support::{
            matching_head, of_run, run_started, view_of_parts, HandBuiltLog, LineSeen,
        };
        use rigger_domain::code_view::Compared;
        use rigger_domain::prompt_surface::{
            fill, ACCOUNT_REFUSED_IN_NONE, ACCOUNT_REFUSED_PART, ACCOUNT_REFUSED_PARTS,
        };
        use serde_json::{json, Value};
        let account = |parts: &Value| {
            let account = json!({"of": "piece", "unit": "u", "not_done": "", "parts": parts});
            let body = json!({"id": "b", "summary": "s", "account": account}).to_string();
            let event = Event::new(TYPE_DECISION_MADE, body.into_bytes());
            event.with_meta(META_SPAWN, "u/implementer#0")
        };
        let head = || {
            let groups: [&[&str]; 1] = [&["src/a.rs", "src/a.rs::f"]];
            matching_head(view_of_parts(&groups, &[], &[], &["src/b.rs"]))
        };
        let withheld = || Head {
            compared: Compared::Uncomparable,
            ..head()
        };
        let group = |member: &str| json!({"of": "group", "member": member, "account": "x"});
        let system = || json!({"of": "system", "account": "x"});
        let with = |mut entry: Value, members: Value| {
            entry["over"] = json!("none");
            if !members.is_null() {
                entry["members"] = members;
            }
            entry
        };
        let unread = || json!("could not be read");
        let slots = [("member", "src/b.rs"), ("of", "group")];
        let why = fill(ACCOUNT_REFUSED_IN_NONE, &slots);
        let why = fill(ACCOUNT_REFUSED_PART, &[("at", "1"), ("why", &why)]);
        let refusal = fill(ACCOUNT_REFUSED_PARTS, &[("id", "b"), ("why", &why)]);
        // (what is told, what opening the graph answers, what is then recorded or why it is refused, how many
        // times the graph was opened)
        let cases = [
            (
                json!([system()]),
                Ok(head()),
                Ok(json!([with(system(), Value::Null)])),
                0,
            ),
            (
                json!([group("src/a.rs"), system()]),
                Ok(head()),
                Ok(json!([
                    with(group("src/a.rs"), json!(["src/a.rs", "src/a.rs::f"])),
                    with(system(), Value::Null),
                ])),
                1,
            ),
            (
                json!([group("src/b.rs")]),
                Err("no graph".to_string()),
                Ok(json!([with(group("src/b.rs"), unread())])),
                1,
            ),
            (
                json!([group("src/b.rs")]),
                Ok(withheld()),
                Ok(json!([with(group("src/b.rs"), unread())])),
                1,
            ),
            (
                json!([system(), group("src/b.rs")]),
                Ok(head()),
                Err(refusal),
                1,
            ),
        ];
        let start = of_run(run_started("b-1", &[]), "b-1", "/b");
        let log = HandBuiltLog::new("run", vec![start]);
        let line = LineSeen::default();
        for (parts, opened, expected, times) in cases {
            let mut event = of_run(account(&parts), "b-1", "/b");
            let (opened, asked) = (
                std::cell::RefCell::new(Some(opened)),
                std::cell::Cell::new(0),
            );
            let open = || {
                asked.set(asked.get() + 1);
                opened.take().expect("the graph is opened once")
            };
            let said = check_emit(&log, "run", &mut event, &line, &open);
            let said = said.map_err(|refused| refused.why);
            let body: Value = event.decode().unwrap();
            let held = body["account"]["parts"].clone();
            let (recorded, said_of_it) = match expected {
                Ok(recorded) => (recorded, Ok(())),
                Err(why) => (parts.clone(), Err(why)),
            };
            assert_eq!((said, held), (said_of_it, recorded), "{parts}");
            assert_eq!(asked.get(), times, "{parts}");
        }
    }

    /// AN ACCOUNT OF A GROUP THE OWNER CORRECTED that does not name his correction is refused and left as it was
    /// given (spec 249); where the graph cannot say which group it is of, it is taken, named or not, and says that
    /// what existed could not be told.
    #[test]
    fn an_account_of_a_corrected_group_is_refused_only_where_the_graph_says_which_it_is() {
        use crate::test_support::{
            matching_head, of_run, run_started, view_of_parts, HandBuiltLog, LineSeen,
        };
        use rigger_domain::prompt_surface::{
            fill, ACCOUNT_REFUSED_UNSEEN, ACCOUNT_UNSEEN, PART_WITH,
        };
        use serde_json::{json, Value};
        let members: &[&str] = &["src/a.rs", "src/a.rs::f"];
        let record = |id: &str, account: Value| {
            let body = json!({"id": id, "summary": "s", "account": account}).to_string();
            Event::new(TYPE_DECISION_MADE, body.into_bytes())
        };
        let entry =
            json!({"of": "group", "member": "src/a.rs", "account": "x", "members": members});
        let correction = json!({"of": "correction", "parts": [entry]});
        let start = of_run(run_started("b-1", &[]), "b-1", "/b");
        let log = HandBuiltLog::new("run", vec![start, record("his", correction)]);
        let line = LineSeen::default();
        let accounts = parts::PartAccounts::read(&log, "run", &line)
            .unwrap()
            .unwrap();
        let readable = || matching_head(view_of_parts(&[members], &[], &[], &[]));
        let head = readable();
        let tree = parts::Tree::of(&head);
        let another = run::part_accounts::Writer::of(&line, &[]);
        let (_, mut told) = accounts
            .known(tree.as_ref(), &another, &["src/a.rs"])
            .remove(0);
        // How many of the members it was written for are in it, which a writer is given at its launch.
        told.pop();
        let part = fill(PART_WITH, &[("of", "group"), ("member", "src/a.rs")]);
        let slots = [
            ("part", &*part),
            ("correction", "his"),
            ("told", &told.join("\n")),
        ];
        let entry = fill(ACCOUNT_UNSEEN, &slots);
        let refusal = fill(ACCOUNT_REFUSED_UNSEEN, &[("id", "b"), ("entries", &entry)]);
        // (whether the graph can be read, what the entry names, what is recorded as what existed, none where it is
        // refused)
        let cases = [
            (true, None, None),
            (true, Some("his"), Some(json!({"correction": "his"}))),
            (true, Some("hers"), None),
            (false, None, Some(json!("could not be told"))),
            (false, Some("his"), Some(json!("could not be told"))),
        ];
        for (can_be_read, named, over) in cases {
            let mut part = json!({"of": "group", "member": "src/a.rs", "account": "x"});
            if let Some(named) = named {
                part["correction"] = json!(named);
            }
            let account = json!({"of": "piece", "unit": "u", "not_done": "", "parts": [part]});
            let given = record("b", account).with_meta(META_SPAWN, "u/implementer#0");
            let given = of_run(given, "b-1", "/b");
            let head = || match can_be_read {
                true => Ok(readable()),
                false => Err("no graph".to_string()),
            };
            let case = format!("{can_be_read}: {named:?}");
            let mut event = given.clone();
            let said = check_emit(&log, "run", &mut event, &line, &head);
            let said = said.map_err(|refused| refused.why);
            let Some(over) = over else {
                assert_eq!((said, event), (Err(refusal.clone()), given), "{case}");
                continue;
            };
            assert_eq!(said, Ok(()), "{case}");
            let body: Value = event.decode().unwrap();
            assert_eq!(body["account"]["parts"][0]["over"], over, "{case}");
        }
    }

    /// WHAT THE GUARD SAYS OF EACH ENTRY IT REFUSES FOR WANT OF WHAT EXISTS (spec 249): the file or the part, and
    /// whether the id it names was never a correction of that, which one he replaced since was. Of a refusal for
    /// anything else it says none.
    #[test]
    fn a_refusal_says_of_each_entry_whether_the_id_it_names_was_ever_a_correction_of_its_part() {
        use crate::test_support::{
            matching_head, of_run, run_started, view_of_parts, HandBuiltLog, LineSeen,
        };
        use rigger_domain::prompt_surface::{fill, PART_SYSTEM, PART_WITH};
        use serde_json::{json, Value};
        let members: &[&str] = &["src/a.rs", "src/a.rs::f"];
        let record = |id: &str, account: Value| {
            let body = json!({"id": id, "summary": "s", "account": account}).to_string();
            Event::new(TYPE_DECISION_MADE, body.into_bytes())
        };
        let corrects = |id: &str, key: &str, mut entry: Value| {
            entry["account"] = json!("x");
            record(id, json!({"of": "correction", key: [entry]}))
        };
        let file = |path: &str| json!({"path": path});
        let group = json!({"of": "group", "member": "src/a.rs", "members": members});
        let system = json!({"of": "system"});
        let log = HandBuiltLog::new(
            "run",
            vec![
                of_run(run_started("b-1", &[]), "b-1", "/b"),
                corrects("file-was", "files", file("src/a.rs")),
                corrects("file-is", "files", file("src/a.rs")),
                corrects("group-was", "parts", group.clone()),
                corrects("group-is", "parts", group),
                corrects("system-was", "parts", system.clone()),
                corrects("system-is", "parts", system),
            ],
        );
        let of_group = fill(PART_WITH, &[("of", "group"), ("member", "src/a.rs")]);
        // What the writer's account names of two files, a group and the system, and the entries refused, each with
        // whether its id was never a correction of that.
        type Refused<'t> = &'t [(&'t str, bool)];
        let cases: [([&str; 4], Refused); 3] = [
            (
                ["file-was", "file-was", "group-was", "system-was"],
                &[
                    ("src/a.rs", false),
                    ("src/b.rs", true),
                    (&of_group, false),
                    (PART_SYSTEM, false),
                ],
            ),
            (
                ["group-is", "", "system-is", "file-is"],
                &[
                    ("src/a.rs", true),
                    ("src/b.rs", true),
                    (&of_group, true),
                    (PART_SYSTEM, true),
                ],
            ),
            (
                ["file-is", "system-is", "group-is", "system-is"],
                &[("src/b.rs", true)],
            ),
        ];
        let line = LineSeen::default();
        let head = || Ok(matching_head(view_of_parts(&[members], &[], &[], &[])));
        let emits = |account: Value| {
            let account = json!({
                "of": "piece", "unit": "u", "not_done": "",
                "files": account["files"], "parts": account["parts"],
            });
            let event = record("b", account).with_meta(META_SPAWN, "u/implementer#0");
            check_emit(&log, "run", &mut of_run(event, "b-1", "/b"), &line, &head)
        };
        for ([a, b, group, system], refused) in cases {
            let said = emits(json!({
                "files": [
                    {"path": "src/a.rs", "account": "x", "correction": a},
                    {"path": "src/b.rs", "account": "x", "correction": b},
                ],
                "parts": [
                    {"of": "group", "member": "src/a.rs", "account": "x", "correction": group},
                    {"of": "system", "account": "x", "correction": system},
                ],
            }));
            let unseen = said.unwrap_err().unseen;
            let unseen = unseen.iter().map(|one| (&*one.part, one.is_made_up));
            assert_eq!(
                unseen.collect::<Vec<_>>(),
                refused,
                "{a} {b} {group} {system}"
            );
        }
        let blank = json!({"files": [{"path": "src/a.rs", "account": " "}], "parts": []});
        assert_eq!(emits(blank).unwrap_err().unseen, []);
    }

    /// A finding's sign-off mark is a bool: one carrying it, true or false, passes, and one whose
    /// mark is any other value is refused naming the field, so no mistyped mark lands a finding
    /// the peers read cannot decode.
    #[test]
    fn a_finding_sign_off_mark_is_judged_as_a_bool() {
        let finding = |mark: &str| {
            format!(r#"{{"id":"f1","summary":"s","about":["src/a.rs"],"sign_off":{mark}}}"#)
        };
        assert_eq!(
            ["true", "false", r#""true""#, "1"]
                .map(|mark| check_fold_payload(TYPE_REVIEW_FINDING, finding(mark).as_bytes())),
            [
                Ok(()),
                Ok(()),
                Err(format!(
                    "{TYPE_REVIEW_FINDING} payload field `sign_off`: invalid type: string \"true\", \
                     expected a boolean at line 1 column 63"
                )),
                Err(format!(
                    "{TYPE_REVIEW_FINDING} payload field `sign_off`: invalid type: integer `1`, \
                     expected a boolean at line 1 column 58"
                )),
            ]
        );
    }

    /// A ledger entry is judged by the parse its fold reads it with: a payload missing a field is
    /// refused in that parse's own words, and one carrying all five passes.
    #[test]
    fn a_ledger_entry_is_judged_by_the_parse_its_fold_reads_it_with() {
        let type_ = rigger_domain::retention::TYPE_GENERATION_INGESTED;
        let whole =
            br#"{"prefix":"gc","file":"src/f.rs","generation":"h1","blob":"","excluded":false}"#;
        assert_eq!(check_fold_payload(type_, whole), Ok(()));
        assert_eq!(
            check_fold_payload(type_, b"{}"),
            Err(
                "GenerationIngested payload: missing field `prefix` at line 1 column 2".to_string()
            )
        );
        assert_eq!(
            check_fold_payload(
                type_,
                br#"{"prefix":"gc","file":"src/f.rs","generation":"h1","blob":""}"#
            ),
            Err(
                "GenerationIngested payload: missing field `excluded` at line 1 column 61"
                    .to_string()
            )
        );
    }
}
