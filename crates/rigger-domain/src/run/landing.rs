//! Where a run's work landed (spec 218): the first time rigger finds the whole of a done run's work on
//! its base it records so, as a `DecisionMade` whose `landed` names the run, the base, the base's
//! commit then and the commit that brought each piece ([`entry`]); the record's own time is when it was
//! found, and no event type is added. An orchestrator may record one by hand, where git cannot show it,
//! and a run's agents may not: this module declares the record's shape and the emit guard's step that
//! refuses any other ([`refuse_emit`]), the runs rigger is still to look for ([`read_awaited`]) and the
//! one read of a run's landing ([`of`]), which the terminal and the console both use. What git shows of a
//! run's work is the caller's to ask ([`Shown`]). It is pure and compiles in the `core` lane.

use std::collections::BTreeSet;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::accounts::is_from_before;
use super::live::{is_done, started_run};
use super::stamp::{made_by_rigger, marked_as, orchestrator_of, riggers_own};
use super::{current_run_base, current_run_id, read_decisions, TYPE_RUN_STARTED};
use crate::contextgraph::{object_of, TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
use crate::eventstore::{Error, Event, EventStore, TypeSelection};
use crate::ledger::{
    self, TYPE_DAG_RECORDED, TYPE_DEFERRED_GATE_FAILED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED,
    TYPE_UNIT_INTEGRATED, TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::prompt_surface::{
    debug_escaped, fill, LANDING_NEAR_RUNS, LANDING_REFUSED_AGENT, LANDING_REFUSED_RUN,
    LANDING_REFUSED_SHAPE, QUESTION_NO_NAME,
};
use crate::questions::{carried, payload, stamp};
use crate::run::graph_node_id;

/// The key a `DecisionMade` that is a landing carries it under.
const LANDED_KEY: &str = "landed";

/// The types whose records say whether a run is done ([`is_done`]), with the starts: what a look for the
/// landings of many runs reads of them.
pub const DONE_TYPES: [&str; 10] = [
    TYPE_RUN_STARTED,
    TYPE_UNIT_STARTED,
    TYPE_UNIT_STATUS,
    TYPE_UNIT_FAILED,
    TYPE_UNIT_ESCALATED,
    TYPE_UNIT_RESUMED,
    TYPE_UNIT_INTEGRATED,
    TYPE_DEFERRED_GATE_FAILED,
    TYPE_GATE_VERDICT,
    TYPE_DAG_RECORDED,
];

/// The `landed` a `DecisionMade` carries: the run whose whole work was found, the base it was found on,
/// that base's commit then, and the commit that brought each of the run's pieces (spec 221). Unknown keys
/// are admitted and ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Landed {
    pub run: String,
    pub base: String,
    pub commit: String,
    /// In the order the pieces landed in their run. A piece it does not name is one git is to be asked
    /// of: a landing recorded by hand or by an older rigger may name none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<Brought>,
}

/// The commit of the base that brought the work of one piece of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brought {
    pub unit: String,
    pub commit: String,
}

/// A landing on record: what it says, when it was recorded, and by whom where that was not rigger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub landed: Landed,
    pub at: SystemTime,
    pub by: Option<String>,
}

/// What git shows, in one clone, of the whole work of a done run on its base. A time is when that
/// clone's base was last brought up to date, none where it is not known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// It is there, the base being at this commit.
    There(String),
    /// The run left nothing to land.
    Nothing,
    NotThere(Option<SystemTime>),
    CannotTell(Option<SystemTime>),
}

/// Where a run's work landed, as a person reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Landing {
    /// The run is from before landings were recorded.
    NotRecorded,
    /// The run is not done, or none has started.
    NotDone,
    Found(Found),
    /// None is on record of a done run, and this is what git shows.
    Shown(Shown),
}

/// The one read of `event` as a landing: `None` for one that carries no `landed`, or a `null` one, and
/// the emit guard's refusal for one that is malformed or that a run's agent made.
fn read(event: &Event) -> Result<Option<Landed>, String> {
    let Some(payload) = payload(event) else {
        return Ok(None);
    };
    let Some(landed) = carried(&payload, LANDED_KEY) else {
        return Ok(None);
    };
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    if stamp(event).is_some() {
        return Err(fill(LANDING_REFUSED_AGENT, &[("id", &id)]));
    }
    let refused = |why: String| fill(LANDING_REFUSED_SHAPE, &[("id", &id), ("why", &why)]);
    let landed: Landed = object_of(landed.clone()).map_err(refused)?;
    let mut parts = vec![
        ("its run", &landed.run),
        ("its base", &landed.base),
        ("its commit", &landed.commit),
    ];
    for Brought { unit, commit } in &landed.pieces {
        parts.push(("the unit of one of its pieces", unit));
        parts.push(("the commit of one of its pieces", commit));
    }
    match parts.iter().find(|(_, said)| said.trim().is_empty()) {
        Some((part, _)) => Err(refused(format!("{part} is blank"))),
        None => Ok(Some(landed)),
    }
}

/// The landing `event` is, if any.
fn told(event: &Event) -> Option<Landed> {
    read(event).ok().flatten()
}

/// Whether `event` is a landing, which rules nothing.
pub fn is_a_landing(event: &Event) -> bool {
    told(event).is_some()
}

/// The emit guard's landing step: it refuses a `DecisionMade` whose `landed` is malformed or a run's
/// agent's ([`read`]), or names no run whose landing is ever read: one that is not on record by that
/// whole id, or is from before landings were recorded. `starts` answers every run's start and is asked
/// for a landing alone.
pub fn refuse_emit(
    event: &Event,
    starts: impl FnOnce() -> Result<Vec<Event>, String>,
) -> Result<(), String> {
    let Some(Landed { run, .. }) = read(event)? else {
        return Ok(());
    };
    let starts = starts()?;
    let keeps = starts.iter().filter(|start| !is_a_start_from_before(start));
    let ids: Vec<String> = keeps.filter_map(started_run).collect();
    if ids.contains(&run) {
        return Ok(());
    }
    let near: Vec<&str> = (ids.iter().map(String::as_str))
        .filter(|id| id.starts_with(&run))
        .collect();
    let near = match near.is_empty() {
        true => String::new(),
        false => fill(LANDING_NEAR_RUNS, &[("runs", &near.join(" or "))]),
    };
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    let slots = [("id", &*id), ("run", &debug_escaped(&run)), ("near", &near)];
    Err(fill(LANDING_REFUSED_RUN, &slots))
}

/// Whether the run `start` starts is from before landings were recorded, which is from before accounts
/// were ([`is_from_before`]).
fn is_a_start_from_before(start: &Event) -> bool {
    is_from_before(std::slice::from_ref(start))
}

/// Rigger's record that it found `landed`, of the run `start` starts and so stamped as that run's.
pub fn entry(start: &Event, landed: &Landed) -> Event {
    let Landed {
        run, base, commit, ..
    } = landed;
    let data = json!({
        "id": format!("landing-{run}"),
        "summary": format!("the whole work of run {run} was found on {base}, at its commit {commit}"),
        LANDED_KEY: landed,
    });
    let event = Event::new(TYPE_DECISION_MADE, data.to_string().into_bytes());
    marked_as(start, made_by_rigger(event))
}

/// The landing of the run `run` on record among `decisions`: the first, since work once found stays
/// found.
pub fn recorded(decisions: &[Event], run: &str) -> Option<Found> {
    let its = |event: &Event| told(event).filter(|landed| landed.run == run);
    let (event, landed) = decisions.iter().find_map(|e| Some((e, its(e)?)))?;
    let by = riggers_own(event).is_none().then(|| orchestrator_of(event));
    Some(Found {
        landed,
        at: event.recorded_at,
        by: by.map(|name| match name.is_empty() {
            true => QUESTION_NO_NAME.to_string(),
            false => name,
        }),
    })
}

/// WHERE A RUN'S WORK LANDED, the one read of it, `run` being the records of that run. Its own records
/// hold its landing where rigger found it, or where it was recorded by hand while the run was live in
/// that clone; `decisions` answers those of the whole record, where one recorded by hand since stands,
/// and `look` what git shows. Each is asked for a done run alone, once what comes before it says
/// nothing.
pub fn of<E>(
    run: &[Event],
    decisions: impl FnOnce() -> Result<Vec<Event>, E>,
    look: impl FnOnce() -> Shown,
) -> Result<Landing, E> {
    if is_from_before(run) {
        return Ok(Landing::NotRecorded);
    }
    let Some(id) = current_run_id(run) else {
        return Ok(Landing::NotDone);
    };
    if let Some(found) = recorded(run, &id) {
        return Ok(Landing::Found(found));
    }
    if !is_done(run) {
        return Ok(Landing::NotDone);
    }
    Ok(match recorded(&decisions()?, &id) {
        Some(found) => Landing::Found(found),
        None => Landing::Shown(look()),
    })
}

/// The starts of the runs on `stream` whose landing rigger is still to find, done or not, in log order:
/// each with none on record that is not from before landings were recorded, on the base its start
/// recorded. A base that names an item ([`ledger::names_an_item`]) is no main line, so nothing is looked
/// for there. The decisions are read only where some run may be waiting.
pub fn read_awaited(store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, Error> {
    let mut starts =
        store.read_stream_typed(stream, 0, TypeSelection::Only(&[TYPE_RUN_STARTED]))?;
    starts.retain(|start| {
        let base = current_run_base(std::slice::from_ref(start));
        !is_a_start_from_before(start) && base.is_some_and(|base| !ledger::names_an_item(&base))
    });
    if starts.is_empty() {
        return Ok(starts);
    }
    let decisions = read_decisions(store, stream)?;
    let found: BTreeSet<String> = decisions.iter().filter_map(told).map(|of| of.run).collect();
    starts.retain(|start| started_run(start).is_some_and(|run| !found.contains(&run)));
    Ok(starts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{TYPE_GATE_VERDICT, TYPE_LESSON_LEARNED, TYPE_UNIT_INTEGRATED};
    use crate::eventstore::META_REPLAY_KEY;
    use crate::ledger::{
        TYPE_DAG_RECORDED, TYPE_DEFERRED_GATE_FAILED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED,
        TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
    };
    use crate::run::stamp::META_ORCHESTRATOR;
    use crate::run::RunStarted;
    use crate::spawn::META_SPAWN;
    use crate::test_support::{at, ev, ev_value, stamped, HandBuiltLog};
    use serde_json::{json, Value};
    use std::convert::Infallible;

    /// The stamps of a run of the clone these logs are of.
    fn of(run: &str, event: Event) -> Event {
        stamped(event, [run, "/work/a", "host", "ann"])
    }

    /// The start this build records of the run `run` on `base`.
    fn start(run: &str, base: &str) -> Event {
        let start = RunStarted {
            run: run.to_string(),
            base: base.to_string(),
            ..Default::default()
        };
        of(run, start.to_event().unwrap())
    }

    /// The start of `run` as a build from before accounts recorded it.
    fn old_start(run: &str) -> Event {
        of(run, ev_value(TYPE_RUN_STARTED, json!({"run": run}))).with_meta("base", "main")
    }

    /// A record of `type_` of the unit `u` of the run `run`.
    fn u(run: &str, type_: &str) -> Event {
        of(run, ev(type_, r#"{"id":"u"}"#))
    }

    /// The decision `d` carrying `landed`, made at a terminal.
    fn carrying(landed: Value) -> Event {
        let data = json!({"id": "d", "summary": "s", "landed": landed});
        ev_value(TYPE_DECISION_MADE, data)
    }

    /// What says `run` landed on `main` at the commit `c`.
    fn on_main(run: &str) -> Value {
        json!({"run": run, "base": "main", "commit": "c"})
    }

    /// `event`, recorded `secs` after the epoch.
    fn dated(mut event: Event, secs: u64) -> Event {
        event.recorded_at = at(secs);
        event
    }

    /// A landing is an object naming a run on record that keeps its landing, its base and a commit,
    /// recorded by anyone but a run's agent; anything else that carries `landed` is refused saying
    /// why, and one a reader cannot take is no landing to it. A record that carries none passes,
    /// unread.
    #[test]
    fn a_landing_is_a_well_shaped_record_no_runs_agent_made() {
        let shape = |why: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `landed` is not a landing, an object \
                 whose run is the run's whole id, whose base is the branch its work is on and \
                 whose commit is that branch's commit then: {why}"
            ))
        };
        let run = |run: &str, near: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `landed` names the run \"{run}\", and no \
                 run on record that keeps its landing has that whole id{near}; a run from before \
                 landings were recorded reads \"not recorded\" for good"
            ))
        };
        let agents = Err(
            "refusing to emit DecisionMade \"d\": a run's agent made it, and it carries \
                          `landed`, which says where a run's work landed: rigger records that, or \
                          the orchestrator by hand"
                .to_string(),
        );
        let without = |key: &str| {
            let mut landed = on_main("r-1");
            landed.as_object_mut().unwrap().remove(key);
            carrying(landed)
        };
        let blank = |key: &str| {
            let mut landed = on_main("r-1");
            landed[key] = json!(" ");
            carrying(landed)
        };
        let of_pieces = |pieces: Value| {
            let mut landed = on_main("r-1");
            landed["pieces"] = pieces;
            carrying(landed)
        };
        let lesson = ev_value(TYPE_LESSON_LEARNED, json!({"id": "d", "landed": 7}));
        // (the case, the record, what the emit guard says, whether a reader takes it)
        let cases = [
            ("a landing", carrying(on_main("r-1")), Ok(()), true),
            (
                "a decision that carries none",
                ev_value(TYPE_DECISION_MADE, json!({"id": "d"})),
                Ok(()),
                false,
            ),
            ("a null one", carrying(Value::Null), Ok(()), false),
            ("another type of record", lesson, Ok(()), false),
            (
                "words",
                carrying(json!("main")),
                shape("invalid type: string \"main\", expected a map"),
                false,
            ),
            (
                "no run",
                without("run"),
                shape("missing field `run`"),
                false,
            ),
            (
                "no base",
                without("base"),
                shape("missing field `base`"),
                false,
            ),
            (
                "no commit",
                without("commit"),
                shape("missing field `commit`"),
                false,
            ),
            (
                "a blank run",
                blank("run"),
                shape("its run is blank"),
                false,
            ),
            (
                "a blank base",
                blank("base"),
                shape("its base is blank"),
                false,
            ),
            (
                "a blank commit",
                blank("commit"),
                shape("its commit is blank"),
                false,
            ),
            (
                "what brought a piece",
                of_pieces(json!([{"unit": "u", "commit": "c"}])),
                Ok(()),
                true,
            ),
            (
                "what brought a piece, naming no commit",
                of_pieces(json!([{"unit": "u"}])),
                shape("`pieces[0]`: missing field `commit`"),
                false,
            ),
            (
                "what brought a piece, its name blank",
                of_pieces(json!([{"unit": "u", "commit": "c"}, {"unit": " ", "commit": "c"}])),
                shape("the unit of one of its pieces is blank"),
                false,
            ),
            (
                "what brought a piece, its commit blank",
                of_pieces(json!([{"unit": "u", "commit": ""}])),
                shape("the commit of one of its pieces is blank"),
                false,
            ),
            (
                "an agent's",
                carrying(on_main("r-1")).with_meta(META_SPAWN, "u/implementer#0"),
                agents,
                false,
            ),
            (
                "of a run that is not on record",
                carrying(on_main("x")),
                run("x", ""),
                true,
            ),
            (
                "of a run named by the start of its id",
                carrying(on_main("r-")),
                run("r-", " (did you mean r-1 or r-2?)"),
                true,
            ),
            (
                "of a run from before",
                carrying(on_main("old")),
                run("old", ""),
                true,
            ),
        ];
        let starts = [start("r-1", "main"), old_start("old"), start("r-2", "main")];
        for (case, event, guarded, is_one) in cases {
            let asked = std::cell::Cell::new(false);
            let said = refuse_emit(&event, || {
                asked.set(true);
                Ok(starts.to_vec())
            });
            assert_eq!(said, guarded, "{case}");
            assert_eq!(is_a_landing(&event), is_one, "{case}");
            assert_eq!(
                asked.get(),
                is_one,
                "{case}: the runs are read for one alone"
            );
        }
    }

    /// Rigger's own record of a landing is one, of the run it names, by rigger, whoever's clone found
    /// it, and says in words what it found.
    #[test]
    fn what_rigger_records_is_read_as_its_own_and_as_the_runs() {
        let landed = Landed {
            run: "r".to_string(),
            base: "origin/main".to_string(),
            commit: "c".to_string(),
            pieces: vec![],
        };
        let event = entry(&start("r", "origin/main"), &landed);
        let data: Value = event.decode().unwrap();
        assert_eq!(
            data,
            json!({
                "id": "landing-r",
                "summary": "the whole work of run r was found on origin/main, at its commit c",
                "landed": {"run": "r", "base": "origin/main", "commit": "c"},
            })
        );
        let whose = ["run_id", "clone", "host", "orchestrator"].map(|key| event.meta[key].as_str());
        assert_eq!(whose, ["r", "/work/a", "host", "ann"]);
        let event = dated(event, 9);
        let found = Found {
            landed,
            at: at(9),
            by: None,
        };
        assert_eq!(recorded(&[event], "r"), Some(found));
    }

    /// The commits that brought its pieces are on the record a landing leaves, in the order given, and
    /// are read back from it.
    #[test]
    fn a_landing_names_the_commit_that_brought_each_piece() {
        let brought = |unit: &str, commit: &str| Brought {
            unit: unit.to_string(),
            commit: commit.to_string(),
        };
        let landed = Landed {
            run: "r".to_string(),
            base: "main".to_string(),
            commit: "c".to_string(),
            pieces: vec![brought("v", "b"), brought("u", "a")],
        };
        let event = entry(&start("r", "main"), &landed);
        let data: Value = event.decode().unwrap();
        assert_eq!(
            data["landed"]["pieces"],
            json!([{"unit": "v", "commit": "b"}, {"unit": "u", "commit": "a"}])
        );
        let found = recorded(&[event], "r").map(|found| found.landed);
        assert_eq!(found, Some(landed));
    }

    /// THE ONE READ: a run from before reads "not recorded" whatever is on record of it; one with a
    /// landing on record reads the first, whoever recorded it and wherever it stands, and git is not
    /// asked; one that is not done is asked nothing of; and a done one with none reads what git shows.
    #[test]
    fn a_run_reads_its_first_landing_on_record_or_what_git_shows() {
        let by_hand = |run: &str, who: &str, secs: u64| {
            dated(
                carrying(on_main(run)).with_meta(META_ORCHESTRATOR, who),
                secs,
            )
        };
        let found = |by: &str, secs: u64| {
            Landing::Found(Found {
                landed: Landed {
                    run: "r".to_string(),
                    base: "main".to_string(),
                    commit: "c".to_string(),
                    pieces: vec![],
                },
                at: at(secs),
                by: Some(by.to_string()),
            })
        };
        let done = || {
            vec![
                start("r", "main"),
                u("r", TYPE_UNIT_STARTED),
                u("r", TYPE_UNIT_INTEGRATED),
            ]
        };
        let old = vec![old_start("r"), u("r", TYPE_UNIT_INTEGRATED)];
        let going = || vec![start("r", "main"), u("r", TYPE_UNIT_STARTED)];
        let with = |mut run: Vec<Event>, record: Event| {
            run.push(record);
            run
        };
        let shown = || Landing::Shown(Shown::NotThere(Some(at(3))));
        // (the case, the run's records, the decisions of others, what it reads, whether the
        // decisions and git were asked)
        let cases = [
            (
                "from before, and recorded by hand",
                with(old, by_hand("r", "bob", 5)),
                vec![by_hand("r", "bob", 5)],
                Landing::NotRecorded,
                (false, false),
            ),
            (
                "not done",
                going(),
                vec![],
                Landing::NotDone,
                (false, false),
            ),
            (
                "no run started",
                done().split_off(1),
                vec![],
                Landing::NotDone,
                (false, false),
            ),
            (
                "not done, and recorded by hand",
                with(going(), by_hand("r", "bob", 5)),
                vec![],
                found("bob", 5),
                (false, false),
            ),
            ("done", done(), vec![], shown(), (true, true)),
            (
                "done, another run's on record",
                done(),
                vec![by_hand("r-2", "bob", 5)],
                shown(),
                (true, true),
            ),
            (
                "done, two on record elsewhere",
                done(),
                vec![by_hand("r", "bob", 5), by_hand("r", "cat", 6)],
                found("bob", 5),
                (true, false),
            ),
            (
                "done, by a hand that gave no name",
                done(),
                vec![by_hand("r", "", 5)],
                found("no name given", 5),
                (true, false),
            ),
            (
                "done, its own on record",
                with(done(), by_hand("r", "bob", 5)),
                vec![],
                found("bob", 5),
                (false, false),
            ),
        ];
        for (case, run, decisions, reads, asked) in cases {
            let (mut read, mut looked) = (false, false);
            let landing = super::of(
                &run,
                || {
                    read = true;
                    Ok::<_, Infallible>(decisions)
                },
                || {
                    looked = true;
                    Shown::NotThere(Some(at(3)))
                },
            );
            assert_eq!(landing, Ok(reads), "{case}");
            assert_eq!((read, looked), asked, "{case}");
        }
        let failed = super::of(&done(), || Err("no store"), || Shown::Nothing);
        assert_eq!(failed, Err("no store"));
    }

    /// Looked for is each run of this build with no landing on record whose start recorded a base
    /// that is no item, and no other; where every one was found, the decisions are all that is read
    /// beside the starts.
    #[test]
    fn looked_for_is_each_run_not_yet_found_on_a_base_that_is_no_item() {
        let starts = || {
            vec![
                old_start("old"),
                start("found", "main"),
                start("waits", "main"),
                start("on-an-item", "rigger/item/y"),
                start("no-base", ""),
                u("waits", TYPE_UNIT_STARTED),
                start("by-hand", "main"),
                start("waits-too", "origin/main"),
            ]
        };
        let landing_of = |run: &str| {
            let landed = Landed {
                run: run.to_string(),
                base: "main".to_string(),
                commit: "c".to_string(),
                pieces: vec![],
            };
            entry(&start(run, "main"), &landed)
        };
        let read = |rest: Vec<Event>| {
            let log = HandBuiltLog::new("run", [starts(), rest].concat());
            let awaited = read_awaited(&log, "run").unwrap();
            let ids = awaited.iter().map(|start| start.decode::<RunStarted>());
            ids.map(|start| start.unwrap().run).collect::<Vec<_>>()
        };
        assert_eq!(
            read(vec![landing_of("found"), carrying(on_main("by-hand"))]),
            ["waits", "waits-too"]
        );
        let all = ["found", "waits", "by-hand", "waits-too"].map(landing_of);
        assert_eq!(read(all.to_vec()), [""; 0]);
    }

    /// A run is done by the records of [`DONE_TYPES`] alone exactly where it is by all of its own,
    /// and each of those types has a say in it.
    #[test]
    fn the_types_that_say_a_run_is_done_say_it_without_the_rest() {
        let r = |type_: &str, body: Value| of("r", ev_value(type_, body));
        let landed = || u("r", TYPE_UNIT_INTEGRATED);
        let began = || vec![start("r", "main"), u("r", TYPE_UNIT_STARTED)];
        let defers = || {
            r(
                TYPE_DAG_RECORDED,
                json!({"units": ["u"], "deferred": ["late"]}),
            )
        };
        let passes = || {
            let verdict = r(TYPE_GATE_VERDICT, json!({"gate": "late", "pass": true}));
            verdict.with_meta(META_REPLAY_KEY, ledger::deferred_gate_verdict_key("late"))
        };
        // (the case, the records after the unit started, whether the run is done)
        let cases = [
            ("started", vec![], false),
            ("landed", vec![landed()], true),
            (
                "landed, and more was planned",
                vec![
                    r(TYPE_DAG_RECORDED, json!({"units": ["u", "u-2"]})),
                    landed(),
                ],
                false,
            ),
            (
                "landed, and taken back",
                vec![
                    landed(),
                    r(TYPE_UNIT_FAILED, json!({"id": "u", "attempts": 1})),
                ],
                false,
            ),
            (
                "landed, and at work again",
                vec![
                    landed(),
                    r(TYPE_UNIT_STATUS, json!({"id": "u", "status": "green"})),
                ],
                false,
            ),
            ("given up", vec![u("r", TYPE_UNIT_ESCALATED)], false),
            (
                "landed, and resumed",
                vec![
                    landed(),
                    r(
                        TYPE_UNIT_RESUMED,
                        json!({"unit": "u", "by": "me", "attempts_granted": 1}),
                    ),
                ],
                false,
            ),
            (
                "landed, and a last gate failed",
                vec![landed(), u("r", TYPE_DEFERRED_GATE_FAILED)],
                false,
            ),
            (
                "landed, and its last gate passed",
                vec![defers(), landed(), passes()],
                true,
            ),
            (
                "landed after its last gate passed",
                vec![defers(), passes(), landed()],
                false,
            ),
        ];
        for (case, rest, done) in cases {
            let noise = [u("r", "SpawnRequested"), u("r", "FileTouched")];
            let all = [began(), noise.to_vec(), rest].concat();
            let mut few = all.clone();
            few.retain(|e| DONE_TYPES.contains(&e.type_.as_str()));
            assert_eq!((is_done(&all), is_done(&few)), (done, done), "{case}");
        }
    }
}
