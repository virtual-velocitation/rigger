//! What `/api/state`, `/api/events`, `/api/graph` and `/api/instances` answer for one fixed record,
//! each whole (spec 307: the four answer as they did before the old page went). The record is a
//! project's run, its progress lines, its graph and the registry's entries, and the built binary's
//! dash is asked for them.

use crate::common;
use crate::console_page::dash_over;

use common::cli::{
    planted_graph, run_stream_identity, seed_run_events, temp_project, with_store_file,
};
use common::fixtures::{driver_entry, edge, node_with_attrs, plain};
use common::served::{header_value, http_probe, split_response};
use rigger::contextgraph::{Graph, TIER_EXTRACTED};
use rigger::progress::AgentProgress;
use rigger::registry::{self, Instance, StoreIdentity};
use rigger::worktree::SHA1_EMPTY_TREE;
use serde_json::{json, Value};

/// The run's records, the oldest first: a gate that fails and then passes, one unit integrated, one
/// that needs it, its first attempt failed, with an agent still at work, two decisions,
/// one replacing the other, and a finding.
const RECORDS: [(&str, &str); 12] = [
    (
        "RunStarted",
        r#"{"run":"r1","spec":"specs/x.md","base":"origin/main"}"#,
    ),
    (
        "UnitStarted",
        r#"{"id":"u1","spec_criterion":"the door opens"}"#,
    ),
    ("GateVerdict", r#"{"gate":"test","pass":false}"#),
    ("GateVerdict", r#"{"gate":"test","pass":true}"#),
    (
        "UnitStatus",
        r#"{"id":"u1","status":"reviewed","evidence":{"test":"the door opened"}}"#,
    ),
    ("UnitIntegrated", r#"{"id":"u1","commit":"abc123"}"#),
    (
        "UnitStarted",
        r#"{"id":"u2","spec_criterion":"the door shuts","needs":["u1"],"branch":"rigger/u/u2"}"#,
    ),
    (
        "UnitFailed",
        r#"{"id":"u2","attempts":1,"attempt":0,"cause":"gate","max_retries":3}"#,
    ),
    (
        "SpawnRequested",
        r#"{"id":"u2/implementer#1","unit":"u2","stage":"implement","prompt":"do it"}"#,
    ),
    (
        "DecisionMade",
        r#"{"id":"d1","summary":"one door","governs":["src/door.rs"]}"#,
    ),
    (
        "DecisionMade",
        r#"{"id":"d2","summary":"two doors: a summary long enough that the feed cuts it, since the feed shows one hundred and sixty characters of each record and this one runs past them","supersedes":"d1"}"#,
    ),
    (
        "ReviewFinding",
        r#"{"id":"f1","by":"adversary","summary":"the door sticks","unit":"u2","about":["src/door.rs"]}"#,
    ),
];

/// The graph the record left.
fn record_graph() -> Graph {
    Graph {
        nodes: vec![
            node_with_attrs("d1", "decision", &[("summary", "one door")]),
            node_with_attrs("d2", "decision", &[("summary", "two doors")]),
            node_with_attrs(
                "f1",
                "finding",
                &[
                    ("by", "adversary"),
                    ("summary", "the door sticks"),
                    ("unit", "u2"),
                ],
            ),
            plain("src/door.rs", "file"),
            node_with_attrs("src/door.rs::open", "code-entity", &[("name", "open")]),
        ],
        edges: vec![
            edge("d1", "src/door.rs", "GOVERNS", TIER_EXTRACTED),
            edge("d2", "d1", "SUPERSEDES", TIER_EXTRACTED),
            edge("f1", "src/door.rs", "ABOUT", TIER_EXTRACTED),
            edge(
                "src/door.rs",
                "src/door.rs::open",
                "CONTAINS",
                TIER_EXTRACTED,
            ),
        ],
    }
}

/// `answer` with each number the clock decides, which must be a whole number, put at 0.
fn without_the_clock(answer: &mut Value) {
    match answer {
        Value::Object(fields) => {
            for (key, value) in fields {
                if [
                    "generated_at",
                    "activity_age_s",
                    "milestone_age_s",
                    "age_secs",
                ]
                .contains(&key.as_str())
                {
                    assert!(value.is_u64(), "{key}: {value}");
                    *value = json!(0);
                } else {
                    without_the_clock(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(without_the_clock),
        _ => {}
    }
}

/// The records at `positions` as the feed shows them: each payload as recorded, cut after its
/// first 160 characters.
fn feed(positions: &[usize]) -> Vec<Value> {
    positions
        .iter()
        .map(|&position| {
            let (type_, data) = RECORDS[position - 1];
            let summary = match data.char_indices().nth(160) {
                Some((cut, _)) => format!("{}...", &data[..cut]),
                None => data.to_string(),
            };
            json!({"position": position, "type": type_, "summary": summary})
        })
        .collect()
}

/// The `/api/instances` row of `instance`, its age put at 0 by [`without_the_clock`].
fn row(instance: &Instance, open: bool) -> Value {
    let StoreIdentity::Local { path } = &instance.store else {
        panic!("a local entry")
    };
    json!({
        "id": instance.id(),
        "project": instance.project,
        "root": instance.root,
        "kind": "local",
        "store": path,
        "age_secs": 0,
        "open": open,
    })
}

/// A node of the spine with no line of its own.
fn spine(kind: &str, label: &str, status: &str, open: [bool; 2], children: Value) -> Value {
    let [auto_collapse, auto_expand] = open;
    json!({
        "kind": kind,
        "label": label,
        "status": status,
        "auto_collapse": auto_collapse,
        "auto_expand": auto_expand,
        "children": children,
    })
}

/// The whole `/api/state` body of the record. It has no `events` key, and no `release_ready`
/// one while the run is under way.
fn state_of_the_record() -> Value {
    const FOLDED: [bool; 2] = [true, false];
    const SHOWN: [bool; 2] = [false, false];
    const LIVE: [bool; 2] = [true, true];
    let driver = |status| json!([spine("driver", "driver", status, SHOWN, json!([]))]);
    let u1 = spine(
        "unit",
        "u1",
        "integrated",
        SHOWN,
        json!([
            spine("stage", "Gates", "passed", FOLDED, driver("passed")),
            spine(
                "stage",
                "Integrate",
                "integrated",
                FOLDED,
                driver("integrated")
            ),
        ]),
    );
    let mut agent = spine("agent", "attempt#1", "running", [false, true], json!([]));
    agent["doing"] = json!("reading the door");
    let role = spine("role", "implementer", "running", LIVE, json!([agent]));
    let stage = spine("stage", "Implement", "running", LIVE, json!([role]));
    let u2 = spine("unit", "u2", "reject-recurrence", LIVE, json!([stage]));
    json!({
        "generated_at": 0,
        "position": 12,
        "run": {
            "spec_defect": false,
            "deferred_gate_failed": false,
            "manual_review": [],
            "units": [
                {
                    "id": "u1",
                    "spec_criterion": "the door opens",
                    "status": "integrated",
                    "depends_on": [],
                    "attempts": 0,
                    "commit": "abc123",
                    "branch": "",
                    "evidence": {"test": "the door opened"},
                    "spec_defect_reason": "",
                    "waiting": "",
                },
                {
                    "id": "u2",
                    "spec_criterion": "the door shuts",
                    "status": "failed",
                    "depends_on": ["u1"],
                    "attempts": 1,
                    "commit": "",
                    "branch": "rigger/u/u2",
                    "evidence": {},
                    "spec_defect_reason": "",
                    "waiting": "",
                },
            ],
        },
        "metrics": {
            "units_started": 2,
            "first_pass_clean": 1,
            "first_pass_yield": 0.5,
            "units_escalated": 0,
            "escalation_rate": 0.0,
            "review_approve": 1,
            "review_reject": 1,
            "grep_fallbacks": 1,
            "gates": [{"gate": "test", "pass": 1, "fail": 1, "total": 2}],
        },
        "blockers": [{
            "subject": "u2",
            "kind": "reject-recurrence",
            "detail": "reject-recurrence #1/3 (gate)",
            "line": "u2: reject-recurrence #1/3 (gate)",
        }],
        "step": {
            "done": false,
            "wave": [{"id": "u2/implementer#1", "unit": "u2", "stage": "implement"}],
        },
        "activity": [{
            "id": "u2/implementer#1",
            "unit": "u2",
            "stage": "implement",
            "latest_activity": "reading the door",
            "activity_age_s": 0,
            "last_milestone": "UnitFailed",
            "milestone_age_s": 0,
        }],
        "graph": {
            "decisions": [
                {"id": "d1", "summary": "one door", "superseded": true},
                {"id": "d2", "summary": "two doors", "superseded": false},
            ],
            "findings": [
                {"id": "f1", "summary": "the door sticks", "by": "adversary", "unit": "u2"},
            ],
            "label": {"read": format!("describes {SHA1_EMPTY_TREE}")},
        },
        "tree": [
            spine("spec", "spec 1", "integrated", FOLDED, json!([u1])),
            spine("spec", "spec 2", "running", LIVE, json!([u2])),
        ],
    })
}

/// The whole `/api/graph?seed=d1` body of the record.
fn neighborhood_of_d1() -> Value {
    let edge = |from: &str, rel: &str, to: &str| json!({"from": from, "rel": rel, "to": to, "tier": "extracted"});
    let node = |id: &str, kind: &str, label: &str, degree: u32| json!({"id": id, "kind": kind, "label": label, "degree": degree, "god": false});
    let governs = edge("d1", "GOVERNS", "src/door.rs");
    let supersedes = edge("d2", "SUPERSEDES", "d1");
    let sources = [&governs, &supersedes].map(|edge| {
        let mut source = edge.clone();
        source["source"] = json!(0);
        source
    });
    json!({
        "seed": "d1",
        "depth": 2,
        "nodes": [
            node("d1", "decision", "one door", 2),
            node("d2", "decision", "two doors", 1),
            node("f1", "finding", "the door sticks", 1),
            node("src/door.rs", "file", "src/door.rs", 3),
            node("src/door.rs::open", "code-entity", "open", 1),
        ],
        "edges": [
            governs,
            supersedes,
            edge("f1", "ABOUT", "src/door.rs"),
            edge("src/door.rs", "CONTAINS", "src/door.rs::open"),
        ],
        "explain": {"node": "d1", "sources": sources},
        "memory": {"concepts": [], "decisions": [], "findings": []},
    })
}

/// THE FOUR ANSWERS OF ONE RECORD, each status, type and body whole: no key gained or lost and no
/// value changed, so `/api/state` carries no `events` key. `/api/events` is asked from the start,
/// from inside the record, from its end and from no position, and `/api/graph` as its overview and
/// from one seed.
#[test]
fn each_api_answer_of_a_fixed_record_is_what_it_was() {
    let base = temp_project();
    let root = base.path().canonicalize().unwrap();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(&root, &RECORDS);
    with_store_file(&root, "progress.db", |store| {
        for activity in ["grep-fallback: who opens it", "reading the door"] {
            let report = AgentProgress {
                id: "u2/implementer#1".to_string(),
                activity: activity.to_string(),
                revision: None,
            };
            rigger::progress_store::append_stamped(store, "r1", &report, "a line").unwrap();
        }
    });
    drop(planted_graph(&root, &record_graph()));
    let registry_dir = registry::instances_dir(state.path());
    let project = run_stream_identity(&root);
    let open = driver_entry(&project, root.to_str().unwrap(), registry::now_ms());
    let other = driver_entry("zz", "/nowhere/zz", registry::now_ms());
    for instance in [&open, &other] {
        registry::write(&registry_dir, instance).unwrap();
    }

    let (_dash, served) = dash_over(&root, state.path());
    for (target, expected) in [
        ("/api/state", state_of_the_record()),
        (
            "/api/events",
            json!({"events": feed(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])}),
        ),
        ("/api/events?since=10", json!({"events": feed(&[11, 12])})),
        ("/api/events?since=12", json!({"events": []})),
        (
            "/api/events?since=x",
            json!({"events": feed(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])}),
        ),
        (
            "/api/graph",
            json!({
                "clusters": [{"count": 1, "key": "src/door.rs", "kind": "code-entity"}],
                "edges": [],
                "total": 5,
            }),
        ),
        ("/api/graph?seed=d1", neighborhood_of_d1()),
        (
            "/api/instances",
            json!({"instances": [row(&open, true), row(&other, false)]}),
        ),
    ] {
        let raw = http_probe(&served, target).expect("the dash answers");
        let (headers, body) = split_response(raw.as_bytes());
        let status = headers.lines().next();
        let said = header_value(headers, "Content-Type");
        assert_eq!(
            (status, said),
            (Some("HTTP/1.1 200 OK"), Some("application/json")),
            "{target}"
        );
        let mut answer: Value = serde_json::from_slice(body).unwrap();
        without_the_clock(&mut answer);
        assert_eq!(answer, expected, "{target}");
    }
}
