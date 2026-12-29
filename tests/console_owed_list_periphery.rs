//! Periphery tests for spec 213: the console's Briefing tab lists what is owed. The built binary's
//! dash is asked for the list over a real project beside `rigger owed`, as the age bound is
//! declared, cannot be read, and an obligation is closed; the route is proven to be asked for by
//! itself; and the served page's own script is run under node, over the stand-in browser of
//! `console_page`, for what a person reads of each obligation, of the built dash's own answers too,
//! what reads in the list's place with no obligation open or no readable store, and when the page
//! asks again.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    append_run_events, emit, emit_decision, init_event_log, open_obligations_at, rigger_file,
    run_rigger, run_rigger_ok, seed_aged_decision, seed_run_events, temp_rigger_project,
};
use common::fixtures::{answering, asking_about, at, open_obligation};
use common::served::{
    body_of, fetch_served, get_raw_reading_owed, get_raw_reading_runs, header_value, http_probe,
    split_response,
};
use common::workflow_probe::write_workflow;
use rigger::config::RIGGER_DIR;
use rigger::console::unix_seconds;
use rigger::contextgraph::{Graph, TYPE_DECISION_MADE};
use rigger::dash::{OwedView, RunsView};
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::Store;
use rigger::prompt_surface::NOTHING_OWED;
use rigger::run::list::Archive;
use rigger::run::TYPE_RUN_STARTED;
use serde_json::{json, Value};
use std::time::{Duration, SystemTime};

/// The route the page asks for the list.
const OWED: &str = "/api/console/owed";

/// The `DecisionMade` payload of obligation `id`, every field of it told apart by that id.
fn owing(id: &str) -> Value {
    json!({"id": id, "summary": format!("{id} is due"), "owed": {
        "owner": format!("{id}'s owner"), "reason": format!("{id}'s reason"), "closes": format!("{id}'s end"),
    }})
}

/// GIVEN one running dash over a project holding an obligation from an earlier run and one from the
/// current run, WHEN it is asked for what is owed with no age bound declared, with one declared, with
/// one that cannot be read, and once the older is closed, THEN each answer lists the open ones oldest
/// first with every field, its age, and whether it is overdue, beside the bound line; and
/// `rigger owed` prints the same obligations, the same marks and the same bound line. GIVEN no log,
/// THEN nothing is listed and none is made.
#[test]
fn the_built_dash_lists_the_obligations_rigger_owed_prints() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    assert_eq!(json_at(&served, OWED)["obligations"], json!([]), "no log");
    assert!(
        !rigger_file(root, "events.db").exists(),
        "the read makes no log"
    );

    init_event_log(root);
    seed_run_events(root, &[(TYPE_RUN_STARTED, r#"{"run":"r1"}"#)]);
    seed_aged_decision(root, &owing("o-1"), Duration::from_secs(7200));
    seed_run_events(root, &[(TYPE_RUN_STARTED, r#"{"run":"r2"}"#)]);
    emit(root, TYPE_DECISION_MADE, &owing("o-2").to_string());

    let rigger_dir = root.join(RIGGER_DIR);
    let declare = |bound: &str| {
        write_workflow(
            &rigger_dir,
            &format!("defaults:\n  obligation_age_bound: {bound}\n"),
        )
    };
    declare("soon");
    let unreadable = rigger::config_store::read_scratch_defaults(&rigger_dir).unwrap_err();
    std::fs::remove_file(rigger_dir.join("workflow.yml")).unwrap();
    let hour = "an obligation older than 3600s is overdue (defaults.obligation_age_bound in \
                .rigger/workflow.yml)";
    // (the case, the step taken before the calls, each id listed and whether it is overdue, the
    // bound line)
    type Case<'a> = (&'a str, Box<dyn Fn() + 'a>, &'a [(&'a str, bool)], String);
    let cases: [Case; 4] = [
        (
            "no bound declared",
            Box::new(|| {}),
            &[("o-1", false), ("o-2", false)],
            "no obligation age bound declared (defaults.obligation_age_bound in \
             .rigger/workflow.yml): nothing is marked overdue"
                .to_string(),
        ),
        (
            "a bound of an hour",
            Box::new(|| declare("3600")),
            &[("o-1", true), ("o-2", false)],
            hour.to_string(),
        ),
        (
            "a bound that is no number",
            Box::new(|| declare("soon")),
            &[("o-1", false), ("o-2", false)],
            format!(
                "the obligation age bound could not be read from .rigger/workflow.yml: {unreadable}"
            ),
        ),
        (
            "the older one closed",
            Box::new(|| {
                declare("3600");
                let closer = json!({"id": "o-1-done", "summary": "done", "supersedes": "o-1"});
                emit(root, TYPE_DECISION_MADE, &closer.to_string());
            }),
            &[("o-2", false)],
            hour.to_string(),
        ),
    ];
    for (case, step, listed, bound) in cases {
        step();
        let early = SystemTime::now();
        let answer = json_at(&served, OWED);
        let late = SystemTime::now();

        let as_of = answer["as_of"].as_u64().unwrap_or_default();
        assert!(
            (unix_seconds(early)..=unix_seconds(late)).contains(&as_of),
            "{case}: {answer}"
        );
        let (first, last) = (
            open_obligations_at(root, early),
            open_obligations_at(root, late),
        );
        let ages: Vec<Value> = (first.iter().zip(&last).enumerate())
            .map(|(at, (first, last))| {
                let age = answer["obligations"][at]["age"].as_u64();
                let between = first.age.as_secs()..=last.age.as_secs();
                assert!(
                    age.is_some_and(|age| between.contains(&age)),
                    "{case}: {answer}"
                );
                json!(age)
            })
            .collect();
        let rows: Vec<Value> = (listed.iter().zip(&ages))
            .map(|((id, overdue), age)| {
                json!({"id": id, "summary": format!("{id} is due"), "owner": format!("{id}'s owner"),
                       "reason": format!("{id}'s reason"), "closes": format!("{id}'s end"),
                       "age": age, "overdue": overdue})
            })
            .collect();
        assert_eq!(
            answer,
            json!({"as_of": as_of, "bound": bound, "questions": 0, "obligations": rows}),
            "{case}"
        );

        let printed = run_rigger_ok(root, &["owed"]);
        let printed: Vec<&str> = (printed.lines())
            .map(|line| line.split_once("s o-").map_or(line, |(_, line)| line))
            .collect();
        let mut same: Vec<String> = (listed.iter())
            .map(|(id, overdue)| {
                let mark = if *overdue { " OVERDUE" } else { "" };
                let at = id.strip_prefix("o-").unwrap();
                format!(
                    "{at}{mark} {id}'s owner: {id} is due (why: {id}'s reason; closes: {id}'s end)"
                )
            })
            .collect();
        same.push(bound);
        assert_eq!(printed, same, "{case}: rigger owed");
    }
}

/// THE LIST IS ASKED FOR BY ITSELF: its route answers from the owed provider with every other
/// provider refusing to be asked, and the routes the page already asks are answered with the owed
/// provider refusing. A read that fails is a 500 carrying its reason, never an empty list.
#[test]
fn the_owed_route_reads_what_is_owed_alone_and_no_other_route_reads_it() {
    let read = || {
        let open = vec![open_obligation("o-1", "s", "lead", 61)];
        let bound = Some(Duration::from_secs(60));
        Ok(OwedView::of(
            open,
            0,
            at(1000),
            bound,
            "the line".to_string(),
        ))
    };
    // (the read, the status line, the content type, the body)
    let cases = [
        (
            get_raw_reading_owed(OWED, read),
            "HTTP/1.1 200 OK",
            "application/json",
            serde_json::to_string(&read().unwrap()).unwrap(),
        ),
        (
            get_raw_reading_owed(OWED, || Err("the log is no log".to_string())),
            "HTTP/1.1 500 Internal Server Error",
            "text/plain; charset=utf-8",
            "dash: reading the store failed: the log is no log".to_string(),
        ),
    ];
    for (raw, status, content_type, body) in cases {
        let (headers, served) = split_response(&raw);
        assert_eq!(
            (
                headers.lines().next(),
                header_value(headers, "Content-Type"),
                served
            ),
            (Some(status), Some(content_type), body.as_bytes())
        );
    }

    for unread in ["/api/console/snapshot", "/api/state"] {
        let answer = fetch_served(unread, &Graph::default());
        assert_eq!(answer.lines().next(), Some("HTTP/1.1 200 OK"), "{unread}");
    }
    let no_runs = || Ok(RunsView::of(&[], Archive::Read));
    let runs = get_raw_reading_runs("/api/console/runs", no_runs);
    let (headers, _) = split_response(&runs);
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"), "the runs");
}

/// `drive` with the answers it hands the page: `ONE`, one obligation, and `TWO`, that one and an
/// older, overdue one whose every field carries markup, judged at `AS_OF`, 23:30 on 1 January 2026
/// UTC, which is the next day in Tokyo and the same evening in New York.
fn over_the_answers(drive: &str) -> String {
    let row = |id: &str, text: &str, age: u64, overdue: bool| {
        let of = |field: &str| format!("{field} {text}");
        json!({"id": id, "summary": of("what"), "owner": of("who"), "reason": of("why"),
               "closes": of("end"), "age": age, "overdue": overdue})
    };
    let as_of = 1_767_310_200_u64;
    let answer =
        |rows: &[Value]| json!({"as_of": as_of, "bound": "the <b>bound</b>", "obligations": rows});
    let old = row("o-<i>1</i>", "<img src=x onerror=alert(1)>", 183_900, true);
    let new = row("o-2", "plain", 45, false);
    format!(
        "const AS_OF = {as_of}, ONE = {}, TWO = {}; {drive}",
        answer(std::slice::from_ref(&new)),
        answer(&[old, new.clone()])
    )
}

/// WHAT A ROW READS, in two zones: what is owed with the id that names it, by whom, why, what closes
/// it, how long it has been open, and `overdue` where the answer says so, each as the text it is, in
/// the order answered; and beside the list the bound line, as of when it was judged in the reader's
/// own zone.
#[test]
fn the_briefing_lists_each_obligation_as_text_with_its_age_and_overdue_mark() {
    let drive = over_the_answers(
        r#"
        same([el("owedTable").hidden, rows("owed"), note("owedBound")], [false, [], null], "before an answer");
        askedOwed[0](true, TWO); await settle();
        const M = "<img src=x onerror=alert(1)>";
        same(rows("owed"), [
          [["what " + M, "o-<i>1</i>"], ["who " + M], ["why " + M], ["end " + M], ["2 days 3 hours", "overdue"]],
          [["what plain", "o-2"], ["who plain"], ["why plain"], ["end plain"], ["45 seconds"]],
        ], "the rows, oldest first");
        const when = new Date(AS_OF * 1000).toLocaleString(undefined,
          { dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ });
        same([note("owedBound"), note("owedNone")], ["As of " + when + ": the <b>bound</b>", null], "the bound line");
        "#,
    );
    for tz in ["Asia/Tokyo", "America/New_York"] {
        let claim = format!("the Briefing lists what is owed as {tz} reads it");
        drive_page("#/brief", tz, true, &drive, &claim);
    }
}

/// HOW LONG IT HAS BEEN OPEN, in words: the largest unit the age fills and the one below it, a
/// zero one left out, on both sides of each unit's boundary.
#[test]
fn an_age_reads_in_its_two_largest_units() {
    // (the age in seconds, how it reads)
    let ages = [
        (0, "0 seconds"),
        (1, "1 second"),
        (59, "59 seconds"),
        (60, "1 minute"),
        (61, "1 minute 1 second"),
        (3_599, "59 minutes 59 seconds"),
        (3_600, "1 hour"),
        (3_661, "1 hour 1 minute"),
        (86_399, "23 hours 59 minutes"),
        (86_400, "1 day"),
        (86_460, "1 day"),
        (176_400, "2 days 1 hour"),
        (34_560_000, "400 days"),
    ];
    let drive = over_the_answers(&format!(
        r#"
        const row = ONE.obligations[0];
        ONE.obligations = {ages}.map(function([age]){{ return Object.assign({{}}, row, {{ age: age }}); }});
        askedOwed[0](true, ONE); await settle();
        same(rows("owed").map(function(cells){{ return cells[4]; }}),
          {ages}.map(function([_, said]){{ return [said]; }}), "the ages");
        "#,
        ages = json!(ages),
    ));
    drive_page("#/brief", "UTC", true, &drive, "an age reads in words");
}

/// WHEN THE PAGE ASKS: when the tab is shown and never while it is hidden, again on each recorded
/// decision, which alone opens or closes an obligation, and on no other event, and again once a
/// dropped stream is opened anew. A burst of decisions is one more request once the one under way
/// is in.
#[test]
fn the_page_asks_what_is_owed_when_the_tab_shows_and_when_a_decision_is_recorded() {
    let others = [
        "UnitStarted",
        "RunStarted",
        "LessonLearned",
        "ReviewFinding",
    ];
    let drive = over_the_answers(&format!(
        r#"
        await settle();
        push({decided});
        same(askedOwed.length, 0, "a hidden list asks for nothing");
        tab("brief");
        same(askedOwed.length, 1, "showing the tab asks");
        push({decided}); push({decided});
        same(askedOwed.length, 1, "one request under way and no other beside it");
        askedOwed[0](true, ONE); await settle();
        same([askedOwed.length, rows("owed").length], [2, 1], "one more, once it is in");
        askedOwed[1](true, TWO); await settle();
        same([askedOwed.length, rows("owed").length], [2, 2], "the newest answer stands and nothing waits");
        {others}.forEach(push);
        same(askedOwed.length, 2, "no other event asks");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        same(askedOwed.length, 3, "a stream opened anew asks");
        askedOwed[2](true, ONE); await settle();
        tab("plan"); push({decided});
        same(askedOwed.length, 3, "leaving the tab ends the following");
        "#,
        decided = json!(TYPE_DECISION_MADE),
        others = json!(others),
    ));
    let claim = "the page asks what is owed when a decision can change it";
    drive_page("", "UTC", true, &drive, claim);
}

/// AN EVENT BETWEEN THE FIRST ANSWER AND THE STREAM is not lost: opened on the tab, the page asks
/// before its stream is open, so it asks once more when the stream is.
#[test]
fn a_page_opened_on_the_tab_asks_what_is_owed_again_once_its_stream_is_open() {
    let drive = over_the_answers(
        r#"
        same([askedOwed.length, source], [1, null], "the tab asks before the stream is open");
        askedOwed[0](true, ONE); await settle();
        same([source.url, askedOwed.length], ["/api/console/stream?since=5", 2], "the open stream asks once more");
        "#,
    );
    let claim = "a page opened on the tab asks what is owed again";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// EACH LIST STANDS BY ITSELF, the console's core and snapshot failing to load: an answer for one
/// draws it while the other has none, and one that fails says why in its own place, as text and
/// with no row, note or bound line of an earlier answer, and leaves the other drawn.
#[test]
fn each_briefing_list_stands_when_the_other_or_the_rest_of_the_console_fails() {
    let runs = json!({"archive": {"state": "read"}, "runs": [
        {"set_out": {"kind": "not-recorded"}, "started": 0, "count": {"kind": "counted", "landed": 0, "planned": 1}},
    ]});
    let drive = over_the_answers(&format!(
        r#"
        const RUNS = {runs}, WHY = "dash: reading the store failed: <b>why</b>";
        // [the words in a list's place, how many rows its table shows]
        const place = function(list){{ return [note(list + "None"), el(list + "Table").hidden ? null : rows(list).length]; }};
        const both = function(){{ return [place("owed"), place("runs")]; }};
        askedOwed[0](true, TWO); await settle();
        same(both(), [[null, 2], [null, 0]], "what is owed is drawn while the runs are awaited");
        asked[0](false, WHY); await settle();
        same(both(), [[null, 2], ["The runs could not be read: " + WHY, null]], "and when they fail");
        tab("brief");
        asked[1](true, RUNS); askedOwed[1](false, WHY); await settle();
        same([both(), note("owedBound")],
          [[["What is owed could not be read: " + WHY, null], [null, 1]], null], "and the other way round");
        tab("brief"); askedOwed[2](true, ONE); await settle();
        same([both(), note("owedBound") === null], [[[null, 1], [null, 1]], false], "a store that is repaired");
        "#
    ));
    let claim = "each list of the Briefing stands by itself";
    drive_page("#/brief", "UTC", false, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWERS, over a log another project owes on too: the
/// project's own obligations from every run, oldest first, one recorded again keeping its place and
/// age with its newest words, markup as the text it is, `overdue` on the one past the declared bound
/// alone; and once that one is closed, the other. An instance named in the request changes nothing.
#[test]
fn the_briefing_reads_the_built_dashs_own_answers_of_what_is_owed() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    init_event_log(root);
    write_workflow(
        &root.join(RIGGER_DIR),
        "defaults:\n  obligation_age_bound: 10000\n",
    );
    seed_run_events(root, &[(TYPE_RUN_STARTED, r#"{"run":"r1"}"#)]);
    let hours = |n: u64| Duration::from_secs(n * 3600);
    seed_aged_decision(root, &owing("o-1"), hours(73));
    seed_run_events(root, &[(TYPE_RUN_STARTED, r#"{"run":"r2"}"#)]);
    seed_aged_decision(root, &owing("o-2"), hours(2));
    let mut again = owing("o-1");
    again["summary"] = json!("<b>newest</b> words");
    emit(root, TYPE_DECISION_MADE, &again.to_string());
    let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
    append_run_events(
        &Namespaced::new(&backend, "another"),
        &[(TYPE_DECISION_MADE, owing("x-1").to_string())],
    );

    let (_dash, served) = dash_over(root, state.path());
    let open = json_at(&served, &format!("{OWED}?instance=another"));
    let closer = json!({"id": "o-1-done", "summary": "done", "supersedes": "o-1"});
    emit(root, TYPE_DECISION_MADE, &closer.to_string());
    let closed = json_at(&served, OWED);

    let drive = format!(
        r#"
        const row = function(id, what, open){{
          return [[what, id], [id + "'s owner"], [id + "'s reason"], [id + "'s end"], open]; }};
        const old = row("o-1", "<b>newest</b> words", ["3 days 1 hour", "overdue"]);
        const later = row("o-2", "o-2 is due", ["2 hours"]);
        const says = ": an obligation older than 10000s is overdue (defaults.obligation_age_bound in .rigger/workflow.yml)";
        askedOwed[0](true, {open}); await settle();
        same([rows("owed"), note("owedBound").endsWith(says)], [[old, later], true], "both open");
        tab("brief"); askedOwed[1](true, {closed}); await settle();
        same([rows("owed"), note("owedBound").endsWith(says)], [[later], true], "the older closed");
        "#
    );
    let claim = "the Briefing reads the built dash's answers of what is owed";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// The words in the list's place with no obligation open and `questions` about a spec open.
fn questions_alone(questions: usize) -> String {
    format!("no obligation is open; open questions: {questions} - rigger owed lists them")
}

/// IN THE LIST'S PLACE: with no obligation and no question open it reads `nothing owed`, the words
/// `rigger owed` prints; with questions open and no obligation, that no obligation is open, how many
/// questions are and what lists them; with an obligation open, its rows and no word of a question.
/// The bound line stands beside each, and each answer replaces what the one before drew.
#[test]
fn the_place_of_the_list_says_what_stands_with_no_obligation_open() {
    // (the case, the obligations answered, the questions open, the words in the list's place)
    let cases = [
        ("nothing open", 0, 0, Some(NOTHING_OWED.to_string())),
        ("one question", 0, 1, Some(questions_alone(1))),
        ("an obligation beside questions", 1, 2, None),
        ("three questions", 0, 3, Some(questions_alone(3))),
        ("an obligation alone", 1, 0, None),
        ("all closed", 0, 0, Some(NOTHING_OWED.to_string())),
    ];
    let cases: Vec<Value> = (cases.iter())
        .map(|(case, obligations, questions, words)| {
            json!({"case": case, "obligations": obligations, "questions": questions, "words": words})
        })
        .collect();
    let drive = over_the_answers(&format!(
        r#"
        for (const [n, c] of {cases}.entries()) {{
          if (n > 0) tab("brief");
          askedOwed[n](true, Object.assign({{}}, ONE,
            {{ questions: c.questions, obligations: ONE.obligations.slice(0, c.obligations) }}));
          await settle();
          same([note("owedNone"), el("owedTable").hidden ? null : rows("owed").length, note("owedBound") === null],
            [c.words, c.words === null ? c.obligations : null, false], c.case);
        }}
        "#,
        cases = json!(cases),
    ));
    let claim = "the place of the list says what stands with no obligation open";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH OVER A PROJECT AS IT CHANGES: with no log `nothing owed`,
/// and over a store that is no database that what is owed could not be read, with the reason
/// `rigger owed` fails for; the next answer over a log stands again, whatever another project owes
/// or asks in it. Questions about any spec, from any run, are counted while no obligation is open,
/// and an obligation is listed instead of them until it is closed; with each question answered too
/// it is `nothing owed` again. `rigger owed` prints `nothing owed` in the same cases and no other.
#[test]
fn the_briefing_says_nothing_owed_the_open_questions_or_why_the_store_cannot_be_read() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let answered = || {
        let answer = http_probe(&served, OWED).expect("the dash answers");
        let ok = answer.starts_with("HTTP/1.1 200 ");
        let body = body_of(&answer);
        match ok {
            true => json!([true, serde_json::from_str::<Value>(body).unwrap()]),
            false => json!([false, body]),
        }
    };
    let db = rigger_file(root, "events.db");
    // (the case, the step taken before the dash is asked, which answers the words the list's place
    // then holds, and the ids listed)
    type Case<'a> = (&'a str, Box<dyn Fn() -> Option<String> + 'a>, &'a [&'a str]);
    let nothing = || Some(NOTHING_OWED.to_string());
    let cases: [Case; 8] = [
        ("no log", Box::new(nothing), &[]),
        (
            "a store that is no database",
            Box::new(|| {
                std::fs::write(&db, "this is no database, whatever its name").unwrap();
                let (_, stderr, ok) = run_rigger(root, &["owed"]);
                assert!(!ok, "rigger owed reads no such store: {stderr}");
                let why = Store::open(db.to_str().unwrap()).err().unwrap().to_string();
                assert!(stderr.contains(&why), "{why}: {stderr}");
                Some(format!(
                    "What is owed could not be read: dash: reading the store failed: {why}"
                ))
            }),
            &[],
        ),
        (
            "a log with nothing open",
            Box::new(|| {
                std::fs::remove_file(&db).unwrap();
                init_event_log(root);
                seed_run_events(root, &[(TYPE_RUN_STARTED, r#"{"run":"r1"}"#)]);
                nothing()
            }),
            &[],
        ),
        (
            "another project's obligation and question",
            Box::new(|| {
                let backend = Store::open(db.to_str().unwrap()).unwrap();
                let theirs = [owing("x-1"), asking_about("x-2", "specs/x.md")]
                    .map(|payload| (TYPE_DECISION_MADE, payload.to_string()));
                append_run_events(&Namespaced::new(&backend, "another"), &theirs);
                nothing()
            }),
            &[],
        ),
        (
            "questions of an earlier run and the current one",
            Box::new(|| {
                emit_decision(root, &asking_about("q-1", "specs/x.md"));
                seed_run_events(root, &[(TYPE_RUN_STARTED, r#"{"run":"r2"}"#)]);
                emit_decision(root, &asking_about("q-2", "specs/y.md"));
                Some(questions_alone(2))
            }),
            &[],
        ),
        (
            "an obligation beside them",
            Box::new(|| {
                emit_decision(root, &owing("o-1"));
                None
            }),
            &["o-1"],
        ),
        (
            "that obligation closed",
            Box::new(|| {
                let closer = json!({"id": "o-1-done", "summary": "done", "supersedes": "o-1"});
                emit_decision(root, &closer);
                Some(questions_alone(2))
            }),
            &[],
        ),
        (
            "each question answered",
            Box::new(|| {
                emit_decision(root, &answering("a-1", "q-1", "yes"));
                emit_decision(root, &answering("a-2", "q-2", "no"));
                nothing()
            }),
            &[],
        ),
    ];
    let read: Vec<Value> = (cases.into_iter())
        .map(|(case, step, listed)| {
            let words = step();
            let (printed, _, _) = run_rigger(root, &["owed"]);
            assert_eq!(
                printed.lines().any(|line| line == NOTHING_OWED),
                words == nothing(),
                "{case}: rigger owed prints {printed}"
            );
            json!({"case": case, "answer": answered(), "words": words, "listed": listed})
        })
        .collect();

    let drive = format!(
        r#"
        for (const [n, c] of {read}.entries()) {{
          if (n > 0) tab("brief");
          askedOwed[n](c.answer[0], c.answer[1]); await settle();
          const listed = el("owedTable").hidden ? [] : rows("owed").map(function(cells){{ return cells[0][1]; }});
          same([note("owedNone"), listed], [c.words, c.listed], c.case);
        }}
        "#,
        read = json!(read),
    );
    let claim = "the Briefing says nothing owed, the open questions or why the store is unread";
    drive_page("#/brief", "UTC", true, &drive, claim);
}
