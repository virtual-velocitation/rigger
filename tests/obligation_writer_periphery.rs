//! Periphery for who writes the ledger of what is owed (specs 138 and 250): `rigger emit` by the agents of two
//! runs, each with the environment its run hands it, and by the operator at a terminal, driven through the
//! built binary over a temp project's store.
//!
//! OWNED HERE: the writer rule as `rigger emit` meets it, whose run, piece and role a record is of included:
//! which obligation an agent opens, states again and closes, what it is refused, the log left untouched by a
//! refused emit, and what `rigger owed` prints of each; and what both peer surfaces list of an agent's
//! obligation while it is open and once it is closed.
//!
//! NOT OWNED HERE: the emit core's own table over an in-memory store and its one read of the run
//! (`rigger-servers`'s `mcpserver.rs` tests; a read count is not observable through the binary), the shape
//! refusals of a malformed `owed` (`obligation_emit_periphery`), the open fold itself (`rigger-domain`'s
//! `obligations.rs` tests), and each way an agent's record stays in force or stops (`sidecar_periphery`).

use crate::common;

use std::path::Path;
use std::time::Duration;

use common::cli::{
    handed, read_run_events, run_rigger_envs, run_rigger_ok, start_run, temp_store_project,
};
use common::fixtures::obligation;
use common::mcp::{peer_listing, peer_surfaces};
use rigger::obligations::{line, Obligation};
use rigger::sidecar::{Label, RankedPeer};
use rigger::spawn::META_SPAWN;
use rigger_domain::prompt_surface::{
    fill, OBLIGATION_REFUSED_ACCOUNT, OBLIGATION_REFUSED_CLOSED, OBLIGATION_REFUSED_SPAWN,
    OBLIGATION_REFUSED_UNSTATED,
};
use serde_json::{json, Value};

/// Who emits: an agent, by its run and its spawn, or the operator at a terminal.
type By = Option<(&'static str, &'static str)>;

const OPERATOR: By = None;
/// The agent whose obligations these are, and a later attempt of its role and piece.
const FINDER: By = Some(("r1", "u1/implementer#0"));
const LATER: By = Some(("r1", "u1/implementer#1"));
/// Another role of its piece, another piece's agent of its role, and its role and piece in another run.
const OTHER_ROLE: By = Some(("r1", "u1/lens:sdet#0"));
const OTHER_PIECE: By = Some(("r1", "u2/implementer#0"));
const OTHER_RUN: By = Some(("r2", "u1/implementer#0"));

/// `rigger emit <typ> <data>` in `root` by `by`: what it prints on stderr where it is refused, the log then
/// as it was; else it has appended `data` alone, stamped by that agent or by none.
fn emits(root: &Path, by: By, typ: &str, data: &Value) -> Result<(), String> {
    let before = read_run_events(root).len();
    let envs = by.map_or_else(Vec::new, |(run, spawn)| {
        handed([run, "/work/a", "host", "me"], spawn)
    });
    let (out, err, ok) = run_rigger_envs(root, &["emit", typ, &data.to_string()], &envs);
    let appended: Vec<_> = (read_run_events(root).into_iter().skip(before))
        .map(|event| {
            let spawn = event.meta.get(META_SPAWN).cloned();
            (event.type_.clone(), event.decode::<Value>(), spawn)
        })
        .collect();
    if !ok {
        assert_eq!((&*out, appended), ("", vec![]), "a refused emit: {data}");
        return Err(err);
    }
    let spawn = by.map(|(_, spawn)| spawn.to_string());
    let landed = (typ.to_string(), Some(data.clone()), spawn);
    assert_eq!(appended, [landed], "stderr: {err}");
    Ok(())
}

/// The lines `rigger owed` prints of the open obligations in `root`, each without its age.
fn owed(root: &Path) -> Vec<String> {
    let printed = run_rigger_ok(root, &["owed"]);
    let mut lines: Vec<&str> = printed.lines().collect();
    lines.pop().expect("the age bound's line");
    lines.retain(|line| *line != rigger::prompt_surface::NOTHING_OWED);
    let unaged = lines.iter().map(|line| line.split_once("s ").unwrap().1);
    unaged.map(str::to_string).collect()
}

/// How `rigger owed` prints the obligation the decision `data` states, without its age.
fn stands(data: &Value) -> String {
    let said = |key: &str| data[key].as_str().unwrap().to_string();
    let obligation = Obligation {
        id: said("id"),
        summary: said("summary"),
        owed: serde_json::from_value(data["owed"].clone()).unwrap(),
        age: Duration::ZERO,
    };
    line(&obligation, None).split_once("s ").unwrap().1.into()
}

/// The obligation `id` of `words`, for a reason longer than any line of a peers reply, which names `words` at
/// its end.
fn owing(id: &str, words: &str) -> Value {
    let mut data = obligation(id, words);
    data["governs"] = json!(["src/rates.rs"]);
    data["owed"] = json!({
        "owner": "orchestrator",
        "reason": format!("{} {words}", "why ".repeat(200)),
        "closes": format!("{id} is mended"),
    });
    data
}

/// The decision `id`, which names `closes` in `supersedes`.
fn closing(id: &str, closes: &str) -> Value {
    json!({"id": id, "summary": "mended", "supersedes": closes})
}

/// What an emit comes to: what is open then, where it lands, or the product's refusal of it and the key that
/// names.
type Outcome = Result<Vec<Value>, (&'static str, &'static str)>;
type Row = (By, &'static str, Value, Outcome);

/// AN AGENT OPENS AN OBLIGATION AND CLOSES NONE BUT ITS OWN (spec 250): one it records is printed by `rigger
/// owed` with its owner, its whole reason and what closes it, in its run and once a later one has started. It
/// is its own for each attempt of its role and piece in that run until the operator restates it, and nobody
/// else's. None opens a closed one again, and none records anything else under its own open one's id or an
/// obligation with its account. The operator closes any.
#[test]
fn an_agent_of_a_run_opens_an_obligation_and_closes_none_but_its_own() {
    const DECISION: &str = "DecisionMade";
    let refused = |by, typ, data, text, field| -> Row { (by, typ, data, Err((text, field))) };
    // `by` neither states `id` again nor closes it.
    let is_not_its = |by, id: &str| -> [Row; 2] {
        let spawn = OBLIGATION_REFUSED_SPAWN;
        [
            refused(by, DECISION, owing(id, "mine now"), spawn, "id"),
            refused(by, DECISION, closing("x", id), spawn, "supersedes"),
        ]
    };
    let stays_closed = |by, id: &str| -> Row {
        let back = owing(id, "back");
        refused(by, DECISION, back, OBLIGATION_REFUSED_CLOSED, "owed")
    };
    let of_its_own = |typ, data| refused(FINDER, typ, data, OBLIGATION_REFUSED_UNSTATED, "id");
    let words = json!({"id": "f-1", "summary": "s", "about": ["src/rates.rs"]});
    let mut account = owing("account-u1", "what it does");
    account["account"] = json!({"of": "piece", "unit": "u1", "not_done": "", "files": []});

    let (found, again) = (owing("f-1", "the rate is wrong"), owing("f-1", "both are"));
    let (early, theirs) = (owing("f-0", "early"), owing("g-1", "the mail is late"));
    let mut restated = owing("g-1", "the mail is late at night");
    restated["owed"]["owner"] = json!("lead");
    let last = owing("h-1", "the table is empty");
    let opens = |by, data: &Value, open: &[&Value]| -> Row {
        let open = open.iter().map(|data| (*data).clone()).collect();
        (by, DECISION, data.clone(), Ok(open))
    };

    let in_its_run = [
        vec![
            opens(FINDER, &found, &[&found]),
            of_its_own("LessonLearned", words.clone()),
            of_its_own("ReviewFinding", words.clone()),
            of_its_own(DECISION, json!({"id": "f-1", "summary": "mended"})),
            refused(
                FINDER,
                DECISION,
                account,
                OBLIGATION_REFUSED_ACCOUNT,
                "owed",
            ),
            opens(FINDER, &early, &[&found, &early]),
            opens(LATER, &closing("f-0-done", "f-0"), &[&found]),
            stays_closed(FINDER, "f-0"),
            stays_closed(OTHER_ROLE, "f-0"),
            stays_closed(OTHER_PIECE, "f-0"),
            opens(FINDER, &theirs, &[&found, &theirs]),
            opens(OPERATOR, &restated, &[&found, &restated]),
        ],
        [(OTHER_ROLE, "f-1"), (OTHER_PIECE, "f-1")]
            .into_iter()
            .chain([FINDER, LATER, OTHER_ROLE, OTHER_PIECE].map(|by| (by, "g-1")))
            .flat_map(|(by, id)| is_not_its(by, id))
            .collect(),
    ]
    .concat();
    let once_another_started = [
        vec![stays_closed(OTHER_RUN, "f-0")],
        is_not_its(OTHER_RUN, "f-1").into(),
        is_not_its(OTHER_RUN, "g-1").into(),
        vec![
            opens(LATER, &again, &[&again, &restated]),
            opens(LATER, &closing("f-1-done", "f-1"), &[&restated]),
            stays_closed(FINDER, "f-1"),
            stays_closed(OTHER_RUN, "f-1"),
            opens(OPERATOR, &closing("g-1-done", "g-1"), &[]),
            stays_closed(FINDER, "g-1"),
            opens(OTHER_RUN, &last, &[&last]),
            opens(OPERATOR, &closing("h-1-done", "h-1"), &[]),
        ],
    ]
    .concat();

    let dir = temp_store_project();
    let root = dir.path();
    let mut open: Vec<String> = Vec::new();
    for (run, rows) in [("r1", in_its_run), ("r2", once_another_started)] {
        start_run(root, run, "");
        assert_eq!(owed(root), open, "as {run} starts");
        for (by, typ, data, outcome) in rows {
            let case = format!("{by:?} {typ} {} over {}", data["id"], data["supersedes"]);
            let told = outcome.as_ref().map(drop).map_err(|(text, field)| {
                let id = data["id"].as_str().unwrap();
                let why = fill(text, &[("type", typ), ("id", id), ("field", field)]);
                format!("rigger: rigger_emit: {why}\n")
            });
            assert_eq!(emits(root, by, typ, &data), told, "{case}");
            if let Ok(now_open) = outcome {
                open = now_open.iter().map(stands).collect();
                assert_eq!(owed(root), open, "{case}");
            }
        }
    }
}

/// WHAT AN AGENT SAYS IS OWED IS LISTED AMONG ITS PEERS (spec 250): `rigger peers` and `rigger_peers` list, for
/// a file it governs, the agent's record, in force and said to be owed while the obligation is open, the same
/// once the operator has restated it, in the agent's words; and superseded and not said to be owed once it is
/// closed, by a new obligation of the operator's as by any decision. No obligation the operator opened is
/// listed, that new one among them.
#[test]
fn what_an_agent_says_is_owed_is_listed_among_its_peers() {
    let dir = temp_store_project();
    let root = dir.path();
    start_run(root, "r1", "");
    let peer = |id: &str, summary: &str, label: Label, owed: bool| {
        rigger::mcpserver::peer_line(&RankedPeer {
            noun: "decision",
            id: id.to_string(),
            by: String::new(),
            summary: summary.to_string(),
            label,
            owed,
        })
    };
    let owed = |id: &str, words: &str| peer(id, words, Label::Live, true);
    let superseded = |id: &str, words: &str, by: &str| {
        let label = Label::Historical(format!("superseded by {by}"));
        peer(id, words, label, false)
    };
    let mut replaced = owing("o-2", "the whole table is");
    replaced["supersedes"] = json!("f-2");
    // (the case, who records what, what is listed then)
    let rows = [
        (
            "the operator's own",
            OPERATOR,
            owing("o-1", "the operator's"),
            vec![],
        ),
        (
            "an agent's",
            FINDER,
            owing("f-1", "the rate is wrong"),
            vec![owed("f-1", "the rate is wrong")],
        ),
        (
            "restated by the operator",
            OPERATOR,
            owing("f-1", "mend the rate"),
            vec![owed("f-1", "the rate is wrong")],
        ),
        (
            "closed",
            OPERATOR,
            closing("f-1-done", "f-1"),
            vec![superseded("f-1", "the rate is wrong", "f-1-done")],
        ),
        (
            "another agent's",
            OTHER_PIECE,
            owing("f-2", "a row is missing"),
            vec![
                owed("f-2", "a row is missing"),
                superseded("f-1", "the rate is wrong", "f-1-done"),
            ],
        ),
        (
            "superseded by a new one of the operator's",
            OPERATOR,
            replaced,
            vec![
                superseded("f-2", "a row is missing", "o-2"),
                superseded("f-1", "the rate is wrong", "f-1-done"),
            ],
        ),
    ];
    for (case, by, data, listed) in rows {
        assert_eq!(emits(root, by, "DecisionMade", &data), Ok(()), "{case}");
        let listed: Vec<&str> = listed.iter().map(String::as_str).collect();
        let printed = peer_surfaces(root, &["src/rates.rs"]);
        assert_eq!(printed, peer_listing(&listed), "{case}");
    }
}
