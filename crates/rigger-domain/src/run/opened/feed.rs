//! THE FEED OF AN OPENED RUN (spec 301): every record of the run in log order, one line each, read
//! a bounded part at a time ([`part`]) and narrowed over the whole of it. A line shows the start of
//! its record's words; [`whole`] gives all of them. The code-index entries rigger derives are no
//! line of it, and the agents' progress lines are in a store of their own.

use std::time::SystemTime;

use serde::Serialize;

use crate::eventstore::Position;

use super::OpenedRun;

/// The most lines one [`part`] holds.
pub const LINES: usize = 100;
/// The most characters of its record's words a line shows, the marks of a cut aside.
pub const SAID: usize = 160;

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
pub fn part(_run: &OpenedRun, _after: Option<Position>, _text: &str) -> FeedPart {
    FeedPart {
        lines: Vec::new(),
        more: false,
    }
}

/// All the words of `run`'s record at the position `at`, `None` when the feed has none there.
pub fn whole(_run: &OpenedRun, _at: Position) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::META_ACTOR;
    use crate::eventstore::{Event, META_REPLAY_KEY};
    use crate::retention::DERIVED_TYPES;
    use crate::run::list::Archive;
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
