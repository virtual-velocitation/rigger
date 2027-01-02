//! Periphery for the peers side-car: what each read of a run's decisions, lessons and findings answers
//! over a real store; and, over the built binary, where a correction of the owner's of what a part of the
//! project is for (spec 249) reaches later agents as a ruling does: both lists of the peers, the dash's memory
//! and the launches of a run.

use crate::common;
use crate::console_page::{dash_over, json_at};
use crate::graph_read_git_calls::{git_commands, traced_read};

use std::collections::BTreeSet;
use std::path::Path;

use common::fixtures::{git_ok_with_identity, seed_one_shot_fixture, ReadCountingStore};
use rigger::contextgraph;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::ExpectedRevision;
use rigger::eventstore::{self, Event, EventStore, Position};
use rigger::run;
use rigger::sidecar::*;
use rigger::spawn::META_SPAWN;
use rigger::{labels, questions};
use rigger_domain::prompt_surface::{fill, PART_REPLACED_BY, PART_STANDS, PART_SYSTEM};
use serde_json::json;

use crate::part_accounts_periphery::{
    calling_each_other, correction, data, fits, group_of, holds, id_of, is_in, owner_says,
    part_called, part_is_for, project_of_parts, rates_and_mail, said, Run, OF_RATES, OF_TABLE,
};

/// THE LIVE RUNS ARE READ ONLY WHERE A RECORD MAY BE OF ONE (spec 215): given a read whose records
/// from before its run are all of its own clone, or from before the stamps, or that holds no run, the
/// live runs are never asked for; given one another clone's run recorded before it, they are, a read
/// of them that fails is the read's error, and that record reads LIVE only while its run is one.
#[test]
fn the_live_runs_are_asked_for_only_beside_an_earlier_record_of_another_clones() {
    use common::fixtures::{lens_finding, run_started, stamped as stamped_as};
    let of = |run: &str, clone: &str, event: Event| stamped_as(event, [run, clone, "host", "me"]);
    let start = |run: &str, clone: &str| of(run, clone, run_started(run, &[]));
    let label = |log: &[Event], live: &dyn Fn() -> Result<Vec<Event>, eventstore::Error>| {
        let store = Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, log).unwrap();
        let sidecar = Sidecar::read(&store, "run").unwrap().beside(live)?;
        let mut ranked = sidecar.ranked(&BTreeSet::new(), None);
        Ok::<_, eventstore::Error>(ranked.remove(0).label)
    };
    let earlier = || Label::Historical("recorded before this run".to_string());
    let never = || -> Result<Vec<Event>, eventstore::Error> { panic!("nothing asks") };
    for (case, log, reads) in [
        (
            "this clone's earlier run's",
            vec![
                start("a-1", "/work/a"),
                of("a-1", "/work/a", lens_finding("f-1")),
                start("a-2", "/work/a"),
            ],
            earlier(),
        ),
        (
            "from before the stamps",
            vec![lens_finding("f-1"), start("a-2", "/work/a")],
            earlier(),
        ),
        (
            "another clone's, recorded since",
            vec![
                start("a-2", "/work/a"),
                of("b-1", "/work/b", lens_finding("f-1")),
            ],
            Label::Live,
        ),
        (
            "no run",
            vec![of("b-1", "/work/b", lens_finding("f-1"))],
            Label::Live,
        ),
    ] {
        assert_eq!(label(&log, &never).unwrap(), reads, "{case}");
    }
    let theirs = start("b-1", "/work/b");
    let found = of("b-1", "/work/b", lens_finding("f-1"));
    let log = [theirs.clone(), found, start("a-2", "/work/a")];
    assert_eq!(
        label(&log, &|| Ok(vec![theirs.clone()])).unwrap(),
        Label::Live
    );
    assert_eq!(label(&log, &|| Ok(vec![])).unwrap(), earlier());
    let failed = label(&log, &|| Err(eventstore::Error::Backend("no".to_string())));
    assert!(
        matches!(&failed, Err(eventstore::Error::Backend(why)) if why == "no"),
        "{failed:?}"
    );
}

/// THE SIDECAR BEHIND `rigger peers` READS FROM THE BOUNDARY (spec 101): over a log holding
/// 200,000 ledger entries and two superseded runs before the boundary, one read costs exactly
/// the run's events plus the typed carry-over, and still surfaces every run's decisions,
/// lessons and findings, each decision and lesson LIVE whichever run recorded it, as no record
/// supersedes or restates another.
#[test]
fn the_sidecar_reads_the_run_from_its_boundary_and_the_carry_over_by_type() {
    let inner = Store::open(":memory:").unwrap();
    let fixture = seed_one_shot_fixture(&inner, "run", &[]);
    let store = ReadCountingStore::new(&inner);
    let sidecar = Sidecar::read(&store, "run").unwrap();
    assert_eq!(store.reads(), fixture.read("run"));
    assert_eq!(store.materialized(), fixture.cost());

    let decisions: Vec<String> = sidecar
        .peers::<PeerDecision>()
        .into_iter()
        .map(|d| d.id)
        .collect();
    assert_eq!(decisions, ["d-a", "d-c"]);
    let lessons: Vec<String> = sidecar
        .peers::<PeerLesson>()
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(lessons, ["l-a"]);
    let findings: Vec<String> = sidecar
        .peers::<PeerFinding>()
        .into_iter()
        .map(|f| f.id)
        .collect();
    assert_eq!(findings, ["f-b", "f-c"]);
}

#[test]
fn surfaces_a_decision_recorded_before_the_read() {
    let store = Store::open(":memory:").unwrap();
    let data = serde_json::to_vec(&serde_json::json!({"id": "d1", "summary": "chose X"})).unwrap();
    store
        .append(
            "run",
            ExpectedRevision::Any,
            &[Event::new(contextgraph::TYPE_DECISION_MADE, data)],
        )
        .unwrap();
    let decisions = Sidecar::read(&store, "run")
        .unwrap()
        .peers::<PeerDecision>();
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].id, "d1");
    assert_eq!(decisions[0].summary, "chose X");
}

/// Appends two `type_` events built by `payload(id, file)`, `ids[i]` naming `files[i]`, asserts
/// that asking for nothing lists both, and returns the id and summary of each listed for
/// `blast_radius`.
fn peers_scoped_to(
    type_: &str,
    ids: [&str; 2],
    files: [&str; 2],
    blast_radius: &str,
    payload: impl Fn(&str, &str) -> serde_json::Value,
) -> Vec<(String, String)> {
    let store = Store::open(":memory:").unwrap();
    for (id, file) in ids.into_iter().zip(files) {
        let data = serde_json::to_vec(&payload(id, file)).unwrap();
        store
            .append("run", ExpectedRevision::Any, &[Event::new(type_, data)])
            .unwrap();
    }
    let sidecar = Sidecar::read(&store, "run").unwrap();
    assert_eq!(sidecar.ranked(&asking(&[]), None).len(), 2);
    let scoped = sidecar.ranked(&asking(&[blast_radius]), None);
    scoped.into_iter().map(|p| (p.id, p.summary)).collect()
}

/// What a peers read given `args` asks for.
fn asking(args: &[&str]) -> BTreeSet<labels::Label> {
    labels::Label::asked(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>()).unwrap()
}

/// A record citing a line of a file, or a span of its lines, is scoped on that file: the
/// decision, finding and lesson citing `a.rs:12` come back for the blast-radius `a.rs` and for
/// another line of it, `a.rs:40`, while those citing `b.rs:12-20` do not.
#[test]
fn a_record_citing_lines_of_a_file_is_scoped_on_that_file() {
    for (type_, scope) in [
        (contextgraph::TYPE_DECISION_MADE, "governs"),
        (contextgraph::TYPE_REVIEW_FINDING, "about"),
        (contextgraph::TYPE_LESSON_LEARNED, "about"),
    ] {
        for blast_radius in ["a.rs", "a.rs:40"] {
            let scoped = peers_scoped_to(
                type_,
                ["on-a", "on-b"],
                ["a.rs:12", "b.rs:12-20"],
                blast_radius,
                |id, file| serde_json::json!({"id": id, "summary": "x", scope: [file]}),
            );
            let on_a = ("on-a".to_string(), "x".to_string());
            assert_eq!(scoped, [on_a], "{type_} scoped to {blast_radius}");
        }
    }
}

/// A question is read from the log for a decision's node alone, by the node's id, and a read
/// that fails is its error; a node of another kind, and one whose records raised none, come
/// back as they were. What a raised one prints is the periphery's.
#[test]
fn a_stated_question_is_read_for_a_decisions_node_alone() {
    let node = |id: &str, kind: &str| contextgraph::EntitySite {
        id: id.to_string(),
        kind: kind.to_string(),
        file: None,
        line: 0,
        degree: 0,
        attrs: Default::default(),
        unresolved: Vec::new(),
        doc_comment: None,
        referrers: Vec::new(),
    };
    let failing = |site| Sidecar::stated_question(site, |id| Err(format!("read {id}")));
    for kind in [
        contextgraph::KIND_FINDING,
        contextgraph::KIND_LESSON,
        "unit",
        "function",
    ] {
        assert_eq!(failing(node("n-1", kind)), Ok(node("n-1", kind)), "{kind}");
    }
    let decision = || node("d-1", contextgraph::KIND_DECISION);
    assert_eq!(failing(decision()), Err("read d-1".to_string()));
    let decided = Sidecar::stated_question(decision(), |_| Ok::<_, String>(vec![]));
    assert_eq!(decided, Ok(decision()));
}

/// A SHOW PRINTS THE SUMMARY OF THE RECORD IT SHOWS, from the log and from the graph's node,
/// which folded it: an answer's own, or none where it has none, and that of a ruling or a lesson
/// recorded later under the question's id, each though the question once read with that very
/// summary. A question restated past the guard, once an answer stood for it, alone gives way to
/// the summary its answer was given to, one it was asked without included.
#[test]
fn a_show_prints_the_summary_of_its_record_and_a_question_the_one_its_answer_was_given_to() {
    use common::fixtures::{a_question, answering, raising};
    use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED};
    use serde_json::{json, Value};
    let ask = |summary: &str| (TYPE_DECISION_MADE, raising("q-1", summary, &a_question()));
    let summed = |summary: &str| json!({"id": "q-1", "summary": summary});
    let answer = || (TYPE_DECISION_MADE, answering("a-1", "q-1", "go on"));
    let answer_reading = |summary: &str| {
        let mut answer = answer();
        answer.1["summary"] = json!(summary);
        answer
    };
    // (the case, the records in order, the id shown, the summary its last record folds, the
    // summary shown, empty for none)
    type Row<'a> = (&'a str, Vec<(&'a str, Value)>, &'a str, &'a str, &'a str);
    let rows: Vec<Row> = vec![
        (
            "a question restated once answered",
            vec![ask("wait?"), answer(), ask("stop?")],
            "q-1",
            "stop?",
            "wait?",
        ),
        (
            "one asked with no summary, restated once answered",
            vec![ask(""), answer(), ask("stop?")],
            "q-1",
            "stop?",
            "",
        ),
        (
            "one restated with no summary once answered",
            vec![ask("wait?"), answer(), ask("")],
            "q-1",
            "",
            "wait?",
        ),
        (
            "an answer reading as its question first did",
            vec![ask("wait?"), ask("stop?"), answer_reading("wait?")],
            "a-1",
            "wait?",
            "wait?",
        ),
        (
            "an answer with no summary to a question first asked with none",
            vec![ask(""), ask("stop?"), answer()],
            "a-1",
            "",
            "",
        ),
        (
            "a ruling under the question's id",
            vec![ask("wait?"), (TYPE_DECISION_MADE, summed("ruled"))],
            "q-1",
            "ruled",
            "ruled",
        ),
        (
            "a ruling reading as the question first did",
            vec![
                ask("wait?"),
                ask("stop?"),
                (TYPE_DECISION_MADE, summed("wait?")),
            ],
            "q-1",
            "wait?",
            "wait?",
        ),
        (
            "a lesson reading as the question first did",
            vec![
                ask("wait?"),
                ask("stop?"),
                (TYPE_LESSON_LEARNED, summed("wait?")),
            ],
            "q-1",
            "wait?",
            "wait?",
        ),
    ];
    let (mut got, mut expected) = (Vec::new(), Vec::new());
    for (case, records, id, folded, summary) in rows {
        let store = Store::open(":memory:").unwrap();
        let records: Vec<Event> = (records.into_iter())
            .map(|(type_, payload)| stamped(type_, payload, &[]))
            .collect();
        store
            .append("run", ExpectedRevision::Any, &records)
            .unwrap();
        let logged = Sidecar::logged_site(&store, "run", id).unwrap().unwrap();
        let mut node = logged.clone();
        node.kind = contextgraph::KIND_DECISION.to_string();
        node.attrs = [("summary".to_string(), folded.to_string())].into();
        let stated =
            Sidecar::stated_question(node, |id| Sidecar::records_stating(&store, "run", id));
        for (source, site) in [("the log", logged), ("the graph", stated.unwrap())] {
            let shown = site.attrs.get("summary").cloned().unwrap_or_default();
            let asks = site.attrs.contains_key(contextgraph::ATTR_QUESTION);
            got.push((case, source, shown, asks));
            expected.push((case, source, summary.to_string(), true));
        }
    }
    assert_eq!(got, expected, "the summary shown, and that its question is");
}

/// A record a superseded run left in the log reads back by its id as the show surfaces print
/// a graph node: its kind, the distinct locations it names (a lesson's or finding's `about`
/// and `file`, a decision's `governs`) as its degree, and the attrs the fold gives it, with no
/// doc and no referrer; a restated id reads as its latest record, whatever its kind, so the
/// decision `d-old` restated as a lesson reads as that lesson, and an id no record holds reads
/// as none.
#[test]
fn site_of_reads_a_record_by_id_from_the_log() {
    let store = Store::open(":memory:").unwrap();
    store
        .append("run", ExpectedRevision::Any, &logged_records())
        .unwrap();
    let sidecar = Sidecar::read(&store, "run").unwrap();
    let site = |id: &str, kind: &str, degree: usize, attrs: &[(&str, &str)]| {
        Some(contextgraph::EntitySite {
            id: id.to_string(),
            kind: kind.to_string(),
            file: None,
            line: 0,
            degree,
            attrs: attrs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            unresolved: Vec::new(),
            doc_comment: None,
            referrers: Vec::new(),
        })
    };
    assert_eq!(
        ["f-old", "d-old", "f-file", "l-old", "nope"].map(|id| sidecar.site_of(id)),
        [
            site(
                "f-old",
                contextgraph::KIND_FINDING,
                2,
                &[("by", "lens:sdet"), ("summary", "restated")]
            ),
            site(
                "d-old",
                contextgraph::KIND_LESSON,
                2,
                &[("summary", "restated as a lesson")]
            ),
            site(
                "f-file",
                contextgraph::KIND_FINDING,
                1,
                &[
                    ("by", "adversary"),
                    ("summary", "at a line"),
                    ("unit", "u1")
                ]
            ),
            site(
                "l-old",
                contextgraph::KIND_LESSON,
                2,
                &[("summary", "learned")]
            ),
            None,
        ]
    );
}

/// The records [`site_of_reads_a_record_by_id_from_the_log`] reads by id, oldest first: a
/// superseded run's finding `f-old` and its restatement, decision `d-old` and its restatement
/// as a lesson, finding `f-file` naming a file alone and lesson `l-old`, then the next run's
/// boundary.
fn logged_records() -> Vec<Event> {
    use serde_json::json;
    vec![
        common::fixtures::run_started("r1", &[]),
        stamped(
            contextgraph::TYPE_REVIEW_FINDING,
            json!({"id": "f-old", "by": "lens:sdet", "summary": "first",
                   "about": ["a.rs", "a.rs:3", "b.rs"]}),
            &[],
        ),
        stamped(
            contextgraph::TYPE_REVIEW_FINDING,
            json!({"id": "f-old", "by": "lens:sdet", "summary": "restated",
                   "about": ["a.rs:3", "b.rs"]}),
            &[],
        ),
        stamped(
            contextgraph::TYPE_DECISION_MADE,
            json!({"id": "d-old", "summary": "chose X", "governs": ["a.rs"]}),
            &[],
        ),
        stamped(
            contextgraph::TYPE_LESSON_LEARNED,
            json!({"id": "d-old", "summary": "restated as a lesson",
                   "about": ["a.rs", "b.rs"]}),
            &[],
        ),
        stamped(
            contextgraph::TYPE_REVIEW_FINDING,
            json!({"id": "f-file", "by": "adversary", "unit": "u1", "summary": "at a line",
                   "file": "c.rs:9"}),
            &[],
        ),
        stamped(
            contextgraph::TYPE_LESSON_LEARNED,
            json!({"id": "l-old", "summary": "learned", "about": ["a.rs"], "file": "d.rs"}),
            &[],
        ),
        common::fixtures::run_started("r2", &[]),
    ]
}

/// THE LOGGED SITE READS ITS ID ALONE: a show surface's read of a record the graph no longer
/// holds, one that is not an obligation, hands back the record [`Sidecar::site_of`] reads from
/// the whole run, and the store hands back only the decisions, lessons and findings holding
/// that id - none for an id no record holds, and never an event of another type that carries
/// the id.
#[test]
fn a_logged_site_reads_only_the_records_holding_its_id() {
    let inner = Store::open(":memory:").unwrap();
    let mut events = logged_records();
    events.extend(seed_carry_over(40));
    events.push(stamped(
        rigger::ledger::TYPE_UNIT_STATUS,
        serde_json::json!({"id": "d-old", "status": "s"}),
        &[],
    ));
    inner.append("run", ExpectedRevision::Any, &events).unwrap();
    let whole = Sidecar::read(&inner, "run").unwrap();
    for (id, records) in [("f-old", 2), ("d-old", 2), ("l-old", 1), ("nope", 0)] {
        let store = ReadCountingStore::new(&inner);
        let site = Sidecar::logged_site(&store, "run", id).unwrap();
        assert_eq!(
            site,
            whole.site_of(id),
            "{id}: the record the whole read holds"
        );
        assert_eq!(
            store.materialized(),
            records,
            "{id}: the store hands back the records holding the id alone"
        );
    }
}

/// A QUESTION IS SHOWN WITH ITS ANSWERS, which hold ids of their own: the logged site of a
/// question, and of each answer to it, holds the whole question with every answer and "I don't
/// know" given to it, for the records of the id and one read of the log's decisions. A decision
/// costs its own records alone and holds no question.
#[test]
fn a_logged_question_or_answer_is_read_with_every_answer() {
    use common::fixtures::{a_question, answering, not_knowing, raising};
    let decisions = [
        raising("q-1", "wait?", &a_question()),
        answering("a-1", "q-1", "wait"),
        raising("q-2", "stop?", &a_question()),
        answering("a-2", "q-1", "go on"),
        not_knowing("a-3", "q-1"),
        serde_json::json!({"id": "d-1", "summary": "chose"}),
    ]
    .map(|payload| stamped(contextgraph::TYPE_DECISION_MADE, payload, &[]));
    let inner = Store::open(":memory:").unwrap();
    inner
        .append("run", ExpectedRevision::Any, &decisions)
        .unwrap();
    let lesson = serde_json::json!({"id": "l-1", "summary": "s", "about": ["a.rs"]});
    let lesson = stamped(contextgraph::TYPE_LESSON_LEARNED, lesson, &[]);
    inner
        .append("run", ExpectedRevision::Any, &[lesson])
        .unwrap();
    let asked = questions::asked(&run::read::read_run(&inner, "run").unwrap());
    let whole = |at: usize| Some(questions::line(&asked[at]));
    assert_eq!(asked[0].answers.len(), 3, "the first question's answers");
    let by_type = decisions.len();
    // (the id, the question its site holds, the events the store hands back)
    for (id, question, read) in [
        ("q-1", whole(0), 1 + by_type),
        ("a-1", whole(0), 1 + by_type),
        ("a-3", whole(0), 1 + by_type),
        ("q-2", whole(1), 1 + by_type),
        ("d-1", None, 1),
    ] {
        let store = ReadCountingStore::new(&inner);
        let site = Sidecar::logged_site(&store, "run", id).unwrap().unwrap();
        let shown = site.attrs.get(contextgraph::ATTR_QUESTION).cloned();
        assert_eq!((shown, store.materialized()), (question, read), "{id}");
    }
}

/// A QUESTION IS SHOWN WITH WHAT EACH CLAIM ON IT HOLDS (spec 202): the logged site of a
/// question, and of a claim made on it under an id of its own, holds the question's line as the
/// run's own read says it, its piece landed or the run it was claimed in over included, which
/// the decisions alone do not tell.
#[test]
fn a_logged_question_or_claim_is_read_with_what_the_run_says_it_holds() {
    use common::fixtures::{
        a_harm, a_question, claiming, raising, run_started, what_an_answer_does,
    };
    use serde_json::json;
    let decided =
        |payload, meta: &[(&str, &str)]| stamped(contextgraph::TYPE_DECISION_MADE, payload, meta);
    let store = Store::open(":memory:").unwrap();
    let append = |events: &[Event]| {
        store.append("run", ExpectedRevision::Any, events).unwrap();
    };
    append(&[
        run_started("r1", &[]),
        decided(raising("q-1", "wait?", &a_question()), &[]),
        decided(
            claiming("c-1", "q-1", a_harm()),
            &[(META_SPAWN, "u1/implementer#0")],
        ),
    ]);
    // (what is recorded before the read, what each site's line says the claim does)
    let does = what_an_answer_does("u1");
    for (next, holds, does) in [
        (None, "it holds u1", &*does),
        (
            Some(stamped("UnitIntegrated", json!({"id": "u1"}), &[])),
            "it holds no piece, since u1 has landed",
            "",
        ),
        (
            Some(run_started("r2", &[])),
            "it holds no piece, since it was made in another run, and a claim holds only \
             in the run it is made in",
            "",
        ),
    ] {
        append(&next.into_iter().collect::<Vec<_>>());
        let read = questions::asked(&run::read::read_run(&store, "run").unwrap());
        let line = questions::line(&read[0]);
        let ending =
            format!(": {holds} (harm that cannot be undone: every stored row is dropped){does}");
        assert!(line.ends_with(&ending), "{line}");
        for id in ["q-1", "c-1"] {
            let site = Sidecar::logged_site(&store, "run", id).unwrap().unwrap();
            assert_eq!(
                site.attrs.get(contextgraph::ATTR_QUESTION),
                Some(&line),
                "{id}"
            );
        }
    }
}

/// `n` decisions, lessons and findings, each under its own id, as a run carries over.
fn seed_carry_over(n: usize) -> Vec<Event> {
    let kinds = [
        contextgraph::TYPE_DECISION_MADE,
        contextgraph::TYPE_LESSON_LEARNED,
        contextgraph::TYPE_REVIEW_FINDING,
    ];
    (0..n)
        .map(|i| {
            stamped(
                kinds[i % kinds.len()],
                serde_json::json!({"id": format!("other-{i}"), "summary": "s"}),
                &[],
            )
        })
        .collect()
}

/// One `type_` event carrying `body`, stamped with each `(key, value)` of `meta`.
fn stamped(type_: &str, body: serde_json::Value, meta: &[(&str, &str)]) -> Event {
    meta.iter().fold(
        Event::new(type_, serde_json::to_vec(&body).unwrap()),
        |e, (key, value)| e.with_meta(*key, *value),
    )
}

/// A log holding a record of every rank tier, oldest first: `d-prior`, unit u1's ruling from
/// before the run; the run's `RunStarted`; `d-verdict`, u1's adjudicator verdict; `d-rebase`, a
/// definition re-pin; `d-own` and `f-own`, u1's ruling and lens finding; `f-signoff`, u1's
/// lens sign-off, marked `sign_off`; `f-review-complete`, u2's lens finding whose id and summary
/// read as a sign-off but which carries no mark; `d-both`, u2's ruling
/// on a.rs and a line of b.rs; `d-peer`, u2's ruling on a.rs; `l-a`, a lesson about a.rs;
/// `d-off`, a ruling on c.rs alone; `d-sup`, u1's ruling on a.rs; and `s-new`, u2's ruling on
/// a.rs, which supersedes `d-sup`. Ranked for `caller` over `files`, as `(id, label)` pairs.
fn ranked_ids(files: &[&str], caller: Option<&str>) -> Vec<(String, Label)> {
    use serde_json::json;
    let decision = |id: &str, governs: &[&str], meta: &[(&str, &str)]| {
        stamped(
            contextgraph::TYPE_DECISION_MADE,
            json!({"id": id, "summary": id, "governs": governs}),
            meta,
        )
    };
    let events = [
        decision("d-prior", &["a.rs"], &[(META_SPAWN, "u1/implementer#0")]),
        common::fixtures::run_started("r1", &[]),
        decision("d-verdict", &["a.rs"], &[(META_SPAWN, "u1/adjudicator#0")]),
        decision("d-rebase", &["a.rs"], &[(run::META_DEFINITION, "h2")]),
        decision("d-own", &["a.rs"], &[(META_SPAWN, "u1/implementer#0")]),
        stamped(
            contextgraph::TYPE_REVIEW_FINDING,
            json!({"id": "f-own", "by": "lens:sdet", "summary": "f", "about": ["a.rs"]}),
            &[(META_SPAWN, "u1/lens:sdet#0")],
        ),
        stamped(
            contextgraph::TYPE_REVIEW_FINDING,
            json!({"id": "f-signoff", "by": "lens:sdet", "summary": "s", "about": ["a.rs"],
                   "sign_off": true}),
            &[(META_SPAWN, "u1/lens:sdet#0")],
        ),
        stamped(
            contextgraph::TYPE_REVIEW_FINDING,
            json!({"id": "f-review-complete", "by": "lens:sdet",
                   "summary": "REVIEW COMPLETE: approve", "about": ["a.rs"]}),
            &[(META_SPAWN, "u2/lens:sdet#0")],
        ),
        decision(
            "d-both",
            &["a.rs", "b.rs:3"],
            &[(META_SPAWN, "u2/implementer#0")],
        ),
        decision("d-peer", &["a.rs"], &[(META_SPAWN, "u2/implementer#0")]),
        stamped(
            contextgraph::TYPE_LESSON_LEARNED,
            json!({"id": "l-a", "summary": "l", "about": ["a.rs"]}),
            &[],
        ),
        decision("d-off", &["c.rs"], &[]),
        decision("d-sup", &["a.rs"], &[(META_SPAWN, "u1/implementer#0")]),
        stamped(
            contextgraph::TYPE_DECISION_MADE,
            json!({"id": "s-new", "summary": "s-new", "governs": ["a.rs"],
                   "supersedes": "d-sup"}),
            &[(META_SPAWN, "u2/implementer#0")],
        ),
    ];
    let store = Store::open(":memory:").unwrap();
    store.append("run", ExpectedRevision::Any, &events).unwrap();
    Sidecar::read(&store, "run")
        .unwrap()
        .ranked(&asking(files), caller)
        .into_iter()
        .map(|p| (p.id, p.label))
        .collect()
}

/// Asserts [`ranked_ids`] over `files` for `caller` is `expected`, `d-sup` reading
/// `HISTORICAL: superseded by s-new` and every other id LIVE, `d-prior` and the lesson `l-a`
/// included, as no other record supersedes or restates another and every finding follows the
/// run's `RunStarted`.
fn assert_ranked(files: &[&str], caller: Option<&str>, expected: &[&str]) {
    let expected: Vec<(String, Label)> = expected
        .iter()
        .map(|id| match *id {
            "d-sup" => (
                id.to_string(),
                Label::Historical("superseded by s-new".into()),
            ),
            _ => (id.to_string(), Label::Live),
        })
        .collect();
    assert_eq!(ranked_ids(files, caller), expected);
}

rigger::test_cases! {
    /// For a spawn of unit u1: u1's own records first, the LIVE ones newest first, the prior
    /// run's ruling below them and u1's HISTORICAL `d-sup` below that but above every other
    /// unit's LIVE record, then the rest by the files they name and then by age, the lesson
    /// ranking with the other records, and every judging seat's verdict, marked sign-off and
    /// definition re-pin last, u1's own first among them; a finding whose text reads as a
    /// sign-off but carries no mark ranks as a finding; the c.rs ruling is out of scope.
    ranked_puts_the_callers_own_unit_first_and_ceremony_last: assert_ranked(
        &["a.rs", "b.rs"],
        Some("u1/implementer#1"),
        &[
            "f-own", "d-own", "d-prior", "d-sup", "d-both", "s-new", "l-a", "d-peer",
            "f-review-complete", "f-signoff", "d-verdict", "d-rebase",
        ],
    );
    /// With no calling spawn, no unit is raised: the record naming both files leads, then
    /// the other LIVE records and the lesson newest first, the prior run's ruling the oldest of
    /// them, then the HISTORICAL `d-sup`, and the ceremony last, newest first, below it.
    ranked_without_a_caller_orders_by_files_named_then_age: assert_ranked(
        &["a.rs", "b.rs"],
        None,
        &[
            "d-both", "s-new", "l-a", "d-peer", "f-review-complete", "f-own", "d-own",
            "d-prior", "d-sup", "f-signoff", "d-rebase", "d-verdict",
        ],
    );
    /// Unscoped, every record is in and none names a passed file, so age orders each tier.
    ranked_unscoped_holds_every_record_newest_first_within_a_tier: assert_ranked(
        &[],
        None,
        &[
            "s-new", "d-off", "l-a", "d-peer", "d-both", "f-review-complete", "f-own",
            "d-own", "d-prior", "d-sup", "f-signoff", "d-rebase", "d-verdict",
        ],
    );
}

/// SUPERSEDED BY A LATER DECISION (spec 145, rule (a)): over a log whose first two records are
/// obligations, a record reads `HISTORICAL: superseded by <id>` when a DecisionMade recorded
/// after it, obligation or not, names its id in a string `supersedes`, the reason naming the
/// earliest such decision, and LIVE otherwise. Its rows, oldest first: `d-twice`, which `s-2`
/// and then `s-1` supersede; `f-sup` and `l-sup`, a finding and a lesson `s-f` and `s-l`
/// supersede; `d-self`, whose later record's `supersedes` names its own id, so that record
/// reads LIVE; `d-list`, the first empty-id decision and `d-gov`, which a list-valued
/// `supersedes`, an empty one and a decision whose string `governs` does not decode name, so
/// nothing supersedes them; `d-anon`, which a decision with an empty id names, so nothing
/// supersedes it either; `r-x`, superseded by `s-r` and recorded again directly after it, so
/// its later record reads LIVE; `d-owed`, which the obligation `o-3` supersedes; and `d-kept`,
/// which a later finding `f-says` and a later lesson `l-says` name in their own `supersedes`, so
/// it reads LIVE, as only a decision supersedes. No obligation and no undecodable decision is
/// listed. The log is the shared [`superseding_log`](common::fixtures::superseding_log).
#[test]
fn a_record_a_later_decision_supersedes_reads_historical_naming_the_earliest() {
    let historical = |by: &str| Label::Historical(format!("superseded by {by}"));
    let expected: Vec<(&str, String, Label)> = [
        ("lesson", "l-says", Label::Live),
        ("finding", "f-says", Label::Live),
        ("decision", "d-kept", Label::Live),
        ("decision", "r-x", Label::Live),
        ("decision", "s-r", Label::Live),
        ("decision", "", Label::Live),
        ("decision", "s-blank", Label::Live),
        ("decision", "s-list", Label::Live),
        ("decision", "d-self", Label::Live),
        ("decision", "s-l", Label::Live),
        ("decision", "s-f", Label::Live),
        ("decision", "s-1", Label::Live),
        ("decision", "s-2", Label::Live),
        ("decision", "d-anon", Label::Live),
        ("decision", "d-gov", Label::Live),
        ("decision", "", Label::Live),
        ("decision", "d-list", Label::Live),
        ("decision", "r-x", historical("s-r")),
        ("decision", "d-owed", historical("o-3")),
        ("decision", "d-self", historical("d-self")),
        ("lesson", "l-sup", historical("s-l")),
        ("finding", "f-sup", historical("s-f")),
        ("decision", "d-twice", historical("s-2")),
    ]
    .into_iter()
    .map(|(noun, id, label)| (noun, id.to_string(), label))
    .collect();
    assert_eq!(
        labelled(&common::fixtures::superseding_log(), &[]),
        expected
    );
}

/// AN EARLIER RUN'S FINDING READS HISTORICAL (spec 145, rule (c)): over a log whose first two
/// records are the obligations `o-1` and `o-2`, then decision `d-early`, lesson `l-early` and
/// findings `f-early` and `f-sup`, then a `RunStarted`, then finding `f-run` and decision
/// `s-f`, which supersedes `f-sup`: `f-early` reads `HISTORICAL: recorded before this run`,
/// `f-sup` reads `superseded by s-f`, `d-early` and `l-early` read LIVE, as no rule by run
/// labels a decision or a lesson, and `f-run` reads LIVE, as its position is past the
/// `RunStarted`'s though its index in the read, which leaving the obligations out shortens, is
/// not. Over the same records with no `RunStarted`, `f-early` reads LIVE too. The log is the
/// shared [`earlier_run_log`](common::fixtures::earlier_run_log).
#[test]
fn an_earlier_runs_finding_reads_historical_and_its_decision_and_lesson_live() {
    let before_this_run = Label::Historical("recorded before this run".to_string());
    let superseded = Label::Historical("superseded by s-f".to_string());
    // (the case, whether the log holds the `RunStarted`, the labelled list)
    let cases = [
        (
            "a RunStarted",
            true,
            vec![
                ("decision", "s-f", Label::Live),
                ("finding", "f-run", Label::Live),
                ("lesson", "l-early", Label::Live),
                ("decision", "d-early", Label::Live),
                ("finding", "f-sup", superseded.clone()),
                ("finding", "f-early", before_this_run),
            ],
        ),
        (
            "no RunStarted",
            false,
            vec![
                ("decision", "s-f", Label::Live),
                ("finding", "f-run", Label::Live),
                ("finding", "f-early", Label::Live),
                ("lesson", "l-early", Label::Live),
                ("decision", "d-early", Label::Live),
                ("finding", "f-sup", superseded),
            ],
        ),
    ];
    for (case, started, expected) in cases {
        let expected: Vec<(&str, String, Label)> = expected
            .into_iter()
            .map(|(noun, id, label)| (noun, id.to_string(), label))
            .collect();
        assert_eq!(
            labelled(&common::fixtures::earlier_run_log(started), &[]),
            expected,
            "{case}"
        );
    }
}

/// `events` appended to a fresh store, read back and ranked over `files` with no caller, as
/// [`triples`].
fn labelled(events: &[Event], files: &[&str]) -> Vec<(&'static str, String, Label)> {
    let store = Store::open(":memory:").unwrap();
    store.append("run", ExpectedRevision::Any, events).unwrap();
    triples(
        Sidecar::read(&store, "run")
            .unwrap()
            .ranked(&asking(files), None),
    )
}

/// Each of `ranked` as its `(noun, id, label)` triple, in order.
fn triples(ranked: Vec<RankedPeer>) -> Vec<(&'static str, String, Label)> {
    ranked
        .into_iter()
        .map(|p| (p.noun, p.id, p.label))
        .collect()
}

/// THE MEMORY IS WHAT THE PEERS LIST (spec 304): over each log the labels are told on, the memory
/// holds each record the unscoped ranked list holds, read alike to its label, and no other,
/// newest first.
#[test]
fn the_memory_holds_what_the_ranked_list_holds_newest_first() {
    use common::fixtures::{earlier_run_log, restating_log, run_boundary_log, superseding_log};
    for (case, log, holds) in [
        ("superseding", superseding_log(), 23),
        ("an earlier run", earlier_run_log(true), 6),
        ("no run", earlier_run_log(false), 6),
        ("restating", restating_log(), 15),
        ("a run's boundary", run_boundary_log(), 6),
    ] {
        let store = Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, &log).unwrap();
        let sidecar = Sidecar::read(&store, "run").unwrap();
        let memory = sidecar.memory();
        let at: Vec<Position> = memory.iter().map(|r| r.event.position).collect();
        assert!(at.is_sorted_by(|a, b| a > b), "{case}: {at:?}");
        assert_eq!(at.len(), holds, "{case}");
        let in_one_order = |peers: Vec<RankedPeer>| {
            let mut read: Vec<String> = peers.iter().map(|p| format!("{p:?}")).collect();
            read.sort();
            read
        };
        let remembered = memory.into_iter().map(|r| r.peer).collect();
        assert_eq!(
            in_one_order(remembered),
            in_one_order(sidecar.ranked(&BTreeSet::new(), None)),
            "{case}"
        );
    }
}

/// WHAT THE MEMORY GIVES BESIDE THE PEER'S LINE (spec 304): the places a record names as it writes
/// them, a lesson's or a finding's file after what it is about; and, of a record a decision
/// superseded, that decision's id and whether a listed record carries it, which the operator's
/// obligation's does not unless another record has the same id. A record historical for another reason, and
/// one in force, name no such decision.
#[test]
fn the_memory_gives_each_records_places_and_what_replaced_it() {
    use contextgraph::{
        TYPE_DECISION_MADE as DECISION, TYPE_LESSON_LEARNED as LESSON,
        TYPE_REVIEW_FINDING as FINDING,
    };
    use serde_json::json;
    let owed = json!({"owner": "op", "reason": "r", "closes": "c"});
    let events = [
        stamped(
            DECISION,
            json!({"id": "d-1", "summary": "one", "governs": ["src/a.rs:12", "src/b.rs::f"]}),
            &[],
        ),
        stamped(
            FINDING,
            json!({"id": "f-1", "by": "lens", "summary": "two", "about": ["src/a.rs"],
                   "file": "src/c.rs:3"}),
            &[],
        ),
        stamped(
            LESSON,
            json!({"id": "l-1", "summary": "three", "file": "docs/x.md"}),
            &[],
        ),
        stamped(DECISION, json!({"id": "d-2", "summary": "four"}), &[]),
        stamped(
            DECISION,
            json!({"id": "d-3", "summary": "five", "supersedes": "d-1"}),
            &[],
        ),
        stamped(
            DECISION,
            json!({"id": "o-1", "summary": "s", "supersedes": "f-1", "owed": owed}),
            &[],
        ),
        stamped(
            DECISION,
            json!({"id": "o-2", "summary": "s", "supersedes": "l-1", "owed": owed}),
            &[],
        ),
        stamped(LESSON, json!({"id": "o-2", "summary": "six"}), &[]),
        stamped(DECISION, json!({"id": "d-2", "summary": "seven"}), &[]),
    ];
    let store = Store::open(":memory:").unwrap();
    store.append("run", ExpectedRevision::Any, &events).unwrap();
    let sidecar = Sidecar::read(&store, "run").unwrap();
    let by = |id: &str, listed: bool| {
        let id = id.to_string();
        Some(ReplacedBy { id, listed })
    };
    let superseded = |id: &str| Label::Historical(format!("superseded by {id}"));
    let restated = || Label::Historical("restated later".to_string());
    // (the summary, the places, the label, what replaced it)
    let expected: [(&str, &[&str], Label, Option<ReplacedBy>); 7] = [
        ("seven", &[], Label::Live, None),
        ("six", &[], Label::Live, None),
        ("five", &[], Label::Live, None),
        ("four", &[], restated(), None),
        ("three", &["docs/x.md"], superseded("o-2"), by("o-2", true)),
        (
            "two",
            &["src/a.rs", "src/c.rs:3"],
            superseded("o-1"),
            by("o-1", false),
        ),
        (
            "one",
            &["src/a.rs:12", "src/b.rs::f"],
            superseded("d-3"),
            by("d-3", true),
        ),
    ];
    let memory = sidecar.memory();
    let read: Vec<_> = (memory.iter())
        .map(|r| {
            let places: Vec<&str> = r.places.iter().map(String::as_str).collect();
            (
                r.peer.summary.clone(),
                places,
                r.peer.label.clone(),
                r.replaced_by.clone(),
            )
        })
        .collect();
    let expected = expected
        .map(|(summary, places, label, by)| (summary.to_string(), places.to_vec(), label, by));
    assert_eq!(read, expected);
}

/// AN AGENT'S OBLIGATION IS IN FORCE WHILE IT IS OPEN (spec 250): of the records by which agents stated one,
/// the newest reads LIVE and owed, and nothing replaced it, for as long as the obligation is open, whoever
/// recorded what under its id since; an older one is restated. Once it is closed it reads as any record a later
/// one replaced and is owed no more, and opened again by the operator it is in force again. What the operator
/// opens or restates is listed in no case.
#[test]
fn an_agents_obligation_is_in_force_and_owed_while_it_is_open() {
    use common::fixtures::obligation;
    use contextgraph::{TYPE_DECISION_MADE as DECISION, TYPE_LESSON_LEARNED as LESSON};
    let first: &[(&str, &str)] = &[(META_SPAWN, "u1/implementer#0")];
    let later: &[(&str, &str)] = &[(META_SPAWN, "u1/implementer#1")];
    let owes = |id: &str, words: &str, by| stamped(DECISION, obligation(id, words), by);
    let says = |type_: &str, id: &str, supersedes: &str| {
        let body = json!({"id": id, "summary": id, "supersedes": supersedes});
        stamped(type_, body, &[])
    };
    let restates = |supersedes: &str| {
        let mut body = obligation("f", "the operator's");
        body["supersedes"] = json!(supersedes);
        stamped(DECISION, body, &[])
    };
    let in_force = |words| (words, Label::Live, true, None);
    let listed = |words| (words, Label::Live, false, None);
    let restated = |words| {
        (
            words,
            Label::Historical("restated later".to_string()),
            false,
            None,
        )
    };
    let replaced = |words, by: &'static str| {
        let label = Label::Historical(format!("superseded by {by}"));
        (words, label, false, Some(by))
    };
    // (the case, what follows the record by which an agent opens `f`, what is listed, the newest first)
    type Row = (&'static str, Label, bool, Option<&'static str>);
    let rows: [(&str, Vec<Event>, Vec<Row>); 11] = [
        ("opened", vec![], vec![in_force("found")]),
        (
            "stated again by a later attempt",
            vec![owes("f", "again", later)],
            vec![in_force("again"), restated("found")],
        ),
        (
            "stated again, then closed",
            vec![owes("f", "again", later), says(DECISION, "done", "f")],
            vec![
                listed("done"),
                replaced("again", "done"),
                replaced("found", "done"),
            ],
        ),
        (
            "restated by the operator",
            vec![restates("")],
            vec![in_force("found")],
        ),
        (
            "restated by him in place of itself",
            vec![restates("f")],
            vec![in_force("found")],
        ),
        (
            "a lesson of his under its id",
            vec![says(LESSON, "f", "")],
            vec![listed("f"), in_force("found")],
        ),
        (
            "closed by a decision that names it",
            vec![says(DECISION, "done", "f")],
            vec![listed("done"), replaced("found", "done")],
        ),
        (
            "closed by a decision of its id",
            vec![says(DECISION, "f", "")],
            vec![listed("f"), restated("found")],
        ),
        (
            "closed, then opened again by the operator",
            vec![says(DECISION, "done", "f"), restates("")],
            vec![listed("done"), in_force("found")],
        ),
        (
            "superseded by an obligation of the operator's",
            vec![{
                let mut body = obligation("o", "another");
                body["supersedes"] = json!("f");
                stamped(DECISION, body, &[])
            }],
            vec![replaced("found", "o")],
        ),
        (
            "beside another agent's",
            vec![owes("g", "other", later), says(DECISION, "done", "f")],
            vec![listed("done"), in_force("other"), replaced("found", "done")],
        ),
    ];
    for (case, since, expected) in rows {
        let store = Store::open(":memory:").unwrap();
        let log = [vec![owes("f", "found", first)], since].concat();
        store.append("run", ExpectedRevision::Any, &log).unwrap();
        let sidecar = Sidecar::read(&store, "run").unwrap();
        let memory = sidecar.memory();
        let read: Vec<_> = (memory.iter())
            .map(|one| {
                let by = one.replaced_by.as_ref().map(|by| &*by.id);
                let peer = &one.peer;
                (&*peer.summary, peer.label.clone(), peer.owed, by)
            })
            .collect();
        assert_eq!(read, expected, "{case}");
    }
}

/// THE STEPS FROM A RECORD TO ITS LATEST REPLACEMENT (spec 304): each is the earliest decision
/// recorded after the one before it that supersedes that one's id, an obligation among them, so a
/// decision recorded before the one it names is no step and an id that comes round again ends. Every
/// decision beside the steps that supersedes the record's own id is told apart from them, once however
/// often it was recorded, and each decision says what it replaces.
#[test]
fn a_records_steps_lead_to_its_latest_replacement() {
    use common::fixtures::decision;
    use serde_json::json;
    // (the id of a decision, what it supersedes, whether it is an obligation), oldest first
    type Log = &'static [(&'static str, &'static str, bool)];
    // of each listed record, oldest first: its steps, the others that supersede it
    type Told = &'static [(&'static [&'static str], &'static [&'static str])];
    let rows: [(&str, Log, Told); 9] = [
        (
            "a chain of three",
            &[("a", "", false), ("b", "a", false), ("c", "b", false)],
            &[(&["b", "c"], &[]), (&["c"], &[]), (&[], &[])],
        ),
        (
            "several replacing one",
            &[
                ("a", "", false),
                ("b", "a", false),
                ("c", "a", false),
                ("d", "b", false),
                ("e", "a", false),
            ],
            &[
                (&["b", "d"], &["c", "e"]),
                (&["d"], &[]),
                (&[], &[]),
                (&[], &[]),
                (&[], &[]),
            ],
        ),
        (
            "one that replaces it and its replacement",
            &[
                ("a", "", false),
                ("b", "a", false),
                ("c", "b", false),
                ("c", "a", false),
            ],
            &[(&["b", "c"], &[]), (&["c"], &[]), (&[], &[]), (&[], &[])],
        ),
        (
            "a replacement recorded twice",
            &[("a", "", false), ("b", "a", false), ("b", "a", false)],
            &[(&["b"], &[]), (&[], &[]), (&[], &[])],
        ),
        (
            "one recorded before what it names",
            &[("a", "", false), ("c", "b", false), ("b", "a", false)],
            &[(&["b"], &[]), (&[], &[]), (&[], &[])],
        ),
        (
            "an id restated between two",
            &[
                ("a", "", false),
                ("b", "a", false),
                ("a", "", false),
                ("c", "a", false),
            ],
            &[(&["b"], &["c"]), (&[], &[]), (&["c"], &[]), (&[], &[])],
        ),
        (
            "one that names itself",
            &[("a", "", false), ("a", "a", false)],
            &[(&["a"], &[]), (&[], &[])],
        ),
        (
            "an id that comes round again",
            &[("a", "", false), ("b", "a", false), ("a", "b", false)],
            &[(&["b", "a"], &[]), (&["a"], &[]), (&[], &[])],
        ),
        (
            "an obligation among them",
            &[("a", "", false), ("o", "a", true), ("d", "o", false)],
            &[(&["o", "d"], &[]), (&[], &[])],
        ),
    ];
    for (case, log, told) in rows {
        let event = |&(id, supersedes, owed): &(&str, &str, bool)| {
            let mut body = json!({"id": id, "summary": "s", "supersedes": supersedes});
            if owed {
                body["owed"] = json!({"owner": "op", "reason": "r", "closes": "c"});
            }
            decision(body)
        };
        let events: Vec<Event> = log.iter().map(event).collect();
        let store = Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, &events).unwrap();
        let sidecar = Sidecar::read(&store, "run").unwrap();
        let mut memory = sidecar.memory();
        memory.reverse();
        let listed = log.iter().filter(|(.., owed)| !owed);
        let named: Vec<Option<&str>> = (listed)
            .map(|&(_, supersedes, _)| Some(supersedes).filter(|id| !id.is_empty()))
            .collect();
        let replaces: Vec<Option<&str>> = memory.iter().map(|r| r.replaces.as_deref()).collect();
        assert_eq!(replaces, named, "{case}: what each replaces");
        let read: Vec<Replacements> = memory.iter().map(|r| sidecar.replacements(r)).collect();
        let strings = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
        let want: Vec<Replacements> = (told.iter())
            .map(|(steps, others)| Replacements {
                steps: strings(steps),
                others: strings(others),
            })
            .collect();
        assert_eq!(read, want, "{case}");
    }
}

/// ONLY A DECISION REPLACES (spec 304): what a lesson or a finding names in a `supersedes` of its
/// own is replaced by nothing, as the label reads it, and neither is what a decision of no id names.
#[test]
fn a_record_that_supersedes_nothing_replaces_nothing() {
    use contextgraph::{
        TYPE_DECISION_MADE as DECISION, TYPE_LESSON_LEARNED as LESSON,
        TYPE_REVIEW_FINDING as FINDING,
    };
    use serde_json::json;
    // (the kind, its id, what it says it supersedes, what it replaces)
    for (kind, id, supersedes, replaces) in [
        (DECISION, "r", json!("a"), Some("a")),
        (DECISION, "", json!("a"), None),
        (DECISION, "r", json!(["a"]), None),
        (LESSON, "r", json!("a"), None),
        (FINDING, "r", json!("a"), None),
    ] {
        let events = [
            stamped(DECISION, json!({"id": "a", "summary": "s"}), &[]),
            stamped(kind, json!({"id": id, "supersedes": supersedes}), &[]),
        ];
        let store = Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, &events).unwrap();
        let sidecar = Sidecar::read(&store, "run").unwrap();
        let memory = sidecar.memory();
        assert_eq!(memory[0].replaces.as_deref(), replaces, "{kind} {id:?}");
        let steps = sidecar.replacements(&memory[1]).steps;
        assert_eq!(steps.len(), replaces.iter().len(), "{kind} {id:?}");
    }
}

/// WHO RECORDED A RECORD (spec 304): the reviewer a finding names, and beside it the agent its
/// stamps name where that is another; else the name the body gives, before the agent its stamps
/// name, the actor before the spawn's role; else rigger, of what rigger's own writers alone stamp;
/// and nobody where none of these stands, the orchestrator a stamp names never among them.
#[test]
fn a_record_says_who_recorded_it_in_one_order() {
    use contextgraph::{
        META_ACTOR, TYPE_DECISION_MADE as DECISION, TYPE_LESSON_LEARNED as LESSON,
        TYPE_REVIEW_FINDING as FINDING,
    };
    use rigger::eventstore::META_REPLAY_KEY;
    use run::stamp::{META_CLONE, META_RIGGERS_OWN};
    use serde_json::json;
    type Stamps = &'static [(&'static str, &'static str)];
    const SPAWN: Stamps = &[(META_SPAWN, "u1/lens:sdet#0~retry1")];
    const BOTH: Stamps = &[
        (META_ACTOR, "implementer"),
        (META_SPAWN, "u1/lens:sdet#0"),
        ("orchestrator", "console"),
    ];
    const OWN: Stamps = &[(META_CLONE, "/work/a"), (META_RIGGERS_OWN, "true")];
    const KEYED: Stamps = &[(META_CLONE, "/work/a"), (META_REPLAY_KEY, "lesson:l-1")];
    const TERMINAL: Stamps = &[(META_CLONE, "/work/a"), ("orchestrator", "console")];
    // (the kinds, the name in the body, the stamps, the reviewer, who else recorded it)
    type Row = (
        &'static [&'static str],
        Option<&'static str>,
        Stamps,
        Option<&'static str>,
        Option<&'static str>,
    );
    let rows: [Row; 13] = [
        (&[FINDING], Some("lens:sdet"), &[], Some("lens:sdet"), None),
        (
            &[FINDING],
            Some("lens:sdet"),
            SPAWN,
            Some("lens:sdet"),
            None,
        ),
        (&[FINDING], Some("me"), SPAWN, Some("me"), Some("lens:sdet")),
        (&[FINDING], Some("me"), OWN, Some("me"), None),
        (&[FINDING], Some(""), SPAWN, None, Some("lens:sdet")),
        (
            &[DECISION, LESSON],
            Some("byran"),
            SPAWN,
            None,
            Some("byran"),
        ),
        (&[DECISION, LESSON], Some("byran"), OWN, None, Some("byran")),
        (
            &[DECISION, LESSON],
            Some(""),
            SPAWN,
            None,
            Some("lens:sdet"),
        ),
        (
            &[DECISION, LESSON, FINDING],
            None,
            BOTH,
            None,
            Some("implementer"),
        ),
        (
            &[DECISION, LESSON, FINDING],
            None,
            OWN,
            None,
            Some("rigger"),
        ),
        (
            &[DECISION, LESSON, FINDING],
            None,
            KEYED,
            None,
            Some("rigger"),
        ),
        (&[DECISION, LESSON, FINDING], None, TERMINAL, None, None),
        (&[DECISION, LESSON, FINDING], None, &[], None, None),
    ];
    for (kinds, by, stamps, reviewer, other) in rows {
        for kind in kinds {
            let mut body = json!({"id": "r", "summary": "s"});
            if let Some(by) = by {
                body["by"] = json!(by);
            }
            let store = Store::open(":memory:").unwrap();
            let events = [stamped(kind, body, stamps)];
            store.append("run", ExpectedRevision::Any, &events).unwrap();
            let sidecar = Sidecar::read(&store, "run").unwrap();
            let want = Recorder {
                reviewer: reviewer.map(str::to_string),
                by: other.map(str::to_string),
            };
            assert_eq!(
                sidecar.memory()[0].recorder(),
                want,
                "{kind} {by:?} {stamps:?}"
            );
        }
    }
}

/// RESTATED BY A LATER RECORD (spec 145, rule (b)): a record reads `HISTORICAL: restated later`
/// when a record of any kind recorded after it, obligation or not, carries its id in its own
/// `id` field and decodes as its kind's peer type, and an empty id is never evidence. Its rows,
/// oldest first, before the run's `RunStarted`: decision `d-by-lesson`, which a later lesson
/// restates; lesson `l-by-decision`, which a later decision restates; decision `d-by-owed`,
/// which a later obligation restates; `d-gov`, whose id a later decision with a string
/// `governs`, which does not decode, carries; `d-about`, which a later lesson's `about` names;
/// an empty-id decision; `d-both`, which `s-both` supersedes and a later record restates, so it
/// reads `superseded by s-both`, rule (a) checked before (b); and finding `f-x`, which a later
/// finding restates, so it reads `restated later` and not `recorded before this run`, rule (b)
/// checked before (c). After the `RunStarted` come those later records, `s-both` and a second
/// empty-id decision; each listed one reads LIVE, the second empty-id decision beside the
/// first, and neither the obligation nor the undecodable decision is listed. The log is the
/// shared [`restating_log`](common::fixtures::restating_log).
#[test]
fn a_record_a_later_record_restates_reads_historical_restated_later() {
    let restated = || Label::Historical("restated later".to_string());
    let expected: Vec<(&str, String, Label)> = [
        ("finding", "f-x", Label::Live),
        ("decision", "d-both", Label::Live),
        ("decision", "s-both", Label::Live),
        ("decision", "", Label::Live),
        ("lesson", "l-about", Label::Live),
        ("decision", "l-by-decision", Label::Live),
        ("lesson", "d-by-lesson", Label::Live),
        ("decision", "", Label::Live),
        ("decision", "d-about", Label::Live),
        ("decision", "d-gov", Label::Live),
        ("lesson", "l-by-decision", restated()),
        ("finding", "f-x", restated()),
        (
            "decision",
            "d-both",
            Label::Historical("superseded by s-both".to_string()),
        ),
        ("decision", "d-by-owed", restated()),
        ("decision", "d-by-lesson", restated()),
    ]
    .into_iter()
    .map(|(noun, id, label)| (noun, id.to_string(), label))
    .collect();
    assert_eq!(labelled(&common::fixtures::restating_log(), &[]), expected);
}

/// RESTATED INSIDE ONE RUN (spec 145, rule (b)): decision `d-run` recorded twice in a row
/// reads `HISTORICAL: restated later` at its first record and LIVE at its second, after a
/// `RunStarted` and in a read holding none alike, so a rule (b) held to records before the run
/// fails; and the carrier is compared as a position, so one taken as its index in the read, one
/// below its position here, reads the first record LIVE and fails.
#[test]
fn a_record_restated_inside_one_run_reads_historical_restated_later() {
    let d_run = || common::fixtures::decision(serde_json::json!({"id": "d-run", "summary": "s"}));
    let expected = [
        ("decision", "d-run".to_string(), Label::Live),
        (
            "decision",
            "d-run".to_string(),
            Label::Historical("restated later".to_string()),
        ),
    ];
    // (the case, what the read holds before the pair)
    let cases = [
        (
            "a RunStarted",
            vec![common::fixtures::run_started("r1", &[])],
        ),
        ("no RunStarted", vec![]),
    ];
    for (case, mut log) in cases {
        log.extend([d_run(), d_run()]);
        assert_eq!(labelled(&log, &[]), expected, "{case}");
    }
}

/// THE RUN BOUNDARY RANKS BELOW THE LABEL (spec 145): over a read with no ceremony and no
/// calling unit, the shared [`run_boundary_log`](common::fixtures::run_boundary_log) ranked
/// over a.rs and b.rs. Every HISTORICAL record ranks below every LIVE one, `h-late`, recorded
/// after the `RunStarted`, included, so a rank ordering by run before the label fails; the
/// earlier-run LIVE `d-two` ranks below `d-one`, recorded directly after the `RunStarted`,
/// though it names more of the files, so a rank blind to the run fails; and the earlier-run
/// lesson `l-two` ranks above `d-one`, so a rank counting a lesson's run fails.
#[test]
fn the_run_boundary_ranks_below_the_label() {
    let expected: Vec<(&str, String, Label)> = [
        ("lesson", "l-two", Label::Live),
        ("decision", "s-late", Label::Live),
        ("decision", "d-one", Label::Live),
        ("decision", "d-two", Label::Live),
        (
            "decision",
            "h-late",
            Label::Historical("superseded by s-late".to_string()),
        ),
        (
            "finding",
            "f-old",
            Label::Historical("recorded before this run".to_string()),
        ),
    ]
    .into_iter()
    .map(|(noun, id, label)| (noun, id.to_string(), label))
    .collect();
    assert_eq!(
        labelled(&common::fixtures::run_boundary_log(), &["a.rs", "b.rs"]),
        expected
    );
}

/// A decision, a reviewer's finding and a prior run's lesson about a.rs, each beside one of its
/// kind about b.rs, are listed for a.rs alone, whole: so concurrent lenses see each other's
/// findings on their next read, and `rigger peers` recovers the lessons a capped prompt left out.
#[test]
fn each_kind_of_peer_record_is_scoped_to_the_blast_radius() {
    for (type_, scope) in [
        (contextgraph::TYPE_DECISION_MADE, "governs"),
        (contextgraph::TYPE_REVIEW_FINDING, "about"),
        (contextgraph::TYPE_LESSON_LEARNED, "about"),
    ] {
        let scoped = peers_scoped_to(
            type_,
            ["a", "b"],
            ["a.rs", "b.rs"],
            "a.rs",
            |id, file| serde_json::json!({"id": id, "summary": format!("on {file}"), scope: [file]}),
        );
        let on_a = ("a".to_string(), "on a.rs".to_string());
        assert_eq!(scoped, [on_a], "{type_}");
    }
}

const MAIL: &str = "src/mail.rs";
const RATES: &str = "src/rates.rs";
const TABLE: &str = "src/table.rs";

/// What `rigger peers` and `rigger_peers` list in `root` for `files`, line by line.
fn peers_listed(root: &Path, files: &[&str]) -> Vec<String> {
    let (printed, told) = common::mcp::peer_surfaces(root, files);
    let lines: Vec<String> = printed.lines().map(str::to_string).collect();
    assert_eq!(told, json!({"records": lines}), "{files:?}");
    lines
}

/// How a list gives the decision `record`, labelled `label`.
fn line(record: &Event, label: Label) -> String {
    rigger::mcpserver::peer_line(&RankedPeer {
        noun: PeerDecision::NOUN,
        id: id_of(record),
        by: String::new(),
        summary: data(record)["summary"].as_str().unwrap().to_string(),
        label,
        owed: false,
    })
}

fn live(record: &Event) -> String {
    line(record, Label::Live)
}

fn ended(record: &Event, by: &str) -> String {
    line(record, Label::Historical(by.to_string()))
}

/// What an agent is given at its launch of the part called `part` that `record` corrects to `words`, with `more`
/// said of it.
fn given(part: &str, words: &str, record: &Event, more: &[String]) -> String {
    let told = correction(PART_STANDS, words, record, more);
    let told: String = told.iter().map(|line| format!("  {line}\n")).collect();
    let slots = [("path", part), ("told", &*told)];
    fill(rigger_conductor::prompt_surface::FILE_ON_RECORD, &slots)
}

/// The piece `u` of `run` lands on its run's branch, its writer having said that [`MAIL`] is for `words`, over the
/// correction `of` where one is given. The record that is.
fn mail_is_written_of(run: &Run, root: &Path, words: &str, of: Option<&Event>) -> Event {
    let writer = "u/implementer#0";
    let mut answer = json!({"path": MAIL, "account": words});
    if let Some(of) = of {
        answer["correction"] = json!(id_of(of));
    }
    let wrote = run.records_by_its_tool(root, writer, Run::answering(writer, json!([answer])));
    run.hands_back(writer);
    run.is_approved(writer);
    run.lands("u");
    wrote
}

/// GIVEN a file, a group of two files and the system, each corrected by the owner, WHEN the peers are listed or an
/// agent is launched that is given the decisions governing its files, THEN each has his words as a ruling of his, by
/// the files of its part, until they no longer stand.
#[test]
fn a_correction_is_listed_as_a_ruling_until_it_is_replaced() {
    the_lists_hold_it_until_it_no_longer_stands();
    a_launch_is_given_it_while_it_exists_for_its_run();
}

fn the_lists_hold_it_until_it_no_longer_stands() {
    let dir = project_of_parts();
    let root = dir.path();
    let listed = |files: &[&str]| peers_listed(root, files);

    let mail = owner_says(root, MAIL, "It sends letters.");
    let group = owner_says(root, &group_of(root, RATES), "It sets prices.");
    let system = owner_says(root, ".", "It is for farmers.");
    for (record, words) in [
        (&mail, "It sends letters."),
        (&group, "It sets prices."),
        (&system, "It is for farmers."),
    ] {
        assert!(live(record).ends_with(words), "{}", live(record));
    }
    // (the files asked for, the corrections listed for them)
    let rows: [(&[&str], Vec<&Event>); 5] = [
        (&[MAIL], vec![&mail]),
        (&[RATES], vec![&group]),
        (&[TABLE], vec![&group]),
        (&["docs/rates.md"], vec![]),
        (&[], vec![&system, &group, &mail]),
    ];
    let reads = |as_what: &dyn Fn(&Event) -> String, when: &str| {
        for (files, records) in &rows {
            let expected: Vec<String> = records.iter().map(|record| as_what(record)).collect();
            assert_eq!(listed(files), expected, "{when}: {files:?}");
        }
    };
    reads(&live, "corrected");

    let run = Run::of(root, "r");
    let writer = "u/implementer#0";
    let over = |mut entry: serde_json::Value, of: &Event| {
        entry["correction"] = json!(id_of(of));
        entry
    };
    let files = json!([over(json!({"path": MAIL, "account": "It posts."}), &mail)]);
    let mut account = Run::answering(writer, files);
    account["account"]["parts"] = json!([
        over(part_is_for("group", RATES, "It bills."), &group),
        over(
            json!({"of": "system", "account": "It is for millers."}),
            &system
        ),
    ]);
    let wrote = run.records_by_its_tool(root, writer, account);
    run.hands_back(writer);
    run.is_approved(writer);
    run.lands("u");
    reads(&live, "an account over each is pending");

    run.reaches_main();
    let by = said(PART_REPLACED_BY, &wrote, "");
    assert!(
        by.contains("u/implementer#0") && by.contains("run r "),
        "{by}"
    );
    reads(
        &|record| ended(record, by.trim()),
        "that is on the main line",
    );

    let again = owner_says(root, MAIL, "It sends parcels.");
    let was = ended(&mail, by.trim());
    assert_eq!(listed(&[MAIL]), [live(&again), was.clone()]);
    let superseded =
        |record: &Event, by: &Event| ended(record, &format!("superseded by {}", id_of(by)));
    let last = owner_says(root, MAIL, "It sends both.");
    let was_again = superseded(&again, &last);
    assert_eq!(
        listed(&[MAIL]),
        [live(&last), was_again.clone(), was.clone()]
    );
    let accepted = owner_says(root, MAIL, "--accept");
    let was_last = superseded(&last, &accepted);
    assert_eq!(listed(&[MAIL]), [was_last, was_again, was]);
}

/// A project on `main` that holds [`rates_and_mail`], whose agents `workflow` runs.
fn project_that_runs(workflow: &str) -> tempfile::TempDir {
    let agents = [
        ("planner", "Plan it."),
        ("worker", "Do the unit."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    let project = common::cli::project_of_agents(&agents, workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    common::cli::init_event_log(root);
    holds(root, &rates_and_mail(), &[]);
    project
}

/// What the planner of a run started in another clone of `root` is told, whose stage is `named`: of a run of no
/// spec it starts from the files that hold that name.
fn a_planner_is_told(root: &Path, named: &str) -> String {
    use common::fixtures::{commit_definitions, recorded_task};
    let beside = common::cli::clone_beside(root);
    let clone = beside.path().join("ran");
    let workflow = format!(
        "defaults:\n  grounder: symbols\nstages:\n  {named}:\n    agent: planner\n    \
         produces: dag\n"
    );
    std::fs::write(clone.join(".rigger/workflow.yml"), workflow).unwrap();
    commit_definitions(&clone);
    // Its run starts from what its own `main` holds, this workflow, and not from what `root` has.
    common::fixtures::git_ok_with_identity(&clone, &["remote", "remove", "origin"]);
    let arms = "  *\"Plan it.\"*)\n    printf '%s\\n' \"$first\" > \"$here/planner\"\n    ;;\n";
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = common::cli::run_on_arms(&clone, &["run"], scratch.path(), arms);
    assert!(ok, "{named}: {out}\n{err}");
    recorded_task(&fake.path().join("bin").join("planner"))
}

fn a_launch_is_given_it_while_it_exists_for_its_run() {
    use common::cli::{emit_answers, emit_answers_and_parts, run_on_arms};
    use common::fixtures::recorded_task;
    let workflow = r#"defaults:
  grounder: symbols
gates:
  ok: { run: "true", kind: core }
stages:
  one:
    agent: worker
    gates: [ok]
    on_pass: merge
    coverage: "`src/mail.rs` and `src/rates.rs` change"
    review: { lenses: [lens], adjudicator: judge }
  two:
    needs: [one]
    agent: worker
    gates: [ok]
    on_pass: merge
    coverage: "`src/mail.rs` and `src/rates.rs` change"
    review: { lenses: [lens], adjudicator: judge }
"#;
    let project = project_that_runs(workflow);
    let root = project.path();

    // A function of each file, and what no file holds.
    const OF_MAIL: &str = "stamp";
    const OF_TABLE: &str = "cell";
    const OF_NONE: &str = "unheld";
    let before = a_planner_is_told(root, OF_MAIL);

    let mail = owner_says(root, MAIL, "It sends letters.");
    let (group, _) = is_in(root, RATES);
    let group = group.unwrap();
    let prices = owner_says(root, &group[0], "It sets prices.");
    let system = owner_says(root, ".", "It is for farmers.");
    let of_mail = given(MAIL, "It sends letters.", &mail, &[]);
    let of_system = given(PART_SYSTEM, "It is for farmers.", &system, &[]);
    let called = part_called("group", &group);
    let of_group = given(&called, "It sets prices.", &prices, &[fits([10, 10, 0])]);
    let all = ["It sends letters.", "It sets prices.", "It is for farmers."];
    // (what the planner starts from, what it is given, which of the owner's words)
    let rows = [
        (
            OF_MAIL,
            [&*of_mail, &of_system].concat(),
            vec![all[0], all[2]],
        ),
        (
            OF_TABLE,
            [&*of_system, &of_group].concat(),
            vec![all[2], all[1]],
        ),
        (OF_NONE, of_system.clone(), vec![all[2]]),
    ];
    for (named, given, words) in rows {
        let told = a_planner_is_told(root, named);
        assert!(told.contains(&given), "{named}: {given}\nin\n{told}");
        assert_eq!(
            common::repo::words_in(&told, &all),
            words,
            "{named}: {told}"
        );
    }

    let over = |mut entry: serde_json::Value, of: &Event| {
        entry["correction"] = json!(id_of(of));
        json!([entry])
    };
    let files = over(json!({"path": MAIL, "account": "It posts."}), &mail);
    let parts = over(
        json!({"of": "system", "account": "It is for millers."}),
        &system,
    );
    let in_a_run = [
        rigger::driver::SPAWN_ENV,
        rigger::gate::STORE_FENCE_ENV,
        rigger::gate_channel::GATE_SOCKET_ENV,
        rigger::run::stamp::CLONE_ENV,
    ];
    // The lens of the second piece lists the peers, and then the owner corrects again, at his own terminal.
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    case "$RIGGER_SPAWN" in
    one/*) echo "// more" >> src/mail.rs; {one} ;;
    *) echo "its own" > later.txt; {two} ;;
    esac
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens-${{RIGGER_SPAWN%%/*}}"
    case "$RIGGER_SPAWN" in
    two/*) (
        cd '{root}'
        unset {in_a_run}
        "$RIGGER_TEST_BIN" peers {MAIL} > "$here/peers"
        "$RIGGER_TEST_BIN" correct {MAIL} "It sends parcels." >&2
    ) ;;
    esac
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge-${{RIGGER_SPAWN%%/*}}"
    echo '{{"verdict":"approve"}}'
    ;;
"#,
        one = emit_answers_and_parts("one", &files, &parts),
        two = emit_answers(
            "two",
            &json!([{"path": "later.txt", "account": "Its own."}])
        ),
        root = root.display(),
        in_a_run = in_a_run.join(" "),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "both pieces land: {out}\n{err}");
    let bin = fake.path().join("bin");
    let task = |launch: &str| recorded_task(&bin.join(launch));

    let whole = [&*of_mail, &of_system, &of_group].concat();
    for reviewer in ["lens-one", "judge-one"] {
        let told = task(reviewer);
        assert!(told.contains(&whole), "{reviewer}: {whole}\nin\n{told}");
    }
    let told = task("lens-two");
    assert!(told.contains(&of_group), "{of_group}\nin\n{told}");
    assert_eq!(common::repo::words_in(&told, &all), [all[1]], "{told}");
    let summary = data(&mail)["summary"].as_str().unwrap().to_string();
    let live = format!("decision {} | LIVE | {summary}\n", id_of(&mail));
    assert_eq!(common::fixtures::read_text(&bin.join("peers")), live);

    let parcels = (common::cli::read_run_events(root).into_iter())
        .filter(|event| event.type_ == contextgraph::TYPE_DECISION_MADE)
        .find(|event| data(event)["supersedes"] == json!(id_of(&mail)))
        .unwrap();
    let of_parcels = given(MAIL, "It sends parcels.", &parcels, &[]);
    let told = task("judge-two");
    let now = [&*of_parcels, &of_group].concat();
    assert!(told.contains(&now), "{now}\nin\n{told}");

    let told = a_planner_is_told(root, OF_MAIL);
    let of_another_run = [&*of_parcels, &of_system].concat();
    assert!(
        told.contains(&of_another_run),
        "{of_another_run}\nin\n{told}"
    );

    for part in [MAIL, &group[0], "."] {
        owner_says(root, part, "--accept");
    }
    assert_eq!(a_planner_is_told(root, OF_MAIL), before, "none stands");
}

/// GIVEN a file and a group the owner corrected, and the built dash up over them, WHEN an account over the file's
/// is pending, then reaches the main line, and he then corrects the file twice more and accepts, THEN at each step
/// the dash's memory of that file marks every correction as both lists of the peers do, read in the project's folder
/// or in a tree of an agent's, and names the decision by which one ended where that was his; the group's stays in
/// force for each file it had.
#[test]
fn the_dashs_memory_and_an_agents_tree_mark_a_correction_as_the_peers_do() {
    let dir = project_of_parts();
    let root = dir.path();
    let first = owner_says(root, MAIL, "It sends letters.");
    let group = owner_says(root, &group_of(root, RATES), "It sets prices.");
    let scratch = tempfile::tempdir().unwrap();
    let tree = common::fixtures::linked_worktree(root, scratch.path().join("tree"));
    let (_dash, served) = dash_over(root, &scratch.path().join("state"));
    // That every list for `part` holds `expected`: each correction, and why it ended and by which decision of his.
    type Ended<'t> = Option<(String, Option<&'t Event>)>;
    let reads = |part: &str, expected: &[(&Event, Ended)], when: &str| {
        let lines = |(record, how): &(&Event, Ended)| match how {
            None => live(record),
            Some((why, _)) => ended(record, why),
        };
        let lines: Vec<String> = expected.iter().map(lines).collect();
        for place in [root, &tree] {
            assert_eq!(peers_listed(place, &[part]), lines, "{when}: {place:?}");
        }
        let marks = expected.iter().map(|(record, how)| {
            let mark = how.as_ref().map(|(why, by)| {
                let by = by.map(|by| json!({"id": id_of(by), "listed": true}));
                json!({"reason": why, "by": by})
            });
            json!([id_of(record), data(record)["summary"], mark])
        });
        let asks = format!("/api/console/memory?historical=yes&part={part}");
        let answer = json_at(&served, &asks);
        let rows = answer["records"].as_array().unwrap().iter();
        let rows = rows.map(|row| json!([row["id"], row["summary"], row["mark"]]));
        assert_eq!(
            json!(rows.collect::<Vec<_>>()),
            json!(marks.collect::<Vec<_>>()),
            "{when}"
        );
    };
    let by_him = |by| Some((format!("superseded by {}", id_of(by)), Some(by)));

    reads(MAIL, &[(&first, None)], "corrected");
    let run = Run::of(root, "r");
    let wrote = mail_is_written_of(&run, root, "It posts.", Some(&first));
    reads(MAIL, &[(&first, None)], "an account over it is pending");
    run.reaches_main();
    let by_run = said(PART_REPLACED_BY, &wrote, "").trim().to_string();
    let replaced = || Some((by_run.clone(), None));
    reads(MAIL, &[(&first, replaced())], "that is on the main line");

    let again = owner_says(root, MAIL, "It sends parcels.");
    reads(
        MAIL,
        &[(&again, None), (&first, replaced())],
        "corrected again",
    );
    let last = owner_says(root, MAIL, "It sends both.");
    let accepted = owner_says(root, MAIL, "--accept");
    let all = [
        (&last, by_him(&accepted)),
        (&again, by_him(&last)),
        (&first, replaced()),
    ];
    reads(MAIL, &all, "accepted");
    for part in [RATES, TABLE] {
        reads(part, &[(&group, None)], "the group's");
    }
}

/// GIVEN a file with an account on the main line, WHEN the owner corrects it and an account is then written over his
/// words, THEN neither list of the peers asks git for more than it did with no correction on record, until that
/// account is recorded.
#[test]
fn the_peers_ask_git_only_for_an_account_over_a_correction() {
    let dir = project_of_parts();
    let root = dir.path();
    let before = Run::of(root, "before");
    mail_is_written_of(&before, root, "It posts.", None);
    before.reaches_main();
    let scratch = tempfile::tempdir().unwrap();
    // The git commands `rigger peers` runs, then those one call of `rigger_peers` does.
    let asked = |when: &str| {
        let (_, printed) = traced_read(root, &["peers", MAIL], &[], &scratch.path().join(when));
        let trace = scratch.path().join(format!("{when} tool"));
        let envs = [("GIT_TRACE", trace.to_str().unwrap())];
        let session = common::cli::rigger_command(root, &["mcp"], &envs, scratch.path());
        let mut session = common::mcp::McpSession::from_command(session);
        session.initialize();
        let traced = || std::fs::read_to_string(&trace).unwrap_or_default();
        let opened = traced().len();
        session.peers(&[MAIL]);
        let told = traced()[opened..].to_string();
        session.finish_cleanly();
        [git_commands(&printed), git_commands(&told)]
    };
    let none = asked("none");
    assert_eq!(none[1], [""; 0], "a call of the tool asks git nothing");
    let mail = owner_says(root, MAIL, "It sends letters.");
    assert_eq!(asked("corrected"), none);

    let over = Run::of(root, "over");
    mail_is_written_of(&over, root, "It posts parcels.", Some(&mail));
    for (then, none) in asked("written over").iter().zip(&none) {
        assert!(then.len() > none.len(), "git is asked: {then:?}");
    }
}

/// GIVEN a file, a group and a concept the owner corrected, WHEN the main line then renames the file and the group
/// gets a file more, THEN a planner started from either is given his words of each part that now holds it, and the
/// lists have each correction for the files its part had as he made it.
#[test]
fn a_launch_goes_by_what_a_part_holds_now_and_the_lists_by_what_it_held_when_corrected() {
    const POST: &str = "src/post.rs";
    const FEES: &str = "src/fees.rs";
    let planned = "stages:\n  p:\n    agent: planner\n    produces: dag\n";
    let dir = project_that_runs(planned);
    let root = dir.path();
    let concept = |document: &str| {
        let (_, concepts) = is_in(root, document);
        assert_eq!(concepts.len(), 1, "premise: {document} is in {concepts:?}");
        concepts[0].clone()
    };
    let mail = owner_says(root, MAIL, "It sends letters.");
    let prices = owner_says(root, &group_of(root, RATES), "It sets prices.");
    let costs = owner_says(root, &concept("docs/rates.md")[0], "What a price is.");

    git_ok_with_identity(root, &["mv", MAIL, POST]);
    let all = [(RATES, &OF_RATES[..]), (TABLE, &OF_TABLE), (FEES, &["fee"])];
    holds(root, &calling_each_other(&all), &[]);
    let (group, _) = is_in(root, FEES);
    let group = group.unwrap();
    for file in [RATES, TABLE] {
        assert_eq!(group_of(root, file), group[0], "premise: {file} is of it");
    }

    // (the file asked for, the corrections listed for it): each file is a member of one concept at most, and
    // `src/rates.rs`, which two cite, is one of the other.
    let rows: [(&str, Vec<&Event>); 6] = [
        (MAIL, vec![&mail]),
        (POST, vec![]),
        (RATES, vec![&prices]),
        (TABLE, vec![&costs, &prices]),
        ("docs/rates.md", vec![&costs]),
        (FEES, vec![]),
    ];
    for (file, records) in rows {
        let expected: Vec<String> = records.into_iter().map(live).collect();
        assert_eq!(peers_listed(root, &[file]), expected, "{file}");
    }

    let words = ["It sends letters.", "It sets prices.", "What a price is."];
    let called = part_called("group", &group);
    let of_prices = given(&called, words[1], &prices, &[fits([10, 10, 2])]);
    let called = part_called("concept", &concept("docs/rates.md"));
    let of_costs = given(&called, words[2], &costs, &[fits([3, 3, 0])]);
    let of_mail = given(POST, words[0], &mail, &[]);
    // (what the planner starts from, what it is given, which of the owner's words)
    let rows = [
        ("fee", [of_prices, of_costs].concat(), &words[1..]),
        ("stamp", of_mail, &words[..1]),
    ];
    for (named, given, its) in rows {
        let told = a_planner_is_told(root, named);
        assert!(told.contains(&given), "{named}: {given}\nin\n{told}");
        assert_eq!(
            common::repo::words_in(&told, &words),
            its,
            "{named}: {told}"
        );
    }
}

/// GIVEN a corrected file the main line renamed, and another file at the path it had, WHEN the owner corrects that
/// one too, THEN both corrections stand, for the peers as for who asks what the first is for; and once an account
/// over the second is on the main line that one has ended for good, though its file is gone and the first is back at
/// the path.
#[test]
fn a_correction_of_another_file_at_its_path_ends_none() {
    let dir = project_of_parts();
    let root = dir.path();
    const MOVED: &str = "src/post.rs";
    let text = |path: &str| std::fs::read_to_string(root.join(path)).unwrap();
    let first = owner_says(root, MAIL, "It sends letters.");
    holds(root, &[(MOVED.to_string(), text(MAIL))], &[MAIL]);
    let another = |name: &str| (MAIL.to_string(), format!("pub fn {name}() {{}}\n"));
    holds(root, &[another("inbox")], &[]);

    let second = owner_says(root, MAIL, "It reads the inbox.");
    assert_eq!(data(&second).get("supersedes"), None, "{:?}", data(&second));
    let shown = common::cli::run_rigger_ok(root, &["graph", "--show", MOVED]);
    let stands = correction(PART_STANDS, "It sends letters.", &first, &[]);
    assert!(shown.contains(&stands.join("\n")), "{shown}");
    assert_eq!(peers_listed(root, &[MAIL]), [live(&second), live(&first)]);

    let run = Run::of(root, "r");
    let wrote = mail_is_written_of(&run, root, "It reads mail.", Some(&second));
    run.reaches_main();
    let by = said(PART_REPLACED_BY, &wrote, "").trim().to_string();
    let lists = [live(&first), ended(&second, &by)];
    assert_eq!(peers_listed(root, &[MAIL]), lists);

    holds(root, &[], &[MAIL]);
    holds(root, &[(MAIL.to_string(), text(MOVED))], &[MOVED]);
    assert_eq!(
        peers_listed(root, &[MAIL]),
        lists,
        "the first is back at its path"
    );
}
