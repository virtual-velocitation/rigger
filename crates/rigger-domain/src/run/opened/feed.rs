//! THE FEED OF AN OPENED RUN (spec 301): every record of the run in log order, one line each, read
//! a bounded part at a time ([`part`]) and narrowed over the whole of it, or whole at once
//! ([`every_line`]). A line shows the start of its record's words; [`whole`] gives all of them. The code-index entries rigger derives are no
//! line of it, and the agents' progress lines are in a store of their own.

use std::time::SystemTime;

use serde::Serialize;
use serde_json::{Map, Value};

use crate::agent::TYPE_UNIT_PROPOSED;
use crate::contextgraph::{TYPE_FILE_TOUCHED, TYPE_GATE_VERDICT};
use crate::eventstore::{Event, Position, META_REPLAY_KEY};
use crate::ledger::{
    scope_of_gate_record, DEFERRED_GATE_PREFIX, TYPE_BUDGET_EXHAUSTED, TYPE_DAG_RECORDED,
    TYPE_DEFERRED_GATE_FAILED, TYPE_GATE_DEMOTED, TYPE_GATE_PROMOTED, TYPE_MANUAL_REVIEW,
    TYPE_SCOPE_CREEP, TYPE_SPEC_DEFECT, TYPE_TASK_ABORTED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED,
    TYPE_UNIT_INTEGRATED, TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::metrics::TYPE_BLAST_RADIUS_COMPUTED;
use crate::questions::{stamp, stamped_by};
use crate::retention::{class_of, Class};
use crate::run::stamp::{riggers_own, RIGGER};
use crate::run::{
    HOLD_BY_CONDUCTOR, HOLD_BY_HOST, HOLD_BY_PROBE, TYPE_RUN_HELD, TYPE_RUN_RELEASED,
    TYPE_RUN_STARTED,
};
use crate::spawn::{spawn_role, unit_of, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use crate::telling::is_a_telling;
use crate::wave::normalize_ws;

use super::OpenedRun;

/// The most lines one [`part`] holds.
pub const LINES: usize = 100;
/// The most characters of its record's words a line shows, the marks of a cut aside.
pub const SAID: usize = 160;

/// The most characters shown of a matching passage before what matched.
const LEAD_IN: usize = 40;

/// What a line says of a record that concerns the run and no piece of it.
const THE_RUN: &str = "the run";
/// What a line says where its record names no piece, or nobody, and is known to lack it.
const NOT_RECORDED: &str = "not recorded";
/// The words of a record whose body is no JSON object.
const UNREAD: &str = "this record could not be read";

/// The fields that tell a record, in the order its words give them, before every other it holds.
const TELLING_FIELDS: [&str; 21] = [
    "summary",
    "decision",
    "text",
    "title",
    "body",
    "spec",
    "criteria",
    "criterion",
    "status",
    "output",
    "error",
    "path",
    "gate",
    "evidence",
    "cause",
    "reason",
    "refusal",
    "review_reason",
    "detail",
    "action",
    "units",
];

/// One line of the feed: a record of the run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FeedLine {
    pub position: Position,
    /// When what it records became true, the time the run's heading reads its start by.
    #[serde(skip)]
    pub at: SystemTime,
    /// Its type, as recorded.
    pub kind: String,
    /// The piece it concerns, or the words that say it concerns the run or names none.
    pub piece: String,
    /// Who recorded it, or the words that say it names nobody.
    pub by: String,
    /// The start of its words, or the passage that holds the text the feed is narrowed to where
    /// nothing else the line shows does.
    pub said: String,
    /// Whether [`whole`] has more to read than `said`.
    pub cut: bool,
}

/// A part of the feed, in log order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedPart {
    pub lines: Vec<FeedLine>,
    /// Whether the feed goes on past the last of `lines`.
    pub more: bool,
}

/// The first [`LINES`] lines of `run`'s feed past the position `after`, or from its start, that hold
/// `text`: in their kind, their piece, who recorded them or the whole of their words, whatever its
/// case and whatever white space parts its words. An empty `text` narrows nothing.
pub fn part(run: &OpenedRun, after: Option<Position>, text: &str) -> FeedPart {
    let text = folded(&normalize_ws(text));
    let mut lines: Vec<FeedLine> = records(run)
        .filter(|e| after.is_none_or(|after| e.position > after))
        .filter_map(|e| Some(line(e, &text)?.0))
        .take(LINES + 1)
        .collect();
    let more = lines.len() > LINES;
    lines.truncate(LINES);
    FeedPart { lines, more }
}

/// Every line of `run`'s feed with all the words of its record, in one pass over the run.
pub fn every_line(run: &OpenedRun) -> impl Iterator<Item = (FeedLine, String)> + '_ {
    records(run).filter_map(|e| line(e, ""))
}

/// All the words of `run`'s record at the position `at`, `None` when the feed has none there.
pub fn whole(run: &OpenedRun, at: Position) -> Option<String> {
    let record = records(run).find(|e| e.position == at)?;
    Some(words(record.decode().as_ref()))
}

/// The records of `run` the feed has a line for.
fn records(run: &OpenedRun) -> impl Iterator<Item = &Event> {
    (run.events.iter()).filter(|e| class_of(&e.type_) == Class::Kept)
}

/// The line of the record `e` with all its words, `None` when it does not hold `text`, which is
/// [`folded`].
fn line(e: &Event, text: &str) -> Option<(FeedLine, String)> {
    let body = e.decode();
    let words = words(body.as_ref());
    let one_line = normalize_ws(&words);
    let (piece, by) = piece_and_recorder(e, body.as_ref());
    let start = passage(&one_line, 0);
    let shown = [e.type_.as_str(), piece, by, &start];
    let said = if shown.iter().any(|shown| folded(shown).contains(text)) {
        start
    } else {
        passage(&one_line, found(&one_line, text)?.saturating_sub(LEAD_IN))
    };
    let line = FeedLine {
        position: e.position,
        at: e.valid_from,
        kind: e.type_.clone(),
        piece: piece.to_string(),
        by: by.to_string(),
        cut: said != words,
        said,
    };
    Some((line, words))
}

/// The piece the record `e` of `body` concerns, or that it concerns the run, and who recorded it. A
/// record that always concerns one piece and does not name it says so, and so does one that names
/// nobody.
fn piece_and_recorder<'a>(
    e: &'a Event,
    body: Option<&'a Map<String, Value>>,
) -> (&'a str, &'a str) {
    let field = |name| body.and_then(|body| text_in(body, name));
    // Who a record that rigger or a person writes names as its writer.
    let writer = || match field("by") {
        Some(HOLD_BY_HOST | HOLD_BY_PROBE | HOLD_BY_CONDUCTOR) => Some(RIGGER),
        by => by,
    };
    let (piece, by) = match e.type_.as_str() {
        TYPE_RUN_STARTED
        | TYPE_DAG_RECORDED
        | TYPE_GATE_PROMOTED
        | TYPE_GATE_DEMOTED
        | TYPE_SPEC_DEFECT
        | TYPE_DEFERRED_GATE_FAILED
        | TYPE_TASK_ABORTED
        | TYPE_BUDGET_EXHAUSTED => (Some(THE_RUN), Some(RIGGER)),
        TYPE_RUN_HELD | TYPE_RUN_RELEASED => (Some(THE_RUN), writer()),
        TYPE_UNIT_STARTED | TYPE_UNIT_STATUS | TYPE_UNIT_FAILED | TYPE_UNIT_ESCALATED => {
            (field("id"), Some(RIGGER))
        }
        TYPE_UNIT_INTEGRATED => (field("id"), body.map(|_| writer().unwrap_or(RIGGER))),
        TYPE_UNIT_RESUMED => (field("unit"), writer()),
        TYPE_SPAWN_REQUESTED
        | TYPE_BLAST_RADIUS_COMPUTED
        | TYPE_MANUAL_REVIEW
        | TYPE_SCOPE_CREEP => (field("unit"), Some(RIGGER)),
        // The agent's own last message, or the failure rigger wrote in its place.
        TYPE_SPAWN_RESULT => {
            let id = field("id");
            let by = field("error").map_or_else(|| id.map(spawn_role), |_| Some(RIGGER));
            (id.and_then(unit_of), by)
        }
        TYPE_GATE_VERDICT => (verdict_scope(e), Some(RIGGER)),
        TYPE_FILE_TOUCHED => (None, Some(RIGGER)),
        TYPE_UNIT_PROPOSED => (field("id"), author(e, field("by"))),
        _ => {
            let piece = stamp(e).and_then(unit_of).or_else(|| field("unit"));
            (piece.or(body.map(|_| THE_RUN)), author(e, field("by")))
        }
    };
    (piece.unwrap_or(NOT_RECORDED), by.unwrap_or(NOT_RECORDED))
}

/// The piece whose check the verdict `e` is of, as its replay key names it, or the run for a check
/// that waited for the run's end.
fn verdict_scope(e: &Event) -> Option<&str> {
    let scope = scope_of_gate_record(e.meta.get(META_REPLAY_KEY)?)?;
    let deferred = DEFERRED_GATE_PREFIX.strip_prefix(scope);
    let of_the_run = deferred.is_some_and(|rest| rest.starts_with('/'));
    Some(if of_the_run { THE_RUN } else { scope })
}

/// Who made the record `e` of a type an agent or a person may write: the agent its stamps name
/// ([`stamped_by`]), else `by`, the name its body gives, else rigger where it is rigger's own
/// ([`riggers_own`]), as the entry of what a session was told always is.
fn author<'a>(e: &'a Event, by: Option<&'a str>) -> Option<&'a str> {
    if is_a_telling(e) {
        return Some(RIGGER);
    }
    stamped_by(e).or(by).or_else(|| riggers_own(e))
}

/// The text `body` holds under `name`, `None` when it is empty or no text.
fn text_in<'a>(body: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    body.get(name)?.as_str().filter(|text| !text.is_empty())
}

/// All the words of a record of `body`, `None` for one that is no JSON object.
fn words(body: Option<&Map<String, Value>>) -> String {
    body.map_or_else(|| UNREAD.to_string(), words_of_fields)
}

/// What `fields` hold: the [`TELLING_FIELDS`] bare, then each other one under its name, those that
/// hold nothing left out.
fn words_of_fields(fields: &Map<String, Value>) -> String {
    let telling = (TELLING_FIELDS.iter()).filter_map(|name| fields.get(*name).map(words_of));
    let others = (fields.iter())
        .filter(|(name, _)| !TELLING_FIELDS.contains(&name.as_str()))
        .map(|(name, value)| (name, words_of(value)))
        .filter(|(_, words)| !words.is_empty())
        .map(|(name, words)| format!("{name}: {words}"));
    on_lines(telling.chain(others))
}

/// What `value` holds, in words.
fn words_of(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(items) => on_lines(items.iter().map(words_of)),
        Value::Object(fields) => words_of_fields(fields),
        Value::Bool(_) | Value::Number(_) => value.to_string(),
    }
}

/// Each of `words` on a line of its own, the empty ones left out.
fn on_lines(words: impl Iterator<Item = String>) -> String {
    let said: Vec<String> = words.filter(|words| !words.is_empty()).collect();
    said.join("\n")
}

/// `text` in lower case, a character at a time, so what is found in it can be told in `text`. The
/// arm for ASCII halves the time a long run takes to narrow.
fn folded(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            folded.push(c.to_ascii_lowercase());
        } else {
            folded.extend(c.to_lowercase());
        }
    }
    folded
}

/// How many characters of `words` stand before the first place that holds `text`, which is
/// [`folded`], or `None` when none does.
fn found(words: &str, text: &str) -> Option<usize> {
    let at = folded(words).find(text)?;
    let mut end = 0;
    let before = words.chars().take_while(|c| {
        end += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        end <= at
    });
    Some(before.count())
}

/// The [`SAID`] characters of `words` from the one `from`, marked on each side that has more.
fn passage(words: &str, from: usize) -> String {
    let mut rest = words.chars().skip(from);
    let said: String = rest.by_ref().take(SAID).collect();
    let before = if from > 0 { "\u{2026}" } else { "" };
    let after = rest.next().map_or("", |_| "\u{2026}");
    format!("{before}{said}{after}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::META_ACTOR;
    use crate::eventstore::{Event, META_REPLAY_KEY};
    use crate::retention::DERIVED_TYPES;
    use crate::run::list::Archive;
    use crate::run::stamp::{META_CLONE, META_RIGGERS_OWN};
    use crate::run::META_RUN_ID;
    use crate::spawn::META_SPAWN;
    use crate::test_support::{at, ev, ev_at};
    use serde_json::{json, Value};

    /// A run of `events`, placed at positions 10, 20, ... and dated at their position, in seconds.
    fn a_run(events: Vec<Event>) -> OpenedRun {
        let place = |(i, mut e): (usize, Event)| {
            e.position = 10 * (i as u64 + 1);
            e.valid_from = at(e.position);
            e
        };
        OpenedRun {
            events: events.into_iter().enumerate().map(place).collect(),
            archive: Archive::Read,
            latest: true,
        }
    }

    /// The one line of a run of `event` alone.
    fn line_of(event: Event) -> FeedLine {
        let mut lines = part(&a_run(vec![event]), None, "").lines;
        assert_eq!(lines.len(), 1);
        lines.remove(0)
    }

    /// The positions of the lines `run`'s feed holds past `after` narrowed to `text`, and whether
    /// more follow.
    fn read(run: &OpenedRun, after: Option<Position>, text: &str) -> (Vec<Position>, bool) {
        let part = part(run, after, text);
        (part.lines.iter().map(|l| l.position).collect(), part.more)
    }

    /// EVERY RECORD IS A LINE, in log order, with its time, kind, piece, who recorded it and its
    /// words; one that does not decode says so at its place; and none of the entries rigger derives
    /// is a line.
    #[test]
    fn the_feed_is_a_line_for_each_record_but_the_derived_ones() {
        let mut events = vec![
            ev_at(
                0,
                "RunStarted",
                json!({"run": "r1", "spec": "specs/1-a.md"}),
            ),
            ev("DecisionMade", "{"),
        ];
        events.extend(DERIVED_TYPES.map(|type_| ev(type_, "{}")));
        events.push(ev_at(0, "UnitStarted", json!({"id": "u1"})));
        let line = |position, kind: &str, piece: &str, by: &str, said: &str, cut| FeedLine {
            position,
            at: at(position),
            kind: kind.to_string(),
            piece: piece.to_string(),
            by: by.to_string(),
            said: said.to_string(),
            cut,
        };
        let lines = vec![
            line(
                10,
                "RunStarted",
                "the run",
                "rigger",
                "specs/1-a.md run: r1",
                true,
            ),
            line(
                20,
                "DecisionMade",
                "not recorded",
                "not recorded",
                "this record could not be read",
                false,
            ),
            line(110, "UnitStarted", "u1", "rigger", "id: u1", false),
        ];
        let run = a_run(events);
        assert_eq!(part(&run, None, ""), FeedPart { lines, more: false });
        let words = [10, 20, 30, 110, 120].map(|at| whole(&run, at));
        assert_eq!(
            words.each_ref().map(Option::as_deref),
            [
                Some("specs/1-a.md\nrun: r1"),
                Some("this record could not be read"),
                None,
                Some("id: u1"),
                None,
            ]
        );
    }

    /// THE WHOLE FEED AT ONCE is every line the parts give, past the first of them too, each beside
    /// all the words of its record.
    #[test]
    fn every_line_is_the_feed_part_after_part_with_all_its_words() {
        let mut events = vec![ev(DERIVED_TYPES[0], "{}"), ev("DecisionMade", "{")];
        let long = json!({"summary": "a\nb", "detail": "w".repeat(SAID + 1)});
        events.extend((0..LINES + 1).map(|_| ev_at(0, "DecisionMade", long.clone())));
        let run = a_run(events);
        let first = part(&run, None, "");
        let rest = part(&run, first.lines.last().map(|line| line.position), "");
        assert_eq!((first.more, rest.lines.len(), rest.more), (true, 2, false));
        let parts: Vec<(FeedLine, String)> = (first.lines.into_iter().chain(rest.lines))
            .map(|line| {
                let words = whole(&run, line.position).unwrap();
                (line, words)
            })
            .collect();
        assert_eq!(every_line(&run).collect::<Vec<_>>(), parts);
    }

    /// WHICH PIECE A LINE NAMES AND WHO RECORDED IT, for each kind of record: rigger for what only
    /// rigger writes, but for the person its `by` names; for a record an agent or a person makes,
    /// the name on it, and never rigger for want of one.
    #[test]
    fn a_line_names_the_piece_and_who_recorded_it_as_the_record_does() {
        const RUN: &str = "the run";
        const NONE: &str = "not recorded";
        // (the kinds, the body, the stamps, the piece, who recorded it)
        type Row<'a> = (
            &'a [&'a str],
            Value,
            &'a [(&'a str, &'a str)],
            &'a str,
            &'a str,
        );
        let spawned: &[(&str, &str)] = &[(META_SPAWN, "u1/lens:sdet#0~retry1")];
        let made: &[&str] = &["DecisionMade", "LessonLearned", "ReviewFinding", "Finding"];
        let rows: Vec<Row> = vec![
            (
                &[
                    "RunStarted",
                    "DagRecorded",
                    "GatePromoted",
                    "GateDemoted",
                    "SpecDefect",
                    "DeferredGateFailed",
                    "TaskAborted",
                    "BudgetExhausted",
                ],
                json!({}),
                &[],
                RUN,
                "rigger",
            ),
            (
                &["RunHeld", "RunReleased"],
                json!({"by": "operator"}),
                &[],
                RUN,
                "operator",
            ),
            (
                &["RunHeld", "RunReleased"],
                json!({"by": "host"}),
                &[],
                RUN,
                "rigger",
            ),
            (
                &["RunHeld", "RunReleased"],
                json!({"by": "probe"}),
                &[],
                RUN,
                "rigger",
            ),
            (
                &["RunHeld", "RunReleased"],
                json!({"by": "conductor"}),
                &[],
                RUN,
                "rigger",
            ),
            (
                &["RunHeld", "RunReleased"],
                json!({"by": ""}),
                &[],
                RUN,
                NONE,
            ),
            (
                &[
                    "UnitStarted",
                    "UnitStatus",
                    "UnitFailed",
                    "UnitEscalated",
                    "UnitIntegrated",
                ],
                json!({"id": "u1"}),
                &[(META_SPAWN, "u2/implementer#0")],
                "u1",
                "rigger",
            ),
            (
                &["UnitStarted", "UnitIntegrated"],
                json!({"id": 1}),
                &[],
                NONE,
                "rigger",
            ),
            (
                &["UnitIntegrated"],
                json!({"id": "u1", "by": "operator"}),
                &[],
                "u1",
                "operator",
            ),
            (
                &["UnitResumed"],
                json!({"unit": "u1", "by": "operator"}),
                &[],
                "u1",
                "operator",
            ),
            (&["UnitResumed"], json!({"unit": "u1"}), &[], "u1", NONE),
            (
                &[
                    "SpawnRequested",
                    "BlastRadiusComputed",
                    "ManualReview",
                    "ScopeCreep",
                ],
                json!({"id": "x", "unit": "u1", "by": "z"}),
                &[],
                "u1",
                "rigger",
            ),
            (
                &["SpawnResult"],
                json!({"id": "u1/adjudicator#2", "output": "o"}),
                &[],
                "u1",
                "adjudicator",
            ),
            (
                &["SpawnResult"],
                json!({"id": "u1/adjudicator#2", "error": "e"}),
                &[],
                "u1",
                "rigger",
            ),
            (&["SpawnResult"], json!({"output": "o"}), &[], NONE, NONE),
            (
                &["GateVerdict"],
                json!({}),
                &[(META_REPLAY_KEY, "u1/postmerge-gate:fmt#0")],
                "u1",
                "rigger",
            ),
            (
                &["GateVerdict"],
                json!({}),
                &[(META_REPLAY_KEY, "a/b/gate-skip:fmt#0")],
                "a/b",
                "rigger",
            ),
            (
                &["GateVerdict"],
                json!({}),
                &[(META_REPLAY_KEY, "checkin/first-gate:fmt#0")],
                "checkin",
                "rigger",
            ),
            (
                &["GateVerdict"],
                json!({}),
                &[(META_REPLAY_KEY, "deferred/gates-settled:0")],
                RUN,
                "rigger",
            ),
            (&["GateVerdict"], json!({}), &[], NONE, "rigger"),
            (
                &["FileTouched"],
                json!({"path": "a.rs", "by": "worker"}),
                &[],
                NONE,
                "rigger",
            ),
            (
                &["UnitProposed"],
                json!({"id": "u3"}),
                spawned,
                "u3",
                "lens:sdet",
            ),
            (
                &["UnitProposed"],
                json!({"id": "u3", "agent": "worker"}),
                &[],
                "u3",
                NONE,
            ),
            (made, json!({"by": "x"}), spawned, "u1", "lens:sdet"),
            (
                made,
                json!({"unit": "u2", "by": "x"}),
                &[(META_ACTOR, "sdet"), (META_SPAWN, "u1/implementer#0")],
                "u1",
                "sdet",
            ),
            (made, json!({"unit": "u2", "by": "x"}), &[], "u2", "x"),
            (
                made,
                json!({"by": "x"}),
                &[(META_ACTOR, ""), (META_SPAWN, "")],
                RUN,
                "x",
            ),
            (made, json!({}), &[], RUN, NONE),
            (made, json!({}), &[(META_RUN_ID, "r1")], RUN, "rigger"),
            (
                made,
                json!({}),
                &[(META_RUN_ID, "r1"), (META_CLONE, "/work/a")],
                RUN,
                NONE,
            ),
            (
                made,
                json!({}),
                &[(META_CLONE, "/work/a"), (META_REPLAY_KEY, "lesson:l-1")],
                RUN,
                "rigger",
            ),
            (
                made,
                json!({}),
                &[(META_CLONE, "/work/a"), (META_RIGGERS_OWN, "true")],
                RUN,
                "rigger",
            ),
            (
                &["DecisionMade"],
                json!({"told": {"session": "s", "records": []}}),
                spawned,
                "u1",
                "rigger",
            ),
        ];
        for (kinds, body, stamps, piece, by) in rows {
            for kind in kinds {
                let mut event = ev_at(0, kind, body.clone());
                for (key, value) in stamps {
                    event = event.with_meta(*key, *value);
                }
                let line = line_of(event);
                assert_eq!(
                    (&*line.kind, &*line.piece, &*line.by),
                    (*kind, piece, by),
                    "{body} {stamps:?}"
                );
            }
        }
    }

    /// A RECORD THAT COULD NOT BE READ still says what its type and its stamps do.
    #[test]
    fn a_record_that_does_not_decode_says_what_is_known_of_it() {
        // (the kind, the body, the stamp, the piece, who recorded it)
        let spawn = (META_SPAWN, "u1/implementer#0");
        let key = (META_REPLAY_KEY, "u1/gate:fmt#0");
        let rows = [
            ("RunStarted", "{", None, "the run", "rigger"),
            ("RunHeld", "[]", None, "the run", "not recorded"),
            ("UnitStarted", "", None, "not recorded", "rigger"),
            ("UnitIntegrated", "7", None, "not recorded", "not recorded"),
            ("SpawnResult", "{", None, "not recorded", "not recorded"),
            ("GateVerdict", "{", Some(key), "u1", "rigger"),
            ("DecisionMade", "null", Some(spawn), "u1", "implementer"),
            ("DecisionMade", "null", None, "not recorded", "not recorded"),
        ];
        for (kind, body, stamp, piece, by) in rows {
            let mut event = ev(kind, body);
            if let Some((key, value)) = stamp {
                event = event.with_meta(key, value);
            }
            let line = line_of(event);
            assert_eq!(
                (&*line.piece, &*line.by, &*line.said, line.cut),
                (piece, by, "this record could not be read", false),
                "{kind} {body}"
            );
        }
    }

    /// A RECORD'S WORDS are all its body holds: what tells it first, bare, then each other field
    /// under its name, a nested one read the same way, and an empty one left out.
    #[test]
    fn the_words_of_a_record_are_all_its_body_holds() {
        let rows = [
            (json!({}), ""),
            (json!({"id": "", "by": null, "about": [], "owed": {}}), ""),
            (
                json!({"about": ["a.rs", "b.rs"], "id": "f1", "summary": "Two\n\nlines."}),
                "Two\n\nlines.\nabout: a.rs\nb.rs\nid: f1",
            ),
            (
                json!({"evidence": "PASS", "gate": "fmt", "pass": true, "flaky": false}),
                "fmt\nPASS\nflaky: false\npass: true",
            ),
            (
                json!({"attempt": 1, "evidence": {"outcome": "clean"}, "status": "merged"}),
                "merged\noutcome: clean\nattempt: 1",
            ),
            (
                json!({"summary": "Which?", "question": {"quote": "q", "choices": [
                    {"choice": "A", "leads_to": "a"}, {"choice": "B", "leads_to": ""}]}}),
                "Which?\nquestion: choices: choice: A\nleads_to: a\nchoice: B\nquote: q",
            ),
            (
                json!({"prompt": "p", "title": "t", "tools": []}),
                "t\nprompt: p",
            ),
            (
                json!({"action": "log in", "by": "host", "cause": "auth", "detail": "401"}),
                "auth\n401\nlog in\nby: host",
            ),
        ];
        for (body, words) in rows {
            let run = a_run(vec![ev_at(0, "DecisionMade", body.clone())]);
            assert_eq!(whole(&run, 10).as_deref(), Some(words), "{body}");
        }
    }

    /// WHAT A LINE SHOWS OF ITS WORDS is their start on one line, cut past [`SAID`] characters,
    /// counted as characters and never as bytes; and it says whether there is more to read.
    #[test]
    fn a_line_shows_the_start_of_its_words_and_says_when_there_is_more() {
        let long = |n: usize| "\u{e9}".repeat(n);
        // (the words, what the line shows, whether there is more)
        let rows = [
            ("short".to_string(), "short".to_string(), false),
            ("  two\n\tlines ".to_string(), "two lines".to_string(), true),
            (long(SAID), long(SAID), false),
            (long(SAID + 1), format!("{}\u{2026}", long(SAID)), true),
        ];
        for (words, said, cut) in rows {
            let line = line_of(ev_at(0, "DecisionMade", json!({"summary": words})));
            assert_eq!((line.said, line.cut), (said, cut), "{words:?}");
        }
    }

    /// NARROWING keeps the lines that hold the typed text in anything they show or in the part of
    /// their words not shown, whatever its case and however its words are spaced.
    #[test]
    fn the_feed_narrows_to_the_lines_that_hold_the_text() {
        let far = format!("{} the  far\nEND", "x ".repeat(SAID));
        let run = a_run(vec![
            ev_at(0, "UnitStarted", json!({"id": "u-one"})),
            ev_at(0, "DecisionMade", json!({"summary": far, "by": "Mia"})),
            ev_at(0, "UnitStarted", json!({"id": "u-two"})),
            ev("DecisionMade", "{"),
        ]);
        let rows: [(&str, &[Position]); 13] = [
            ("", &[10, 20, 30, 40]),
            (" \n", &[10, 20, 30, 40]),
            ("unitstarted", &[10, 30]),
            ("U-ONE", &[10]),
            ("mia", &[20]),
            ("RIGGER", &[10, 30]),
            ("the run", &[20]),
            ("not recorded", &[40]),
            ("could not be read", &[40]),
            ("the far end", &[20]),
            (" FAR \t end ", &[20]),
            ("farend", &[]),
            ("u-three", &[]),
        ];
        for (text, held) in rows {
            assert_eq!(read(&run, None, text), (held.to_vec(), false), "{text:?}");
        }
        assert_eq!(read(&run, Some(10), "unitstarted"), (vec![30], false));
    }

    /// A LINE KEPT FOR WHAT IT DOES NOT SHOW shows the passage that matched, from a little before it,
    /// and says on each side that there is more; one that matches in anything it shows keeps the
    /// start of its words.
    #[test]
    fn a_line_that_matches_only_in_what_is_not_shown_shows_the_passage() {
        let summary = |words: &str| ev_at(0, "DecisionMade", json!({"summary": words}));
        let (a, b) = (|n: usize| "a".repeat(n), |n: usize| "b".repeat(n));
        let start = |words: &str| format!("{}\u{2026}", &words[..SAID]);
        let past = format!("{}NEEDLE{}", a(SAID), b(SAID));
        let across = format!("{}needle{}", a(SAID - 5), b(SAID));
        let within = format!("{}needle{}", a(SAID - 6), b(SAID));
        let last = format!("{}needle", a(SAID));
        let grown = format!("{}needle", "\u{130}".repeat(SAID));
        // (the words, the text typed, what the line shows)
        let rows = [
            (
                &past,
                "needle",
                format!("\u{2026}{}NEEDLE{}\u{2026}", a(40), b(114)),
            ),
            (
                &across,
                "needle",
                format!("\u{2026}{}needle{}\u{2026}", a(40), b(114)),
            ),
            (&within, "needle", start(&within)),
            (&last, "needle", format!("\u{2026}{}needle", a(40))),
            (
                &grown,
                "needle",
                format!("\u{2026}{}needle", "\u{130}".repeat(40)),
            ),
            (&past, "aaa", start(&past)),
            (&past, "decision", start(&past)),
            (&past, "the run", start(&past)),
            (&past, "not recorded", start(&past)),
        ];
        for (words, text, said) in rows {
            let part = part(&a_run(vec![summary(words)]), None, text);
            let shown: Vec<_> = part.lines.iter().map(|l| (&*l.said, l.cut)).collect();
            assert_eq!(shown, [(&*said, true)], "{words} narrowed to {text}");
        }
    }

    /// A PART HOLDS AT MOST [`LINES`] LINES and says whether more follow, narrowed or not, so the
    /// parts asked for one after the other are the whole feed, each line once.
    #[test]
    fn the_feed_is_read_in_bounded_parts() {
        let odd = |n: usize| {
            let kind = |i| ["UnitStarted", "UnitFailed"][i % 2];
            a_run((0..n).map(|i| ev(kind(i), "{}")).collect())
        };
        let up_to = |from: usize, to: usize, step: usize| -> Vec<Position> {
            (from..=to).step_by(step).map(|i| 10 * i as u64).collect()
        };
        let edge = Some(10 * LINES as u64);
        // (how many records, past which position, the text, the lines, whether more follow)
        let rows = [
            (LINES - 1, None, "", up_to(1, LINES - 1, 1), false),
            (LINES, None, "", up_to(1, LINES, 1), false),
            (LINES + 1, None, "", up_to(1, LINES, 1), true),
            (LINES + 1, edge, "", vec![10 * (LINES as u64 + 1)], false),
            (LINES, edge, "", vec![], false),
            (
                LINES,
                Some(10 * LINES as u64 - 1),
                "",
                vec![10 * LINES as u64],
                false,
            ),
            (
                2 * LINES,
                None,
                "started",
                up_to(1, 2 * LINES - 1, 2),
                false,
            ),
            (
                2 * LINES + 1,
                None,
                "started",
                up_to(1, 2 * LINES - 1, 2),
                true,
            ),
        ];
        for (records, after, text, lines, more) in rows {
            assert_eq!(
                read(&odd(records), after, text),
                (lines, more),
                "{records} records past {after:?} narrowed to {text:?}"
            );
        }
    }
}
