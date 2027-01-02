//! Periphery (integration) test for the ready-to-release handoff on the dash wire
//! (spec 38, criterion 3): the `release_ready` DTO must cross the REAL `/api/state` HTTP
//! socket, from the SAME authority (`ledger::RunState::release_ready`) `rigger status`
//! prints, present ONLY on a done run and OMITTED entirely otherwise.
//!
//! This runs OUTSIDE the crate over the library's public `serve_on` entrypoint, so it guards
//! the boundary the inside-out `dash.rs` unit test is structurally blind to. That unit test
//! drives `build_state` / `state_json` IN-PROCESS and greps the emitted JSON string; it
//! never crosses the `serve_on` -> `handle_conn` -> `build_state` socket path that reads the
//! run branch and carries it beside the base, and it never proves the
//! `#[serde(skip_serializing_if = "Option::is_none")]` omission survives the wire. This file
//! adds exactly that layer, over the same public surface on BOTH the default and the
//! `--no-default-features` lane (none of it is feature-gated).
//!
//! Spec 168's run branch is read for `/api/state` alone, once a request, at the root and over the
//! run events its provider answered; that the binary reads it as the run's item is `tests/cli.rs`'s.

use crate::common;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use common::served::{body_of, connect_with_retry};
use rigger::contextgraph::Graph;
use rigger::dash::{self, DashInputs};
use rigger::eventstore::Event;
use rigger::ledger::{self, HandOver};
use serde_json::Value;

/// One event of `type_` with a JSON body, positioned the way the store would stamp it so a
/// position-ordered fold sees a realistic monotonic stream.
fn positioned(pairs: &[(&str, &str)]) -> Vec<Event> {
    pairs
        .iter()
        .enumerate()
        .map(|(i, (ty, json))| {
            let mut e = Event::new(*ty, json.as_bytes().to_vec());
            e.position = (i + 1) as u64;
            e
        })
        .collect()
}

/// Serve the seeded run over a real loopback socket, its run branch `rigger-run`, drive one
/// `GET /api/state`, and return the parsed JSON body - the exact path the operator's browser hits.
fn served_state(events: Vec<Event>) -> Value {
    let provider = move |_instance: Option<&str>| -> Result<DashInputs, String> {
        Ok((
            events.clone(),
            Vec::new(),
            HashMap::new(),
            dash::Questions::none(),
            None,
        ))
    };
    let body = served_body("/api/state", provider, |_, _| "rigger-run".to_string());
    serde_json::from_str(&body).expect("the /api/state body parses as JSON")
}

/// The body `GET target` is answered with, `200`, over a real loopback socket by a dash reading its
/// run inputs from `provider` and its run branch from `run_branch`.
fn served_body<F, B>(target: &str, provider: F, run_branch: B) -> String
where
    F: Fn(Option<&str>) -> Result<DashInputs, String> + Send + Sync + 'static,
    B: Fn(Option<&str>, &[Event]) -> String + Send + 'static,
{
    // A free loopback port this harness OWNS from `bind` through `serve_on`: the listener is handed
    // to the server, never dropped and re-bound. Releasing it first would leave the port free for
    // the whole handoff window, so a sibling test's `bind(0)` in this same binary could be handed
    // it; one `serve` then wins the re-bind and the loser's client CONNECTS SUCCESSFULLY to it and
    // reads the OTHER test's fixture - a content failure no connect-error retry can see.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    // The lazy `/api/graph` provider (spec 45, criterion 1): no test here reads what it draws, so an
    // empty graph serves.
    let graph_provider =
        |_instance: Option<&str>, _tests: rigger::code_view::Tests, _: f64| Graph::default();
    let calls_provider =
        |_: Option<&str>,
         _: &[String],
         _: rigger::contextgraph::Direction,
         _: i64,
         _: &str,
         _tests: rigger::code_view::Tests| { rigger::contextgraph::CallGraph::default() };
    let instances_provider = Vec::new;
    // A detached server thread: `serve_on` loops until the process ends; we drive one request.
    // `base` is the one `cmd_dash` threads from `resolve_run_base` with nothing configured.
    std::thread::spawn(move || {
        let _ = dash::serve_on(
            listener,
            provider,
            common::served::no_state_graph,
            common::served::unmerged,
            graph_provider,
            calls_provider,
            instances_provider,
            common::served::runs_unread,
            common::served::owed_unread,
            common::served::run_unread,
            common::served::workflow_unread,
            common::served::words_unread,
            common::served::part_unread,
            common::served::memory_unread,
            common::served::places_unread,
            common::served::room_unread,
            common::served::messages_unread,
            common::served::matters_unread,
            common::served::record_unread,
            3,
            run_branch,
            "origin/main",
            common::served::PROJECT,
        );
    });

    let mut client = connect_with_retry(addr);
    client
        .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
        .unwrap();
    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    assert!(
        resp.starts_with("HTTP/1.1 200 OK"),
        "GET {target} returns 200:\n{resp}"
    );
    body_of(&resp).to_string()
}

/// Spec 38, criterion 3: the ready-to-release handoff crosses the real `/api/state` socket
/// on a DONE run - naming the run branch, the release-target base (with `origin/` stripped),
/// the integrated-unit count, and the exact PR command - so the dash and `rigger status`
/// surface the SAME handoff from the SAME authority.
///
/// Spec 82, criterion 1: the PR command is the two-command unique-head flow, with the head
/// derived from the seeded `RunStarted`'s spec stem and run-short-id - proving that
/// derivation crosses the REAL socket, not just the in-process `build_state` unit test.
#[test]
fn release_ready_crosses_the_api_state_socket_on_a_done_run() {
    let done = positioned(&[
        (
            "RunStarted",
            r#"{"run":"7ad52031-01f1-4d37-aa19-ad48090f84a5","spec":"specs/82-unique-pr-heads.md"}"#,
        ),
        ("UnitStarted", r#"{"id":"u1"}"#),
        ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
    ]);
    let v = served_state(done);
    let rr = &v["release_ready"];
    assert!(
        rr.is_object(),
        "a done run ships the release_ready DTO over the wire; got:\n{v}"
    );
    assert_eq!(rr["run_branch"], "rigger-run");
    assert_eq!(
        rr["base"], "main",
        "the base crosses the wire with `origin/` stripped to the release-target branch"
    );
    assert_eq!(rr["integrated_units"], 1);
    let head = "pr/82-unique-pr-heads-7ad52031-01f";
    assert_eq!(
        rr["pr_command"],
        format!("git push origin rigger-run:{head}\ngh pr create --base main --head {head}")
    );
}

/// THE DASHBOARD NAMES THE ITEM (spec 168): `/api/state` reads the run branch once, at the root and
/// over the run events its provider answered for the instance the request selects, and names the
/// answer in the handoff; no other route reads it.
#[test]
fn the_state_alone_reads_the_run_branch_once_at_the_root_its_provider_answered() {
    let done = |run: &str| {
        let started = format!(r#"{{"run":"{run}","spec":"specs/x.md"}}"#);
        positioned(&[
            ("RunStarted", &started),
            ("UnitStarted", r#"{"id":"u1"}"#),
            ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
        ])
    };
    let (own, attached) = (done("own"), done("attached"));
    // (the request, the root and the run the branch is read at with that run's id, None when it is
    // not read)
    let rows = [
        ("/api/state", Some(("/r", &own, "own"))),
        ("/api/state?instance=a", Some(("/a", &attached, "attached"))),
        ("/api/console/snapshot", None),
        ("/api/events", None),
        ("/api/instances", None),
        ("/api/graph", None),
        ("/api/graph?seed=u1", None),
        ("/", None),
    ];
    for (target, read) in rows {
        let (own, attached) = (own.clone(), attached.clone());
        let provider = move |instance: Option<&str>| -> Result<DashInputs, String> {
            let (events, root) = match instance {
                None => (&own, "/r"),
                Some("a") => (&attached, "/a"),
                Some(other) => return Err(format!("no instance {other}")),
            };
            Ok((
                events.clone(),
                Vec::new(),
                HashMap::new(),
                dash::Questions::none(),
                Some(root.to_string()),
            ))
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&calls);
        let body = served_body(target, provider, move |root, events| {
            let call = (root.map(str::to_string), events.to_vec());
            recorded.lock().unwrap().push(call);
            "rigger/item/x".to_string()
        });

        let expected: Vec<_> = (read.iter())
            .map(|(root, events, _)| (Some(root.to_string()), events.to_vec()))
            .collect();
        assert_eq!(*calls.lock().unwrap(), expected, "{target}: the reads");
        if let Some((_, _, run)) = read {
            let state: Value = serde_json::from_str(&body).unwrap();
            let ready = &state["release_ready"];
            let pushed = format!(
                "git push origin rigger/item/x:pr/x-{run}\n\
                 gh pr create --base main --head pr/x-{run}"
            );
            assert_eq!(
                (&ready["run_branch"], &ready["pr_command"]),
                (&Value::from("rigger/item/x"), &Value::from(pushed)),
                "{target}: the handoff"
            );
        }
    }
}

/// The `Option::is_none` skip contract survives the socket: an unfinished run ships NO
/// `release_ready` key at all (absent, not null), so an unfinished run surfaces no
/// release-ready signal on the dash wire either.
#[test]
fn release_ready_is_absent_from_the_wire_for_an_unfinished_run() {
    // A still-un-integrated unit.
    let running = positioned(&[
        ("UnitStarted", r#"{"id":"u1"}"#),
        ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
        ("UnitStarted", r#"{"id":"u2"}"#),
    ]);
    let v = served_state(running);
    assert!(
        v.get("release_ready").is_none(),
        "an unfinished run omits release_ready from the wire entirely; got:\n{v}"
    );

    // Every unit integrated, but a failed deferred phase-boundary gate: not releasable, so
    // the handoff is still absent from the wire.
    let deferred_failed = positioned(&[
        ("UnitStarted", r#"{"id":"u1"}"#),
        ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
        ("DeferredGateFailed", r#"{"gate":"itest"}"#),
    ]);
    let v = served_state(deferred_failed);
    assert!(
        v.get("release_ready").is_none(),
        "a failed deferred gate keeps release_ready off the wire; got:\n{v}"
    );
}

/// A run whose recorded DAG still owes a unit not yet started ships no
/// `release_ready` over the wire, though every unit it has started has landed; once the owed
/// unit lands too the handoff crosses with both units counted.
#[test]
fn release_ready_waits_for_every_unit_the_recorded_dag_owes() {
    let half: &[(&str, &str)] = &[
        ("RunStarted", r#"{"run":"r1"}"#),
        ("DagRecorded", r#"{"units":["u1","u2"]}"#),
        ("UnitStarted", r#"{"id":"u1"}"#),
        ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
    ];
    let rest: &[(&str, &str)] = &[
        ("UnitStarted", r#"{"id":"u2"}"#),
        ("UnitIntegrated", r#"{"id":"u2","commit":"def"}"#),
    ];
    // (case, the events, the integrated count the wire carries, None when it carries none)
    let rows = [
        ("an owed unit not yet started", half.to_vec(), None),
        ("every owed unit landed", [half, rest].concat(), Some(2)),
    ];
    for (case, events, integrated) in rows {
        let v = served_state(positioned(&events));
        assert_eq!(
            v.get("release_ready")
                .map(|rr| rr["integrated_units"].as_u64()),
            integrated.map(Some),
            "{case}: the release_ready the wire carries; got:\n{v}"
        );
    }
}

/// The integrated-unit COUNT crosses the wire correctly for a run that integrated MORE THAN
/// ONE unit (spec 38, criterion 3): the served `release_ready.integrated_units` is the value
/// the dash's client-side render pluralizes, and every other release-ready test seeds exactly
/// ONE integrated unit - so a count-of-two never crosses the socket and a miscount would ship
/// green. This seeds two integrated units and asserts the wire carries `integrated_units: 2`,
/// with the run branch and PR command intact, so the dash pluralizes off a truthful count.
#[test]
fn release_ready_carries_a_multi_unit_count_across_the_wire() {
    let done_two = positioned(&[
        ("RunStarted", r#"{"run":"r1"}"#),
        ("UnitStarted", r#"{"id":"u1"}"#),
        ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
        ("UnitStarted", r#"{"id":"u2"}"#),
        ("UnitIntegrated", r#"{"id":"u2","commit":"def"}"#),
    ]);
    let v = served_state(done_two);
    let rr = &v["release_ready"];
    assert!(
        rr.is_object(),
        "a done two-unit run ships the release_ready DTO over the wire; got:\n{v}"
    );
    assert_eq!(
        rr["integrated_units"], 2,
        "the plural integrated-unit count crosses the wire truthfully (the value the dash \
         pluralizes off); got:\n{v}"
    );
    assert_eq!(rr["run_branch"], "rigger-run");
    // Spec 82, criterion 1: no spec was seeded, so the head degrades to the run-short-id
    // alone (`pr/r1`) - the derivation itself is proven end-to-end by the sibling test above.
    assert_eq!(
        rr["pr_command"],
        "git push origin rigger-run:pr/r1\ngh pr create --base main --head pr/r1"
    );
}

/// THE LINES `rigger status` PRINTS cross the socket beside the handoff (spec 323): those
/// [`ledger::ReleaseReady::lines`] gives of the run the handoff is of, and none of a run with no handoff.
#[test]
fn the_state_carries_the_lines_rigger_status_prints_of_the_handoff() {
    let done: &[(&str, &str)] = &[
        ("RunStarted", r#"{"run":"r1","spec":"specs/x.md"}"#),
        ("UnitStarted", r#"{"id":"u1"}"#),
        ("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#),
    ];
    let events = positioned(done);
    let printed = ledger::project(&events)
        .unwrap()
        .release_ready(
            "rigger-run",
            "origin/main",
            || Some(HandOver::PullRequest),
            || None,
        )
        .expect("the run is done")
        .lines();
    // (case, the events, the lines the wire carries)
    let rows = [
        ("done", events, Some(Value::from(printed))),
        ("unfinished", positioned(&done[..2]), None),
    ];
    for (case, events, lines) in rows {
        let v = served_state(events);
        assert_eq!(v.get("release_lines"), lines.as_ref(), "{case}: {v}");
    }
}
