//! THE QUESTIONS ALREADY ASKED AND THE DECISIONS ALREADY MADE (specs 201 and 314): the [`AgentDriver`]
//! decorator that tells every agent a run starts on a spec of each question already asked about that
//! spec, from any run, and not to ask one again, and gives it the answer that stands for each, to
//! work and judge by ([`questions::told`]); and that sends each new session the operator's decisions
//! that govern the spec ([`telling::at_launch`]).
//!
//! A start is a launch: `rigger run` drives its host behind this, itself behind the held-run
//! decorator ([`crate::held::HeldDriver`]), so the questions, their answers and the decisions are read when a
//! session starts, is continued, or is relaunched once a hold is released, never when the conductor
//! wrote the task, which a hold may precede by hours and a rerun of the spawn reuses. The task tells of
//! the questions last, and the options carry them for a host to tell a session it continues
//! ([`SpawnOpts::questions`]). The decisions are in the task alone, ahead of the questions, so a host that
//! continues a session sends it none: it was sent those its first launch read and is told each later one as
//! it works ([`telling::due`]). The options carry too the point on the run's log all of these were read
//! up to ([`SpawnOpts::told_up_to`]), past which a session at work is told of an answer or a decision (spec
//! 211) and given a message (spec 225), so a launch in a run of no spec carries that point too. A
//! conversation ([`AgentDriver::converse`]) is one launch: its later turns are given to a session at work.

use std::borrow::Cow;

use rigger_domain::agent::{
    store_fault, task_of, AgentDriver, AgentResult, Error, Room, SpawnOpts,
};
use rigger_domain::{questions, telling};
use serde_json::Value;

use crate::config::AgentDef;
use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{EventStore, NO_STREAM};
use crate::run::STREAM;

/// An [`AgentDriver`] that tells each launch of `inner` the questions already asked about the
/// run's spec ([`SpawnHost::spec`](rigger_domain::agent::SpawnHost::spec)), with the answer that
/// stands for each, and in its prompt the operator's decisions that govern that spec, as `store` holds
/// them then.
pub struct AskedDriver<'a> {
    inner: &'a dyn AgentDriver,
    store: &'a dyn EventStore,
}

impl<'a> AskedDriver<'a> {
    /// A decorator over `inner`, reading the questions and decisions from `store`, the run's.
    pub fn new(inner: &'a dyn AgentDriver, store: &'a dyn EventStore) -> Self {
        AskedDriver { inner, store }
    }

    /// What `inner` is launched with in place of `prompt` and `opts`: them, with the decisions that govern
    /// the run's spec and the questions about it read now, and the revision of the newest decision of that one
    /// read, so a decision or an answer is told by the launch or recorded past it, never both and never
    /// neither. In a run of no spec there is neither to read, and the launch carries the revision of the
    /// newest decision alone. A read that fails is a store fault, since no launch ran.
    fn told<'p>(
        &self,
        prompt: &'p str,
        opts: &SpawnOpts,
    ) -> Result<(Cow<'p, str>, SpawnOpts), Error> {
        let Some(spec) = &opts.host.spec else {
            let newest = self.store.last_position(STREAM, TYPE_DECISION_MADE);
            let newest = newest.map_err(|e| store_fault(Error::from(e)))?;
            let marked = SpawnOpts {
                told_up_to: Some(newest.unwrap_or(NO_STREAM)),
                ..opts.clone()
            };
            return Ok((Cow::Borrowed(prompt), marked));
        };
        let read = questions::read_log(self.store, STREAM);
        let read = read.map_err(|e| store_fault(Error::from(e)))?;
        let newest = read.iter().rfind(|e| e.type_ == TYPE_DECISION_MADE);
        let asked = questions::about(questions::asked(&read), &spec.recorded, &spec.root);
        let told = SpawnOpts {
            told_up_to: Some(newest.map_or(NO_STREAM, |decision| decision.revision)),
            questions: questions::told(&asked),
            ..opts.clone()
        };
        let decided = telling::at_launch(&read, &spec.recorded, &spec.root);
        let prompt = task_of([prompt, &decided, &told.questions]);
        Ok((Cow::Owned(prompt), told))
    }
}

impl AgentDriver for AskedDriver<'_> {
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let (prompt, told) = self.told(prompt, opts)?;
        self.inner.spawn(agent, &prompt, &told, emit)
    }

    fn converse(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        room: &dyn Room,
    ) -> Result<AgentResult, Error> {
        let (prompt, told) = self.told(prompt, opts)?;
        self.inner.converse(agent, &prompt, &told, room)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    use rigger_domain::agent::{
        store_fault, AgentDriver, AgentResult, Error, Next, Room, RunSpec, SpawnHost, SpawnOpts,
    };
    use rigger_domain::questions;
    use rigger_domain::spawn::META_SPAWN;
    use serde_json::{json, Value};

    use super::AskedDriver;
    use crate::config::AgentDef;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::{Direction, Event, EventStore, ExpectedRevision, Revision, NO_STREAM};
    use crate::run::STREAM;
    use crate::test_support::{
        a_harm, agent, already_asked, already_decided, answering, append_decisions, asking_about,
        claiming, decision_lines, implementer_opts, no_emit, not_knowing, test_spawn_host,
        told_line, what_an_answer_does, OneMoreTurn, ReadCountingStore, ReadsFailWhenArmed,
    };

    /// What one launch was handed: its prompt, then its options' `questions`, `resumed_from`,
    /// `resume_task`, `relaunch_task` and `id`.
    type Handed = (String, [String; 5]);

    /// A host that records what each launch is handed, apart from it the revision it was told
    /// the questions up to, and apart from both the id and message of each later turn its room gives, and
    /// answers `launched`.
    #[derive(Default)]
    struct Host(
        Mutex<Vec<Handed>>,
        Mutex<Vec<Option<Revision>>>,
        Mutex<Vec<(String, String)>>,
    );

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
            self.1.lock().unwrap().push(opts.told_up_to);
            Ok(AgentResult {
                output: "launched".to_string(),
                ..AgentResult::default()
            })
        }

        fn converse(
            &self,
            agent: &AgentDef,
            prompt: &str,
            opts: &SpawnOpts,
            room: &dyn Room,
        ) -> Result<AgentResult, Error> {
            while let Next::Turn { id, message } = room.next(false) {
                self.2.lock().unwrap().push((id, message));
            }
            self.spawn(agent, prompt, opts, &no_emit)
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
                "it holds no piece, since it was made in another run, and a claim holds only \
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
    /// none, and with none to tell, or no spec, the host is handed the prompt the conductor sent.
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
    /// the options a host tells a continued session from: with none of the owner's, the latest that says something, ahead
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

    /// EACH LAUNCH IS HANDED THE OPERATOR'S DECISIONS ON ITS RUN'S SPEC (spec 314), whether or not a question
    /// was asked about it: in its prompt, ahead of the questions, each recorded at a terminal that governs that
    /// spec, however either path is written, as it was recorded and in the order recorded, one that another
    /// supersedes too; and never in the options, which are what a host tells a session it continues. The log is
    /// read at the launch, so a second launch of the same spawn is handed one recorded since the first. An
    /// agent's decision, one about another spec and any other record reach none, nor does any a run of no spec.
    #[test]
    fn each_launch_is_handed_the_operators_decisions_that_govern_its_spec() {
        const DECISION: &str = crate::contextgraph::TYPE_DECISION_MADE;
        const SPEC: &str = "specs/run.md";
        let governing =
            |id: &str, governs: &str| json!({"id": id, "governs": ["src/a.rs", governs]});
        let superseding = json!({"id": "d-6", "governs": [SPEC], "supersedes": "d-0"});
        let agents = Some("u1/implementer#0");
        // (the type of a record, its data, the spawn that made it, whether a launch is handed it)
        let records = [
            (DECISION, governing("d-0", SPEC), None, true),
            (DECISION, governing("d-1", "./specs/run.md"), None, true),
            (DECISION, governing("d-2", "specs/other.md"), None, false),
            (
                DECISION,
                governing("d-3", "/project/specs/run.md"),
                None,
                true,
            ),
            (DECISION, governing("d-4", SPEC), agents, false),
            (DECISION, governing("d-5", "specs/run.md:12-14"), None, true),
            (DECISION, superseding, None, true),
            (DECISION, governing("d-0", SPEC), None, true),
            (DECISION, json!({"id": "d-7"}), None, false),
            ("LessonLearned", governing("l-0", SPEC), None, false),
        ];
        // (whether a question is asked about the spec, the spec the run was started from)
        for (asks, spec) in [(false, Some(SPEC)), (true, Some(SPEC)), (false, None)] {
            let store = Store::open(":memory:").unwrap();
            if asks {
                ask(&store, "q-0", SPEC);
            }
            let host = Host::default();
            let driver = AskedDriver::new(&host, &store);
            let mut handed: Vec<Revision> = Vec::new();
            // Launches, and asserts what the launch carries where `handed` are those it is handed.
            let launch = |handed: &[Revision]| {
                let opts = continuing(spec);
                let launched = driver.spawn(&agent("worker"), "the prompt", &opts, &no_emit);
                assert_eq!(launched.unwrap().output, "launched");
                let log = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
                let decided = log.iter().filter(|e| handed.contains(&e.revision));
                let decided = already_decided(&decision_lines(decided));
                let asked = questions::asked(&log);
                let lines = asked
                    .iter()
                    .map(|q| told_line(&questions::one_line(q), None));
                let questions = match asks {
                    true => already_asked(&lines.collect::<Vec<_>>()),
                    false => String::new(),
                };
                let mut prompt = "the prompt".to_string();
                if !handed.is_empty() {
                    prompt += &format!("\n\n{decided}");
                }
                if asks {
                    prompt += &format!("\n\n{questions}");
                }
                let (sent, [carried, ..]) = host.0.lock().unwrap().pop().unwrap();
                let case = format!("asks {asks}, {spec:?}, handed {handed:?}");
                assert_eq!((sent, carried), (prompt, questions), "{case}");
            };
            launch(&handed);
            for (type_, data, spawn, is_handed) in &records {
                append(&store, type_, data.clone(), *spawn);
                let log = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
                if *is_handed && spec.is_some() {
                    handed.push(log.last().unwrap().revision);
                }
                launch(&handed);
            }
        }
    }

    /// A CONVERSATION IS TOLD WHAT ANY LAUNCH IS (spec 234), as it starts, in a run of a spec and in one of
    /// none, and its room reaches the host, which is given its later turns as they were said.
    #[test]
    fn a_conversation_is_told_as_a_launch_is_and_its_room_reaches_the_host() {
        let store = Store::open(":memory:").unwrap();
        ask(&store, "q-0", "specs/run.md");
        for spec in [Some("specs/run.md"), None] {
            let host = Host::default();
            let driver = AskedDriver::new(&host, &store);
            let (agent, opts) = (agent("worker"), continuing(spec));
            let room = OneMoreTurn::new("u/lens:a#0~turn2", "go on");
            let spawned = driver.spawn(&agent, "the prompt", &opts, &no_emit);
            let conversed = driver.converse(&agent, "the prompt", &opts, &room);

            let answers = [spawned, conversed].map(|answer| answer.unwrap().output);
            assert_eq!(answers, ["launched", "launched"], "{spec:?}");
            let handed = host.0.lock().unwrap();
            assert_eq!(handed.len(), 2, "{spec:?}: a start each");
            assert_eq!(handed[0], handed[1], "{spec:?}: what each was handed");
            let marks = host.1.lock().unwrap();
            assert_eq!(*marks, [Some(0); 2], "{spec:?}: the mark of each");
            let later = host.2.lock().unwrap();
            let gave = ("u/lens:a#0~turn2".to_string(), "go on".to_string());
            assert_eq!(*later, [gave], "{spec:?}: the later turns");
        }
    }

    /// EACH LAUNCH CARRIES THE REVISION OF THE NEWEST DECISION ITS QUESTIONS WERE READ WITH (spec
    /// 211), past which a session at work is told of an answer and given a message (spec 225): of any
    /// decision, whatever else follows it on the log, and the one before the first of a log with none, in a
    /// run with no spec, which reads no question, as in any other.
    #[test]
    fn each_launch_carries_the_newest_decision_its_questions_were_read_with() {
        let store = Store::open(":memory:").unwrap();
        let host = Host::default();
        let driver = AskedDriver::new(&host, &store);
        let marks = || {
            [Some("specs/run.md"), None].map(|spec| {
                let launched = driver.spawn(&agent("worker"), "", &continuing(spec), &no_emit);
                assert_eq!(launched.unwrap().output, "launched");
                host.1.lock().unwrap().pop().unwrap()
            })
        };
        assert_eq!(marks(), [Some(NO_STREAM); 2], "an empty log");
        append(&store, "RunNote", json!({}), None);
        assert_eq!(marks(), [Some(NO_STREAM); 2], "a log with no decision");
        ask(&store, "q-0", "specs/run.md");
        append_decisions(&store, STREAM, [json!({"id": "d-0"})]);
        append(&store, "RunNote", json!({}), None);
        assert_eq!(marks(), [Some(2); 2], "a decision that is no question");
    }

    /// AN ANSWER OR A DECISION RECORDED AS A LAUNCH READS IS TOLD BY IT OR RECORDED PAST ITS MARK (specs 211
    /// and 314), never both and never neither, behind whichever of its reads it lands, with a claim on the
    /// question, which the run is read for, and with none.
    #[test]
    fn a_record_landing_behind_a_launchs_read_is_told_or_past_its_mark() {
        const LANDS: Revision = 3;
        let landing = [
            answering("a-1", "q-0", "hold it"),
            json!({"id": "d-1", "summary": "hold it", "governs": ["specs/run.md"]}),
        ];
        // (whether a claim stands on the question, whether the record is told behind each read)
        let rows: [(bool, &[bool]); 2] = [(false, &[false]), (true, &[true, true, true, false])];
        for (claimed, told_behind) in rows {
            for ((at, told), record) in (told_behind.iter().enumerate())
                .flat_map(|read| landing.iter().map(move |record| (read, record)))
            {
                let inner = Store::open(":memory:").unwrap();
                append(&inner, crate::run::TYPE_RUN_STARTED, json!({}), None);
                ask(&inner, "q-0", "specs/run.md");
                let second = match claimed {
                    true => claiming("c-1", "q-0", a_harm()),
                    false => json!({"id": "d-0"}),
                };
                append_decisions(&inner, STREAM, [second]);
                let store = ReadCountingStore::new(&inner);
                let lands = record.to_string().into_bytes();
                store.after_call(at, move |log| {
                    let lands = Event::new(crate::contextgraph::TYPE_DECISION_MADE, lands.clone());
                    log.append(STREAM, ExpectedRevision::Any, &[lands]).unwrap();
                });
                let host = Host::default();
                let opts = continuing(Some("specs/run.md"));
                AskedDriver::new(&host, &store)
                    .spawn(&agent("worker"), "", &opts, &no_emit)
                    .unwrap();

                let case = format!("claimed {claimed}, behind read {at}, {record}");
                assert_eq!(store.reads().len(), told_behind.len(), "{case}: the reads");
                let (prompt, _) = host.0.lock().unwrap().pop().unwrap();
                assert_eq!(prompt.contains("hold it"), *told, "{case}: {prompt}");
                let mark = if *told { LANDS } else { LANDS - 1 };
                assert_eq!(*host.1.lock().unwrap(), [Some(mark)], "{case}");
            }
        }
    }

    /// A read that fails, of the questions or in a run with no spec of the newest decision, launches nothing
    /// and is a store fault, which the held-run decorator and the conductor take as no launch's outcome.
    #[test]
    fn questions_that_cannot_be_read_launch_nothing() {
        let store = Store::open(":memory:").unwrap();
        let armed = AtomicBool::new(true);
        let reads = ReadsFailWhenArmed {
            inner: &store,
            armed: &armed,
        };
        let failed = store_fault(Error("event store: the run read failed".to_string())).0;
        for spec in [Some("specs/run.md"), None] {
            let host = Host::default();
            let result = AskedDriver::new(&host, &reads).spawn(
                &agent("worker"),
                "the prompt",
                &continuing(spec),
                &no_emit,
            );
            let result = result.map(|result| result.output).map_err(|e| e.0);
            let launches = host.0.lock().unwrap().len();
            assert_eq!((result, launches), (Err(failed.clone()), 0), "{spec:?}");
        }
    }
}
