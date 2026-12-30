//! Where a run's work landed (spec 218).

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{TYPE_LESSON_LEARNED, TYPE_UNIT_INTEGRATED};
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
