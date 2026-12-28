//! THE QUESTIONS ALREADY ASKED (spec 201): the [`AgentDriver`] decorator that tells every agent a
//! run starts on a spec of each question already asked about that spec, from any run, and not to
//! ask one again, and gives it the answer that stands for each, to work and judge by
//! ([`questions::told`]).
//!
//! A start is a launch: `rigger run` drives its host behind this, itself behind the held-run
//! decorator ([`crate::held::HeldDriver`]), so the questions and their answers are read when a
//! session starts, is continued, or is relaunched once a hold is released, never when the conductor
//! wrote the task, which a hold may precede by hours and a rerun of the spawn reuses. The task is
//! told of them last, and the options carry them for a host to tell a session it continues
//! ([`SpawnOpts::questions`]).

use rigger_domain::agent::{store_fault, task_of, AgentDriver, AgentResult, Error, SpawnOpts};
use rigger_domain::questions;
use serde_json::Value;

use crate::config::AgentDef;
use crate::eventstore::EventStore;

/// An [`AgentDriver`] that tells each launch of `inner` the questions already asked about the
/// run's spec ([`SpawnHost::spec`](rigger_domain::agent::SpawnHost::spec)), with the answer that
/// stands for each, as `store` holds them then.
pub struct AskedDriver<'a> {
    inner: &'a dyn AgentDriver,
    store: &'a dyn EventStore,
}

impl<'a> AskedDriver<'a> {
    /// A decorator over `inner`, reading the questions from `store`, the run's.
    pub fn new(inner: &'a dyn AgentDriver, store: &'a dyn EventStore) -> Self {
        AskedDriver { inner, store }
    }
}

impl AgentDriver for AskedDriver<'_> {
    /// Launch `inner` with the questions about the run's spec read now. A read that fails is a
    /// store fault, since no launch ran.
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let asked = match &opts.host.spec {
            Some(spec) => {
                let read = questions::read_about(self.store, &spec.recorded, &spec.root);
                questions::told(&read.map_err(|e| store_fault(Error::from(e)))?)
            }
            None => String::new(),
        };
        if asked.is_empty() {
            return self.inner.spawn(agent, prompt, opts, emit);
        }
        let prompt = task_of([prompt, &asked]);
        let told = SpawnOpts {
            questions: asked,
            ..opts.clone()
        };
        self.inner.spawn(agent, &prompt, &told, emit)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    use rigger_domain::agent::{
        store_fault, AgentDriver, AgentResult, Error, RunSpec, SpawnHost, SpawnOpts,
    };
    use rigger_domain::questions;
    use rigger_domain::spawn::META_SPAWN;
    use serde_json::{json, Value};

    use super::AskedDriver;
    use crate::config::AgentDef;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::{Direction, Event, EventStore, ExpectedRevision};
    use crate::run::STREAM;
    use crate::test_support::{
        a_harm, agent, already_asked, answering, append_decisions, asking_about, claiming,
        implementer_opts, no_emit, not_knowing, test_spawn_host, told_line, what_an_answer_does,
        ReadsFailWhenArmed,
    };

    /// What one launch was handed: its prompt, then its options' `questions`, `resumed_from`,
    /// `resume_task`, `relaunch_task` and `id`.
    type Handed = (String, [String; 5]);

    /// A host that records what each launch is handed and answers `launched`.
    #[derive(Default)]
    struct Host(Mutex<Vec<Handed>>);

    impl AgentDriver for Host {
        fn spawn(
            &self,
            _: &AgentDef,
            prompt: &str,
            opts: &SpawnOpts,
            _: &dyn Fn(&str, Value) -> Result<(), Error>,
        ) -> Result<AgentResult, Error> {
            let carried = [
                &opts.questions,
                &opts.resumed_from,
                &opts.resume_task,
                &opts.relaunch_task,
                &opts.id,
            ]
            .map(String::clone);
            self.0.lock().unwrap().push((prompt.to_string(), carried));
            Ok(AgentResult {
                output: "launched".to_string(),
                ..AgentResult::default()
            })
        }
    }

    /// The options of a spawn continuing a session with a task of each kind, of a run started from
    /// the spec recorded at `spec` in the project at `/project`, or from none.
    fn continuing(spec: Option<&str>) -> SpawnOpts {
        SpawnOpts {
            resumed_from: "sess-prior".to_string(),
            resume_task: "fix exactly these".to_string(),
            relaunch_task: "the tree you left".to_string(),
            host: SpawnHost {
                spec: spec.map(|recorded| RunSpec {
                    recorded: recorded.to_string(),
                    root: PathBuf::from("/project"),
                    file: PathBuf::from("/launched/from/here.md"),
                }),
                ..test_spawn_host()
            },
            ..implementer_opts("u/implementer#1")
        }
    }

    /// Record the question `id` about `spec` in `store`.
    fn ask(store: &Store, id: &str, spec: &str) {
        append_decisions(store, STREAM, [asking_about(id, spec)]);
    }

    /// EACH LAUNCH IS TOLD WHAT A CLAIM ON A QUESTION HOLDS AT THAT START (spec 202): the piece of
    /// the agent that made it, and in a later run none, since it was made in an earlier one.
    #[test]
    fn each_launch_is_told_what_a_claim_on_a_question_then_holds() {
        let store = Store::open(":memory:").unwrap();
        let start = |run: &str| {
            append(
                &store,
                crate::run::TYPE_RUN_STARTED,
                json!({"run": run}),
                None,
            );
        };
        start("r1");
        ask(&store, "q-0", "specs/run.md");
        append(
            &store,
            crate::contextgraph::TYPE_DECISION_MADE,
            claiming("c-1", "q-0", a_harm()),
            Some("u1/implementer#0"),
        );
        let host = Host::default();
        let driver = AskedDriver::new(&host, &store);
        let told = || {
            let opts = continuing(Some("specs/run.md"));
            driver
                .spawn(&agent("worker"), "the prompt\n", &opts, &no_emit)
                .unwrap();
            let handed = host.0.lock().unwrap().pop().unwrap();
            let (_, holds) = handed.0.rsplit_once("Z: ").expect("a claim reads last");
            holds.to_string()
        };
        let harm = " (harm that cannot be undone: every stored row is dropped)";
        let does = what_an_answer_does("u1");
        assert_eq!(told(), format!("it holds u1{harm}{does}"));
        start("r2");
        assert_eq!(
            told(),
            format!(
                "it holds no piece, since it was made in an earlier run, and a claim holds only \
                 in the run it is made in{harm}"
            )
        );
    }

    /// Append one `type_` record of `data` to `store`'s run stream, stamped by `spawn` when given.
    fn append(store: &Store, type_: &str, data: Value, spawn: Option<&str>) {
        let event = Event::new(type_, serde_json::to_vec(&data).unwrap());
        let event = match spawn {
            Some(spawn) => event.with_meta(META_SPAWN, spawn),
            None => event,
        };
        store
            .append(STREAM, ExpectedRevision::Any, &[event])
            .unwrap();
    }

    /// EACH LAUNCH IS TOLD EVERY QUESTION ALREADY ASKED ABOUT ITS RUN'S SPEC (spec 201), each on a
    /// line of its own in the order they were asked, whichever way either path is written, behind
    /// the prompt as it was handed and in the options, whose other fields pass as they were. The
    /// log is read at the launch, so a second launch of the same spawn, handed the same prompt and
    /// options, is told a question asked since the first. A question about another spec reaches
    /// none, and with none to tell, or no spec, the host is handed what the conductor sent.
    #[test]
    fn each_launch_is_told_the_questions_the_log_then_holds_about_its_spec() {
        const LATE: &str = "q-late";
        // (the case, the spec the run records, the spec each question before the first launch is
        // about, `q-0` first, the one the question asked between the two is about, the ids the
        // first launch is told and the ids the second is)
        type Case<'a> = (
            &'a str,
            Option<&'a str>,
            &'a [&'a str],
            &'a str,
            &'a [&'a str],
            &'a [&'a str],
        );
        let cases: [Case; 5] = [
            (
                "each way to write the spec's path, two on the same words",
                Some("./specs/run.md"),
                &[
                    "specs/run.md",
                    "specs/other.md",
                    "/project/specs/run.md",
                    "./specs/run.md",
                    "specs/run.md",
                ],
                "specs/run.md",
                &["q-0", "q-2", "q-3", "q-4"],
                &["q-0", "q-2", "q-3", "q-4", LATE],
            ),
            (
                "a spec outside the project",
                Some("/elsewhere/run.md"),
                &["specs/run.md", "/elsewhere/run.md"],
                "run.md",
                &["q-1"],
                &["q-1"],
            ),
            (
                "none before the first launch",
                Some("specs/run.md"),
                &[],
                "specs/run.md",
                &[],
                &[LATE],
            ),
            (
                "about another spec alone",
                Some("specs/run.md"),
                &["specs/other.md"],
                "specs/other.md",
                &[],
                &[],
            ),
            (
                "a run with no spec",
                None,
                &["specs/run.md"],
                "specs/run.md",
                &[],
                &[],
            ),
        ];
        for (case, spec, before, between, first, second) in cases {
            let store = Store::open(":memory:").unwrap();
            for (n, about) in before.iter().enumerate() {
                ask(&store, &format!("q-{n}"), about);
            }
            let host = Host::default();
            let driver = AskedDriver::new(&host, &store);
            let opts = continuing(spec);
            let launch = || {
                let answer = driver.spawn(&agent("worker"), "the prompt\n", &opts, &no_emit);
                answer.map(|result| result.output).map_err(|e| e.0)
            };
            let answers = [launch(), {
                ask(&store, LATE, between);
                launch()
            }];

            assert_eq!(
                answers,
                [Ok("launched".to_string()), Ok("launched".to_string())],
                "{case}: the host's answers"
            );
            let log = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
            let lines = |ids: &[&str]| -> Vec<String> {
                let asked = questions::asked(&log);
                let told = asked.iter().filter(|q| ids.contains(&q.id.as_str()));
                told.map(|q| told_line(&questions::one_line(q), None))
                    .collect()
            };
            let handed = |ids: &[&str]| -> Handed {
                let (prompt, questions) = if ids.is_empty() {
                    ("the prompt\n".to_string(), String::new())
                } else {
                    let told = already_asked(&lines(ids));
                    (format!("the prompt\n\n\n{told}"), told)
                };
                let rest = [
                    "sess-prior",
                    "fix exactly these",
                    "the tree you left",
                    "u/implementer#1",
                ];
                let [from, resume, relaunch, id] = rest.map(str::to_string);
                (prompt, [questions, from, resume, relaunch, id])
            };
            assert_eq!(
                *host.0.lock().unwrap(),
                [handed(first), handed(second)],
                "{case}: what each launch was handed"
            );
        }
    }

    /// EACH LAUNCH IS GIVEN THE ANSWER THAT STANDS WHEN IT STARTS (spec 201), in its prompt and in
    /// the options a host tells a continued session from: the latest that says something, ahead
    /// of its question, whatever launch of the same spawn came before it. An "I don't know" and an
    /// answer to another question change none, and a question no answer stands for says so.
    #[test]
    fn each_launch_is_given_the_answer_that_stands_as_it_starts() {
        let store = Store::open(":memory:").unwrap();
        ask(&store, "q-0", "specs/run.md");
        ask(&store, "q-1", "specs/run.md");
        ask(&store, "q-other", "specs/other.md");
        let host = Host::default();
        let driver = AskedDriver::new(&host, &store);
        // (what is recorded before the launch, the words of the answer then standing for `q-0`)
        let steps = [
            (not_knowing("a-0", "q-0"), None),
            (answering("a-1", "q-0", "wait"), Some("wait")),
            (answering("a-2", "q-0", "go on"), Some("go on")),
            (not_knowing("a-3", "q-0"), Some("go on")),
            (answering("a-4", "q-other", "wait"), Some("go on")),
        ];
        for (payload, stands) in steps {
            let case = payload.to_string();
            append_decisions(&store, STREAM, [payload]);
            let opts = continuing(Some("specs/run.md"));
            let launched = driver.spawn(&agent("worker"), "the prompt", &opts, &no_emit);
            assert_eq!(launched.unwrap().output, "launched", "{case}");

            let log = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
            let asked = questions::asked(&log);
            let told = already_asked(&[
                told_line(&questions::one_line(&asked[0]), stands),
                told_line(&questions::one_line(&asked[1]), None),
            ]);
            let (prompt, [carried, ..]) = host.0.lock().unwrap().pop().unwrap();
            assert_eq!(
                (prompt, carried),
                (format!("the prompt\n\n{told}"), told),
                "after {case}"
            );
        }
    }

    /// A read of the questions that fails launches nothing and is a store fault, which the held-run
    /// decorator and the conductor take as no launch's outcome. A run with no spec reads nothing,
    /// so it launches over the same store.
    #[test]
    fn questions_that_cannot_be_read_launch_nothing() {
        let store = Store::open(":memory:").unwrap();
        let armed = AtomicBool::new(true);
        let reads = ReadsFailWhenArmed {
            inner: &store,
            armed: &armed,
        };
        let failed = store_fault(Error("event store: the run read failed".to_string())).0;
        for (case, spec, answer, launched) in [
            ("a spec", Some("specs/run.md"), Err(failed), 0),
            ("no spec", None, Ok("launched".to_string()), 1),
        ] {
            let host = Host::default();
            let result = AskedDriver::new(&host, &reads).spawn(
                &agent("worker"),
                "the prompt",
                &continuing(spec),
                &no_emit,
            );
            let result = result.map(|result| result.output).map_err(|e| e.0);
            let launches = host.0.lock().unwrap().len();
            assert_eq!((result, launches), (answer, launched), "{case}");
        }
    }
}
