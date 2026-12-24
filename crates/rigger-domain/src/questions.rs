//! A question about a spec (spec 201): a `DecisionMade` carrying `question {spec, quote, choices,
//! recommends}`, raised by an agent of a run or at the terminal. It decides nothing. This module
//! declares the record's shape once ([`Question`], read by one parse), the test that marks an
//! event a question ([`is_question`]), the emit guard's question step ([`refuse_emit`]), whose
//! refusals are the domain registry's `questions::refuse_emit` texts, the one fold of what was
//! asked ([`asked`], answering each [`Asked`] with who asked, when and on which piece), which of
//! them are open ([`open`]), the one test of whether one is about a spec ([`is_about`]) and what is
//! open about a run's ([`open_about_run`]), and the one renderer of a question ([`line`]), whose
//! texts are the registry's `questions::line` group, with its forms for a list ([`one_line`]) and
//! for the list of what is owed ([`owed_line`]). It is pure, reads no clock, and compiles in the
//! `core` lane, but for the two that read a spec's path as [`crate::review`] does.

#[cfg(any(feature = "store", not(feature = "core")))]
use std::path::Path;
use std::time::SystemTime;

use serde_json::Value;

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{utc, Event};
use crate::prompt_surface::{
    debug_escaped, fill, QUESTION_CHOICE, QUESTION_LINE, QUESTION_NO_NAME, QUESTION_OWED_LINE,
    QUESTION_PIECE, QUESTION_REFUSED_HELD, QUESTION_REFUSED_LACKS, QUESTION_REFUSED_REPLACES,
    QUESTION_REFUSED_RULES,
};
use crate::run::current_run_start;
use crate::spawn::{spawn_role, unit_of, META_SPAWN};

/// What a question asks: the path of the spec it is about, the words of it the question quotes,
/// both as given and compared with no file, the choices, and the one of them it recommends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub spec: String,
    pub quote: String,
    pub choices: Vec<Choice>,
    pub recommends: String,
}

/// One choice of a [`Question`] and what it leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub choice: String,
    pub leads_to: String,
}

/// A question as [`asked`] folds it: its id, the newest summary and `question` its id was stated
/// with, and who asked, on which piece and when, each read from the id's first record. A record a
/// run's spawn stamped was asked by that spawn's role on its unit, whatever name it gives; any
/// other was asked by the `by` it gives, or by [`QUESTION_NO_NAME`], on no piece.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub summary: String,
    pub question: Question,
    pub by: String,
    pub piece: Option<String>,
    pub at: SystemTime,
    pub answers: Vec<Answer>,
}

/// One answer to a question: its id, its words, `None` for an "I don't know", who answered and
/// when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub id: String,
    pub says: Option<String>,
    pub by: String,
    pub at: SystemTime,
}

impl Asked {
    pub fn standing(&self) -> Option<&Answer> {
        None
    }
}

pub fn asks_or_answers(event: &Event) -> bool {
    is_question(event)
}

/// THE FOLD of what was asked: every question `events` holds, once per id, in the order each id was
/// first asked. `events` is any read holding the `DecisionMade`s in log order. A question restated
/// under its id takes the newest summary and `question` and keeps its first record's asker, piece
/// and time; a later record of that id without `question` drops nothing, and neither does one
/// whose `supersedes` names it.
pub fn asked(events: &[Event]) -> Vec<Asked> {
    let mut asked: Vec<Asked> = Vec::new();
    for next in events.iter().filter_map(read) {
        match asked.iter_mut().find(|first| first.id == next.id) {
            Some(first) => {
                first.summary = next.summary;
                first.question = next.question;
            }
            None => asked.push(next),
        }
    }
    asked
}

/// The questions `events` leave open, as [`asked`] folds them: every one asked, since no record
/// closes one.
pub fn open(events: &[Event]) -> Vec<Asked> {
    asked(events)
}

/// Whether `asked` is about the spec at `spec`: both paths name one file of the project at `root`,
/// however each is written ([`crate::review::normalize_spec_path`]). A path outside `root` is
/// compared as it was recorded.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn is_about(asked: &Asked, spec: &str, root: &Path) -> bool {
    let named = |path: &str| {
        crate::review::normalize_spec_path(root, path).unwrap_or_else(|| path.to_string())
    };
    named(&asked.question.spec) == named(spec)
}

/// The [`open`] questions about the spec of `read`'s current run ([`is_about`]), whichever run
/// asked them: `read` holds every run's decisions, as [`crate::run::read::read_run`]'s does.
/// `None` for a run started with no spec, and with no run started, of which nothing is said.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn open_about_run(read: &[Event], root: &Path) -> Option<Vec<Asked>> {
    let spec = crate::run::current_run_spec_path(read);
    if spec.is_empty() {
        return None;
    }
    let mut open = open(read);
    open.retain(|asked| is_about(asked, &spec, root));
    Some(open)
}

/// Whether `event` is a question: a `DecisionMade` with an id whose `question` holds every part.
pub fn is_question(event: &Event) -> bool {
    read(event).is_some()
}

/// The one renderer of a question, through [`QUESTION_LINE`]: its id, who asked, [`QUESTION_PIECE`]
/// when it was raised on a piece, when in UTC ([`utc`]), its spec, summary and quoted words, each
/// choice as a numbered [`QUESTION_CHOICE`], and the one it recommends. Its words print as given.
pub fn line(asked: &Asked) -> String {
    let piece = (asked.piece.as_deref()).map_or_else(String::new, |piece| {
        fill(QUESTION_PIECE, &[("piece", piece)])
    });
    let choices = (asked.question.choices.iter().zip(1..))
        .map(|(choice, n)| {
            fill(
                QUESTION_CHOICE,
                &[
                    ("n", &n.to_string()),
                    ("choice", &choice.choice),
                    ("leads_to", &choice.leads_to),
                ],
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    fill(
        QUESTION_LINE,
        &[
            ("id", &asked.id),
            ("by", &asked.by),
            ("piece", &piece),
            ("at", &utc(asked.at)),
            ("spec", &asked.question.spec),
            ("summary", &asked.summary),
            ("quote", &asked.question.quote),
            ("choices", &choices),
            ("recommends", &asked.question.recommends),
        ],
    )
}

/// [`line`] on one line, for a list of questions: each line break its words hold is a space.
pub fn one_line(asked: &Asked) -> String {
    line(asked).replace('\n', " ")
}

/// The line of an open question where what is owed is listed, through [`QUESTION_OWED_LINE`]: its
/// age at `now` in whole seconds, 0 for one recorded later, then its [`one_line`].
pub fn owed_line(asked: &Asked, now: SystemTime) -> String {
    let age = now.duration_since(asked.at).unwrap_or_default();
    fill(
        QUESTION_OWED_LINE,
        &[
            ("age", &age.as_secs().to_string()),
            ("question", &one_line(asked)),
        ],
    )
}

/// The emit guard's question step, which every emit surface runs through `check_emit`, for any
/// writer. It judges a `DecisionMade` carrying `question` alone, and refuses one with a blank id or
/// lacking a part ([`parse`]), naming the first it lacks ([`QUESTION_REFUSED_LACKS`]); then one that
/// also carries `governs`, `supersedes` or `owed`, through which it would read as a ruling
/// ([`QUESTION_REFUSED_RULES`]); then one whose id a record that is no question holds, whichever run
/// recorded it, since the two would read as one ([`QUESTION_REFUSED_HELD`]); then, given `run`, one
/// whose id a question recorded before the run's start holds, since [`asked`] would restate that
/// one ([`QUESTION_REFUSED_REPLACES`]). `held` reads the decisions, lessons and findings the log
/// holds under an id, and is called for a whole question alone. `run` is the one read of the run
/// `check_emit` makes for a stamped emit, `None` for the operator's, who may restate any question.
pub fn refuse_emit(
    event: &Event,
    run: Option<&[Event]>,
    held: impl FnOnce(&str) -> Result<Vec<Event>, String>,
) -> Result<(), String> {
    let Some((payload, question)) = raised(event) else {
        return Ok(());
    };
    let id = said(&payload, "id");
    let shown = debug_escaped(
        payload
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let refused =
        |text: &str, slot: &str, value: &str| Err(fill(text, &[("id", &shown), (slot, value)]));
    let Some(id) = id else {
        return refused(QUESTION_REFUSED_LACKS, "part", "id");
    };
    if let Err(part) = parse(&question) {
        return refused(QUESTION_REFUSED_LACKS, "part", &part);
    }
    let carried = |key: &&str| match payload.get(*key) {
        None | Some(Value::Null) => false,
        Some(Value::String(named)) => !named.is_empty(),
        Some(Value::Array(named)) => !named.is_empty(),
        Some(_) => true,
    };
    if let Some(field) = ["governs", "supersedes", "owed"]
        .iter()
        .find(|key| carried(key))
    {
        return refused(QUESTION_REFUSED_RULES, "field", field);
    }
    let holders = held(&id)?;
    if let Some(holder) = holders.iter().find(|holder| !is_question(holder)) {
        return refused(QUESTION_REFUSED_HELD, "type", &holder.type_);
    }
    let start = run.and_then(current_run_start);
    if start.is_some_and(|start| holders.iter().any(|q| q.position < start.position)) {
        return Err(fill(QUESTION_REFUSED_REPLACES, &[("id", &shown)]));
    }
    Ok(())
}

/// The one read of an event as a question: `None` for one [`raised`] does not find, with no id, or
/// lacking a part ([`parse`]).
fn read(event: &Event) -> Option<Asked> {
    let (payload, question) = raised(event)?;
    let spawn = event.meta.get(META_SPAWN).filter(|spawn| !spawn.is_empty());
    let by = match spawn {
        Some(spawn) => spawn_role(spawn).to_string(),
        None => said(&payload, "by").unwrap_or_else(|| QUESTION_NO_NAME.to_string()),
    };
    Some(Asked {
        id: said(&payload, "id")?,
        summary: said(&payload, "summary").unwrap_or_default(),
        question: parse(&question).ok()?,
        by,
        piece: spawn.and_then(|spawn| unit_of(spawn)).map(str::to_string),
        at: event.recorded_at,
        answers: Vec::new(),
    })
}

/// The payload of a `DecisionMade` that carries `question`, and that `question`; `None` for any
/// other event, a `question` of `null` read as an absent one.
fn raised(event: &Event) -> Option<(Value, Value)> {
    if event.type_ != TYPE_DECISION_MADE {
        return None;
    }
    let payload: Value = event.decode()?;
    let question = payload.get("question").filter(|q| !q.is_null())?.clone();
    Some((payload, question))
}

/// THE SHAPE: `question` as a [`Question`], or the first part it lacks, in the order spec, quote,
/// choices, each choice's name and what it leads to, recommends. A part is lacking when it is
/// absent, blank or not text, and `recommends` also when it is none of the choices. It reads each
/// part by its key, so a question or a choice written as an array lacks every one.
fn parse(question: &Value) -> Result<Question, String> {
    let part = |key: &str| said(question, key).ok_or_else(|| key.to_string());
    let (spec, quote) = (part("spec")?, part("quote")?);
    let listed = question.get("choices").and_then(Value::as_array);
    let choices = (listed.filter(|listed| !listed.is_empty()))
        .ok_or("choices")?
        .iter()
        .enumerate()
        .map(|(n, choice)| {
            let part = |key: &str| said(choice, key).ok_or_else(|| format!("choices[{n}].{key}"));
            Ok(Choice {
                choice: part("choice")?,
                leads_to: part("leads_to")?,
            })
        })
        .collect::<Result<Vec<Choice>, String>>()?;
    let recommends = part("recommends")?;
    if !choices.iter().any(|choice| choice.choice == recommends) {
        return Err("recommends".to_string());
    }
    Ok(Question {
        spec,
        quote,
        choices,
        recommends,
    })
}

/// The text `object` holds under `key`, as given; `None` when it holds none, or only blanks.
fn said(object: &Value, key: &str) -> Option<String> {
    let text = object.get(key)?.as_str()?;
    (!text.trim().is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::TYPE_LESSON_LEARNED;
    use crate::prompt_surface::{
        ANSWER_REFUSED_HELD, ANSWER_REFUSED_NO_QUESTION, ANSWER_REFUSED_SPAWN,
    };
    use crate::run::TYPE_RUN_STARTED;
    use crate::test_support::{
        a_question, an_owed, answer_held_id_rows, answer_rows, answering, asking_about, at, ev_at,
        ev_value, held_id_rows, named, not_knowing, question_rows, raising, ANSWER_ID, QUESTION_ID,
    };
    use serde_json::json;
    use std::time::Duration;

    /// [`a_question`] as [`asked`] reads it, about `spec`.
    fn read_question(spec: &str) -> Question {
        let choice = |choice: &str, leads_to: &str| Choice {
            choice: choice.to_string(),
            leads_to: leads_to.to_string(),
        };
        Question {
            spec: spec.to_string(),
            quote: "holds no work".to_string(),
            choices: vec![
                choice("wait", "the piece stops"),
                choice("go on", "the piece lands"),
            ],
            recommends: "go on".to_string(),
        }
    }

    /// A `DecisionMade` carrying `data` at log position `secs`, recorded `secs` after the epoch,
    /// stamped by `spawn` when given.
    fn recorded(data: Value, secs: u64, spawn: Option<&str>) -> Event {
        let mut event = ev_at(secs, TYPE_DECISION_MADE, data);
        event.recorded_at = at(secs);
        match spawn {
            Some(spawn) => event.with_meta(META_SPAWN, spawn),
            None => event,
        }
    }

    /// The guard's answer to `event` over the run read `run`, which holds every record of its id.
    fn judged(event: &Event, run: Option<&[Event]>) -> Result<(), String> {
        judged_over(event, run, run.unwrap_or_default())
    }

    /// The guard's answer to `event` over the run read `run` and a log holding `log`.
    fn judged_over(event: &Event, run: Option<&[Event]>, log: &[Event]) -> Result<(), String> {
        refuse_emit(event, run, |id| {
            let held = |e: &&Event| crate::run::graph_node_id(e).as_deref() == Some(id);
            Ok(log.iter().filter(held).cloned().collect())
        })
    }

    /// A QUESTION TAKES THE ID OF NO OTHER RECORD: one under the id a decision, a lesson or a
    /// finding holds is refused naming the holder's type, from the operator and from a run's spawn,
    /// whether the holder was recorded in the run or before it, and also when a question holds that
    /// id too.
    #[test]
    fn a_question_may_not_take_the_id_of_a_record_that_asks_none() {
        let started = || ev_at(2, TYPE_RUN_STARTED, json!({"run": "r"}));
        for (type_, holder, answer) in held_id_rows() {
            let id = holder["id"].as_str().unwrap();
            let question = |secs| recorded(raising(id, "wait?", &a_question()), secs, None);
            let held = |secs| ev_at(secs, type_, holder.clone());
            // (the case, the log)
            let cases = [
                ("before the run", vec![held(1), started()]),
                ("in the run", vec![started(), held(3)]),
                ("after a question", vec![started(), question(3), held(4)]),
                ("before a question", vec![started(), held(3), question(4)]),
            ];
            for (case, log) in cases {
                for run in [None, Some(&log[..])] {
                    assert_eq!(
                        judged_over(&question(9), run, &log),
                        answer,
                        "{id} {case}, by a spawn: {}",
                        run.is_some()
                    );
                }
            }
        }
    }

    /// A question whose holders cannot be read is refused with the read's error, and one the shape
    /// refuses reads none.
    #[test]
    fn the_holders_are_read_for_a_whole_question_alone() {
        let judged = |data| {
            let event = recorded(data, 1, None);
            refuse_emit(&event, None, |id| Err(format!("read {id}")))
        };
        assert_eq!(
            judged(raising("q-1", "s", &a_question())),
            Err("read q-1".to_string())
        );
        for unread in [json!({"id": "d-1"}), json!({"id": "q-1", "question": {}})] {
            assert_ne!(
                judged(unread.clone()),
                Err("read q-1".to_string()),
                "{unread}"
            );
        }
    }

    /// THE EMIT GUARD answers each question row as the table says, stamped or not, and every row
    /// it passes reads as a question, so none lands that a reader takes for a decision.
    #[test]
    fn the_guard_refuses_a_question_lacking_a_part_and_every_one_it_passes_is_a_question() {
        for (case, payload, answer) in question_rows() {
            for spawn in [None, Some("u1/implementer#0")] {
                let event = recorded(payload.clone(), 1, spawn);
                assert_eq!(judged(&event, None), answer, "{case}, by {spawn:?}");
                if answer.is_ok() {
                    assert!(is_question(&event), "{case}, by {spawn:?}");
                }
            }
        }
    }

    /// The refusal's own words, for a question lacking a part, one that rules, one under another
    /// record's id and one that would replace an earlier run's: the text an agent or a person
    /// reads, whole.
    #[test]
    fn each_refusal_says_what_is_wrong_and_what_to_do() {
        let run = [
            recorded(raising("q-1", "s", &a_question()), 1, None),
            recorded(json!({"id": "d-1", "summary": "s"}), 1, None),
            ev_at(2, TYPE_RUN_STARTED, json!({"run": "r2"})),
        ];
        let lacking = json!({"id": "q\"1", "question": {"spec": "s.md"}});
        let ruling = json!({"id": "q-1", "question": a_question(), "owed": an_owed()});
        let taking = raising("d-1", "s", &a_question());
        let replacing = raising("q-1", "s", &a_question());
        // (the payload, the run read, the refusal)
        let cases = [
            (
                lacking,
                None,
                "refusing to emit DecisionMade \"q\\\"1\": its question lacks `quote`. A question \
                 has an `id` of its own and a `question` object of `spec`, the path of the spec \
                 it is about; `quote`, the words it is about; `choices`, a list of at least one \
                 object of `choice` and `leads_to`, what that choice leads to; and `recommends`, \
                 the one of those choices it recommends, spelled as its `choice` is. Each is text \
                 that is not blank.",
            ),
            (
                ruling,
                None,
                "refusing to emit DecisionMade \"q-1\": it carries both `question` and `owed`, and \
                 a question decides nothing. Raise the question without `owed`, and record a \
                 decision under an id of its own.",
            ),
            (
                taking,
                Some(&run[..]),
                "refusing to emit DecisionMade \"d-1\": a DecisionMade that asks no question holds \
                 that id, and this question would read as that record. Pick a new id.",
            ),
            (
                replacing,
                Some(&run[..]),
                "refusing to emit DecisionMade \"q-1\": a question raised before this run holds \
                 that id, and this one would replace it. Pick a new id.",
            ),
        ];
        for (payload, run, refusal) in cases {
            assert_eq!(
                judged(&recorded(payload, 9, None), run),
                Err(refusal.to_string())
            );
        }
    }

    /// AN EARLIER RUN'S QUESTION IS NEVER REPLACED by a run's spawn: over the run read its emit is
    /// judged by, an id a question recorded before the latest `RunStarted` holds is refused, and
    /// an id held by this run's question or by none, or any question's id when no run has started,
    /// passes.
    #[test]
    fn a_spawn_may_not_reuse_the_id_of_a_question_raised_before_its_run() {
        let question = |secs| recorded(raising("q-1", "s", &a_question()), secs, None);
        let started = |secs| ev_at(secs, TYPE_RUN_STARTED, json!({"run": "r"}));
        // (the case, the run read, whether the emit is refused)
        let cases = [
            ("no record", vec![], false),
            ("no run started", vec![question(1)], false),
            ("asked before the run", vec![question(1), started(2)], true),
            ("asked in the run", vec![started(1), question(2)], false),
            (
                "asked between two runs' starts",
                vec![started(1), question(2), started(3)],
                true,
            ),
        ];
        for (case, run, refused) in cases {
            let emit = recorded(
                raising("q-1", "again", &a_question()),
                9,
                Some("p/implementer#0"),
            );
            assert_eq!(judged(&emit, Some(&run)).is_err(), refused, "{case}");
        }
        let other = recorded(raising("q-2", "s", &a_question()), 9, None);
        assert_eq!(judged(&other, Some(&[question(1), started(2)])), Ok(()));
    }

    /// Only a `DecisionMade` whose `question` is whole is a question, and the guard's question step
    /// judges nothing else.
    #[test]
    fn only_a_decision_carrying_a_whole_question_is_a_question() {
        let whole = || raising("q-1", "s", &a_question());
        // (the case, the event, whether it is a question)
        let cases = [
            ("a question", ev_value(TYPE_DECISION_MADE, whole()), true),
            (
                "a decision with no question",
                ev_value(TYPE_DECISION_MADE, json!({"id": "d"})),
                false,
            ),
            (
                "a question of null",
                ev_value(TYPE_DECISION_MADE, json!({"id": "d", "question": null})),
                false,
            ),
            (
                "a payload that is an array",
                ev_value(TYPE_DECISION_MADE, json!(["d", "s"])),
                false,
            ),
            (
                "a lesson carrying a question",
                ev_value(TYPE_LESSON_LEARNED, whole()),
                false,
            ),
        ];
        for (case, event, is) in cases {
            assert_eq!(is_question(&event), is, "{case}");
            assert_eq!(judged(&event, None), Ok(()), "{case}");
        }
        let partial = json!({"id": "q", "question": {"spec": "s.md"}});
        assert!(!is_question(&ev_value(TYPE_DECISION_MADE, partial)));
        let unnamed = json!({"question": a_question()});
        assert!(!is_question(&ev_value(TYPE_DECISION_MADE, unnamed)));
    }

    /// WHO ASKED, AND ON WHICH PIECE: the stamp's role and unit, whatever `by` the record gives;
    /// with no stamp, or an empty one, the `by` it gives, and `no name given` for one that gives
    /// none, a blank one or one that is not text.
    #[test]
    fn a_question_reads_who_asked_it_and_on_which_piece() {
        // (the stamp, the `by`, who asked, the piece)
        let cases = [
            (
                Some("u1/implementer#2"),
                json!("byran"),
                "implementer",
                Some("u1"),
            ),
            (
                Some("u1/lens:sdet#0~retry1"),
                Value::Null,
                "lens:sdet",
                Some("u1"),
            ),
            (Some("plan/replan#1"), Value::Null, "replan", Some("plan")),
            (Some("s-1"), Value::Null, "s-1", None),
            (Some(""), json!("byran"), "byran", None),
            (None, json!("byran"), "byran", None),
            (None, json!("  "), "no name given", None),
            (None, json!(7), "no name given", None),
            (None, Value::Null, "no name given", None),
        ];
        for (stamp, by, who, piece) in cases {
            let mut data = raising("q-1", "s", &a_question());
            data["by"] = by.clone();
            assert_eq!(
                asked(&[recorded(data, 7, stamp)]),
                [Asked {
                    id: "q-1".to_string(),
                    summary: "s".to_string(),
                    question: read_question("specs/x.md"),
                    by: who.to_string(),
                    piece: piece.map(str::to_string),
                    at: at(7),
                    answers: vec![],
                }],
                "stamped {stamp:?}, by {by}"
            );
        }
    }

    /// THE FOLD over a log: each id once, in the order it was first asked, a restated one with its
    /// newest words and its first asker and time, and one a later record restates without
    /// `question`, or names in `supersedes`, still asked.
    #[test]
    fn the_fold_keeps_every_question_and_restates_one_in_place() {
        let about = |spec: &str| {
            let mut question = a_question();
            question["spec"] = json!(spec);
            question
        };
        let events = [
            recorded(
                raising("q-1", "first", &about("a.md")),
                1,
                Some("u1/implementer#0"),
            ),
            recorded(raising("q-2", "other", &about("b.md")), 2, None),
            ev_at(3, TYPE_RUN_STARTED, json!({"run": "r2"})),
            recorded(raising("q-1", "newer", &about("c.md")), 4, None),
            recorded(json!({"id": "q-2", "summary": "a decision"}), 5, None),
            recorded(json!({"id": "d-1", "supersedes": "q-1"}), 6, None),
            recorded(json!({"id": "q-3", "question": {"spec": "d.md"}}), 7, None),
        ];
        let read =
            |id: &str, summary: &str, spec: &str, by: &str, piece: Option<&str>, secs| Asked {
                id: id.to_string(),
                summary: summary.to_string(),
                question: read_question(spec),
                by: by.to_string(),
                piece: piece.map(str::to_string),
                at: at(secs),
                answers: vec![],
            };
        assert_eq!(
            asked(&events),
            [
                read("q-1", "newer", "c.md", "implementer", Some("u1"), 1),
                read("q-2", "other", "b.md", "no name given", None, 2),
            ]
        );
    }

    /// A log whose question [`QUESTION_ID`] was asked at second 1, then `answers`, each `(its
    /// payload, the spawn stamped on it)`, a second apart from second 2.
    fn answered_log(answers: &[(Value, Option<&str>)]) -> Vec<Event> {
        let asked = recorded(raising(QUESTION_ID, "wait?", &a_question()), 1, None);
        let later = (answers.iter().zip(2..))
            .map(|((answer, spawn), secs)| recorded(answer.clone(), secs, *spawn));
        std::iter::once(asked).chain(later).collect()
    }

    /// WHICH ANSWER STANDS: the latest that says something settles its question, whether its words
    /// are a choice or the answerer's own, and settles no other; an "I don't know" is kept with
    /// who said it and when, settles nothing and replaces nothing; and a record that reached the
    /// log stamped by a run's spawn, that is no whole answer, or that answers before its question
    /// was asked, is no answer. A question restated once answered stays settled.
    #[test]
    fn the_latest_answer_that_says_something_stands_and_an_unknown_settles_nothing() {
        let says = |id: &str, words: &str| (answering(id, QUESTION_ID, words), None);
        let unknown = |id: &str| (not_knowing(id, QUESTION_ID), None);
        let by = |(payload, spawn): (Value, Option<&'static str>), name: &str| {
            (named(payload, name), spawn)
        };
        let answer = |id: &str, says: Option<&str>, by: &str, secs| Answer {
            id: id.to_string(),
            says: says.map(str::to_string),
            by: by.to_string(),
            at: at(secs),
        };
        let nameless = "no name given";
        let restated = (raising(QUESTION_ID, "wait longer?", &a_question()), None);
        // (the case, the records after the question, its answers, the id of the one that stands)
        type Row<'a> = (
            &'a str,
            Vec<(Value, Option<&'a str>)>,
            Vec<Answer>,
            Option<&'a str>,
        );
        let rows: Vec<Row> = vec![
            ("no answer", vec![], vec![], None),
            (
                "a choice, by a name",
                vec![by(says("a-1", "go on"), "byran")],
                vec![answer("a-1", Some("go on"), "byran", 2)],
                Some("a-1"),
            ),
            (
                "the answerer's own words, by a blank name",
                vec![by(says("a-1", "neither"), " ")],
                vec![answer("a-1", Some("neither"), nameless, 2)],
                Some("a-1"),
            ),
            (
                "a later answer",
                vec![says("a-1", "wait"), by(says("a-2", "go on"), "byran")],
                vec![
                    answer("a-1", Some("wait"), nameless, 2),
                    answer("a-2", Some("go on"), "byran", 3),
                ],
                Some("a-2"),
            ),
            (
                "an I don't know",
                vec![by(unknown("a-1"), "byran")],
                vec![answer("a-1", None, "byran", 2)],
                None,
            ),
            (
                "those words said",
                vec![
                    says("a-1", "I don't know"),
                    says("a-2", " i don\u{2019}t KNOW. "),
                ],
                vec![
                    answer("a-1", None, nameless, 2),
                    answer("a-2", None, nameless, 3),
                ],
                None,
            ),
            (
                "words that only hold those",
                vec![says("a-1", "I don't know, so wait")],
                vec![answer("a-1", Some("I don't know, so wait"), nameless, 2)],
                Some("a-1"),
            ),
            (
                "an I don't know after an answer",
                vec![says("a-1", "wait"), unknown("a-2")],
                vec![
                    answer("a-1", Some("wait"), nameless, 2),
                    answer("a-2", None, nameless, 3),
                ],
                Some("a-1"),
            ),
            (
                "an answer after an I don't know",
                vec![unknown("a-1"), says("a-2", "wait")],
                vec![
                    answer("a-1", None, nameless, 2),
                    answer("a-2", Some("wait"), nameless, 3),
                ],
                Some("a-2"),
            ),
            (
                "an answer to another question",
                vec![
                    (raising("q-2", "s", &a_question()), None),
                    (answering("a-1", "q-2", "wait"), None),
                ],
                vec![],
                None,
            ),
            (
                "a question restated once answered",
                vec![says("a-1", "wait"), restated],
                vec![answer("a-1", Some("wait"), nameless, 2)],
                Some("a-1"),
            ),
            (
                "a stamped answer, one of no form, and a decision that supersedes the question",
                vec![
                    (
                        answering("a-1", QUESTION_ID, "wait"),
                        Some("u1/implementer#0"),
                    ),
                    (
                        json!({"id": "a-2", "answer": {"question": QUESTION_ID}}),
                        None,
                    ),
                    (json!({"id": "d-1", "supersedes": QUESTION_ID}), None),
                ],
                vec![],
                None,
            ),
        ];
        for (case, later, answers, stands) in rows {
            let log = answered_log(&later);
            let read = asked(&log);
            let question = read.iter().find(|q| q.id == QUESTION_ID).expect("asked");
            assert_eq!(question.answers, answers, "{case}");
            assert_eq!(question.standing().map(|a| a.id.as_str()), stands, "{case}");
            let is_open = open(&log).iter().any(|q| q.id == QUESTION_ID);
            assert_eq!(is_open, stands.is_none(), "{case}: whether it is open");
        }
        let mut early = answered_log(&[says("a-1", "wait")]);
        early.reverse();
        assert_eq!(asked(&early)[0].answers, [], "answered before it was asked");
    }

    /// SETTLED ALONE: an answer to one question leaves every other open, in the order they were
    /// asked.
    #[test]
    fn an_answer_settles_the_question_it_names_and_no_other() {
        let ask = |id: &str, secs| recorded(raising(id, "s", &a_question()), secs, None);
        let mut log = vec![ask("q-1", 1), ask("q-2", 2), ask("q-3", 3)];
        log.push(recorded(answering("a-1", "q-2", "wait"), 4, None));
        let ids = |questions: Vec<Asked>| questions.into_iter().map(|q| q.id).collect::<Vec<_>>();
        assert_eq!(ids(open(&log)), ["q-1", "q-3"]);
        assert_eq!(ids(asked(&log)), ["q-1", "q-2", "q-3"]);
    }

    /// THE EMIT GUARD answers the operator each answer row as the table says, over a log holding
    /// the question it names, and every row it passes reads as an answer, so none lands that a
    /// reader takes for a decision. A run's spawn's row is refused whatever it holds and whatever
    /// name it gives, and a row that reached the log so stamped reads as no answer.
    #[test]
    fn the_guard_takes_a_whole_answer_from_the_operator_alone() {
        let log = answered_log(&[]);
        for (case, payload, answer) in answer_rows() {
            let id = debug_escaped(payload["id"].as_str().unwrap());
            let event = recorded(payload.clone(), 9, None);
            assert_eq!(judged_over(&event, None, &log), answer, "{case}");
            assert!(answer.is_err() || asks_or_answers(&event), "{case}");
            let stamped = recorded(named(payload, "byran"), 9, Some("u1/implementer#0"));
            assert_eq!(
                judged_over(&stamped, Some(&log), &log),
                Err(fill(ANSWER_REFUSED_SPAWN, &[("id", &id)])),
                "{case}, by a spawn"
            );
            assert!(!asks_or_answers(&stamped), "{case}, by a spawn");
        }
    }

    /// AN ANSWER HAS AN ID OF ITS OWN: one under the id a decision, a lesson, a finding, its own
    /// question or an earlier answer holds is refused naming the holder's type. It answers a
    /// question whose id a later ruling holds too, and no record that asks none.
    #[test]
    fn an_answer_takes_no_held_id_and_names_a_record_that_asks() {
        let mut log = answered_log(&[(answering("a-1", QUESTION_ID, "wait"), None)]);
        log.push(recorded(
            json!({"id": QUESTION_ID, "summary": "ruled"}),
            5,
            None,
        ));
        let answer_to = |id: &str, question: &str| {
            judged_over(
                &recorded(answering(id, question, "go on"), 9, None),
                None,
                &log,
            )
        };
        let held = |id: &str| {
            Err(fill(
                ANSWER_REFUSED_HELD,
                &[("id", id), ("type", TYPE_DECISION_MADE)],
            ))
        };
        assert_eq!(answer_to("a-1", QUESTION_ID), held("a-1"));
        assert_eq!(answer_to(QUESTION_ID, QUESTION_ID), held(QUESTION_ID));
        assert_eq!(answer_to(ANSWER_ID, QUESTION_ID), Ok(()));
        assert_eq!(
            answer_to(ANSWER_ID, "a-1"),
            Err(fill(
                ANSWER_REFUSED_NO_QUESTION,
                &[("id", ANSWER_ID), ("question", "a-1")]
            )),
            "an answer asks nothing"
        );
        for (type_, holder, refusal) in answer_held_id_rows() {
            let id = holder["id"].as_str().unwrap();
            let log = [&log[..], &[ev_at(6, type_, holder.clone())]].concat();
            let answer = recorded(answering(id, QUESTION_ID, "go on"), 9, None);
            assert_eq!(judged_over(&answer, None, &log), refusal, "{id}");
        }
    }

    /// The refusal's own words for each answer the guard refuses: the text a person or an agent
    /// reads, whole.
    #[test]
    fn each_refused_answer_says_what_is_wrong_and_what_to_do() {
        let log = answered_log(&[(json!({"id": "d-1", "summary": "s"}), None)]);
        // (the payload, the spawn stamped on it, the refusal)
        let cases = [
            (
                answering("a\"1", QUESTION_ID, "go on"),
                Some("u1/implementer#0"),
                "refusing to emit DecisionMade \"a\\\"1\": a run's spawn wrote it, and only the \
                 orchestrator or a person answers a question about a spec, at the terminal, \
                 whatever name the record gives. Record what you decided without `answer`.",
            ),
            (
                json!({"id": "a-1", "answer": {"question": QUESTION_ID}}),
                None,
                "refusing to emit DecisionMade \"a-1\": its answer lacks exactly one of `says` and \
                 `unknown`. An answer has an `id` of its own and an `answer` object of `question`, \
                 the id of the question it answers, and exactly one of `says`, one of that \
                 question's choices or words of your own, and `unknown`: true, an \"I don't know\" \
                 that settles nothing.",
            ),
            (
                json!({"id": "a-1", "owed": an_owed(),
                       "answer": {"question": QUESTION_ID, "says": "go on"}}),
                None,
                "refusing to emit DecisionMade \"a-1\": it carries both `answer` and `owed`, and an \
                 answer settles the question it names and nothing else. Answer without `owed`, and \
                 record a decision under an id of its own.",
            ),
            (
                answering("d-1", QUESTION_ID, "go on"),
                None,
                "refusing to emit DecisionMade \"d-1\": a DecisionMade holds that id, and an answer \
                 has an id of its own. Pick a new id; a later answer to a question replaces an \
                 earlier one whatever their ids.",
            ),
            (
                answering("a-1", "q\"2", "go on"),
                None,
                "refusing to emit DecisionMade \"a-1\": it answers \"q\\\"2\", and no question on \
                 the log has that id. `rigger owed` lists each open question with its id.",
            ),
        ];
        for (payload, spawn, refusal) in cases {
            assert_eq!(
                judged_over(&recorded(payload, 9, spawn), None, &log),
                Err(refusal.to_string())
            );
        }
    }

    /// A QUESTION READS WITH ITS ANSWERS, after its own words and in the order they were
    /// recorded, each with its id, who and when: the one that stands, each earlier one marked
    /// replaced, and each "I don't know" as said and settling nothing, all on one line in a list.
    #[test]
    fn a_question_renders_each_answer_with_who_when_and_whether_it_was_replaced() {
        let says = |id: &str, words: &str| (answering(id, QUESTION_ID, words), None);
        let sam = |id: &str| (named(not_knowing(id, QUESTION_ID), "sam"), None);
        let unknown = |id: &str, secs: u32| {
            format!(
                "; {id} \"I don't know\" said by sam at 1970-01-01T00:00:0{secs}Z, which settles \
                 nothing"
            )
        };
        let answer = |id: &str, secs: u32, end: &str| {
            format!("; {id} answered by no name given at 1970-01-01T00:00:0{secs}Z: {end}")
        };
        // (the case, the answers, what the line ends with after the question)
        let rows = [
            ("no answer", vec![], String::new()),
            ("an I don't know", vec![sam("a-1")], unknown("a-1", 2)),
            (
                "one answer",
                vec![says("a-1", "go on")],
                answer("a-1", 2, "\"go on\""),
            ),
            (
                "an answer, an I don't know, then two more answers",
                vec![
                    says("a-1", "wait"),
                    sam("a-2"),
                    says("a-3", "go on"),
                    says("a-4", "neither:\nsplit it"),
                ],
                [
                    answer("a-1", 2, "\"wait\" (replaced)"),
                    unknown("a-2", 3),
                    answer("a-3", 4, "\"go on\" (replaced)"),
                    answer("a-4", 5, "\"neither:\nsplit it\""),
                ]
                .concat(),
            ),
        ];
        let unanswered = line(&asked(&answered_log(&[]))[0]);
        for (case, answers, end) in rows {
            let question = &asked(&answered_log(&answers))[0];
            assert_eq!(line(question), format!("{unanswered}{end}"), "{case}");
            assert_eq!(
                one_line(question),
                format!("{unanswered}{}", end.replace('\n', " ")),
                "{case}, in a list"
            );
        }
    }

    /// THE ONE RENDERER prints the whole question with who asked, when, and the piece where there
    /// was one, its words as given.
    #[test]
    fn a_question_renders_whole_with_who_asked_when_and_on_which_piece() {
        // (the stamp, the head of the line)
        let cases = [
            (
                Some("u1/implementer#0"),
                "q-x asked by implementer on u1 at 1970-01-02T00:00:01Z",
            ),
            (None, "q-x asked by no name given at 1970-01-02T00:00:01Z"),
        ];
        for (stamp, head) in cases {
            let event = recorded(raising(QUESTION_ID, "wait?", &a_question()), 86_401, stamp);
            assert_eq!(
                asked(&[event]).iter().map(line).collect::<Vec<_>>(),
                [format!(
                    "{head} about specs/x.md: wait? (quotes: \"holds no work\"; choices: (1) wait, \
                     leading to: the piece stops; (2) go on, leading to: the piece lands; \
                     recommends: go on)"
                )]
            );
        }
    }

    /// ONE TEST OF WHAT A QUESTION IS ABOUT: a question is about a spec when both paths name one
    /// file of the project, however each is written; two paths outside the project are one
    /// spec only when they read the same.
    #[cfg(any(feature = "store", not(feature = "core")))]
    #[test]
    fn a_question_is_about_the_spec_its_path_names_however_either_is_written() {
        // (the path the question gives, the spec, whether it is about it)
        let rows = [
            ("specs/x.md", "specs/x.md", true),
            ("./specs/x.md", "specs/x.md", true),
            ("specs/x.md", "./specs/../specs/x.md", true),
            ("/repo/specs/x.md", "specs/x.md", true),
            ("specs/x.md", "/repo/specs/x.md", true),
            ("specs/x.md", "specs/y.md", false),
            ("x.md", "specs/x.md", false),
            ("/other/specs/x.md", "specs/x.md", false),
            ("/other/x.md", "/other/x.md", true),
            ("/other/x.md", "/other/y.md", false),
            ("../x.md", "../x.md", true),
        ];
        for (path, spec, about) in rows {
            let [question] = &asked(&[recorded(asking_about("q-1", path), 1, None)])[..] else {
                panic!("one question");
            };
            assert_eq!(
                is_about(question, spec, Path::new("/repo")),
                about,
                "{path} about {spec}"
            );
        }
    }

    /// THE OPEN QUESTIONS ABOUT A RUN'S SPEC are those of every run, in the order they were asked,
    /// two on the same words apart: none for a run whose spec no question is about, and no answer
    /// at all for a run started with no spec or with no run started.
    #[cfg(any(feature = "store", not(feature = "core")))]
    #[test]
    fn the_open_questions_about_a_run_are_those_about_its_spec_from_any_run() {
        let ask = |id: &str, spec: &str, secs| recorded(asking_about(id, spec), secs, None);
        let start = |spec: &str, secs| {
            ev_at(
                secs,
                TYPE_RUN_STARTED,
                json!({"run": format!("r{secs}"), "spec": spec}),
            )
        };
        let log = |spec: &str| {
            vec![
                ask("q-before", "specs/x.md", 1),
                start("specs/z.md", 2),
                ask("q-earlier", "/repo/specs/x.md", 3),
                ask("q-other", "specs/y.md", 4),
                start(spec, 5),
                ask("q-now", "./specs/x.md", 6),
                ask("q-again", "./specs/x.md", 7),
            ]
        };
        let no_run = vec![ask("q-before", "specs/x.md", 1)];
        // (the case, the log, the ids open about its run)
        type Row<'a> = (&'a str, Vec<Event>, Option<&'a [&'a str]>);
        let rows: [Row; 5] = [
            (
                "a run several ask about",
                log("specs/x.md"),
                Some(&["q-before", "q-earlier", "q-now", "q-again"]),
            ),
            (
                "a run one asks about",
                log("specs/y.md"),
                Some(&["q-other"]),
            ),
            ("a run none asks about", log("specs/w.md"), Some(&[])),
            ("a run with no spec", log(""), None),
            ("no run", no_run, None),
        ];
        for (case, log, ids) in rows {
            let found = open_about_run(&log, Path::new("/repo"));
            let found: Option<Vec<&str>> =
                (found.as_ref()).map(|open| open.iter().map(|q| q.id.as_str()).collect());
            assert_eq!(found.as_deref(), ids, "{case}");
        }
    }

    /// A QUESTION LISTED AS OWED opens with its age in whole seconds, none for one recorded later
    /// than now, and prints on one line whatever line breaks its words hold.
    #[test]
    fn an_owed_question_prints_on_one_line_after_its_age_in_whole_seconds() {
        let [question] = &asked(&[recorded(asking_about("q-1", "s.md"), 100, None)])[..] else {
            panic!("one question");
        };
        assert!(
            line(question).contains("holds\nno work"),
            "its words are as given"
        );
        let ms = Duration::from_millis;
        for (now, age) in [
            (at(99), "0s"),
            (at(100), "0s"),
            (at(100) + ms(999), "0s"),
            (at(101), "1s"),
            (at(7300), "7200s"),
        ] {
            assert_eq!(
                owed_line(question, now),
                format!(
                    "{age} q-1 asked by no name given at 1970-01-01T00:01:40Z about s.md: wait? \
                     (quotes: \"holds no work\"; choices: (1) wait, leading to: the piece stops; \
                     (2) go on, leading to: the piece lands; recommends: go on)"
                )
            );
        }
    }
}
