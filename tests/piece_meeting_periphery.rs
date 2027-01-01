//! Periphery for spec 234's meeting on a piece: the built binary drives a piece whose panel says
//! `meeting: true`, its reviewers and its builder in stand-in sessions that stay open behind every layer
//! `rigger run` starts a session through. GIVEN what each seat says turn by turn, WHEN the operator runs
//! the project, THEN the turns are asked for in exchanges, each seat has one session, what a turn was
//! given is what the others said, what the builder changes there is answered for, gated, given to every
//! reviewer and landed, the decider is called only for what the room could not settle, `rigger status` names who
//! checked the piece, `rigger stats` says what the meetings did, and `rigger replay` holds them again from
//! the record. So it ends too where a seat's session
//! dies, where the driver does, where an operator holds the run, and where no session outlives its turn.
//! A project `rigger setup` has just set up holds such meetings, with nothing in it declared by hand.
//! `rigger validate` refuses a meeting with no builder; the panels no meeting can be held on are among
//! those `review_steps_periphery` validates.

use crate::common;
use common::cli::{
    answer_given, emit_answers, emit_answers_and_parts, emit_answers_and_system, emit_decision,
    emit_unit_proposed, hold_the_run, init_event_log, install_fake_claude, project_of_agents,
    read_run_events, run_payloads, run_rigger, run_rigger_envs, run_rigger_envs_ok, run_rigger_ok,
    run_until_refused, seed_on_the_run, status_agents, temp_project, widget_unit, write_scaffold,
    LiveCall, NO_SPEC_ITEM,
};
use common::fixtures::{
    a_harm, a_question, claiming, commit_definitions, ev_value, git_answer, git_commit_all, git_ok,
    raising, served_task, stand_in_launches, temp_git_project_with_commit, wait_until_for,
    StandInLaunch, NOTHING, QUESTION_ID, RECORD_EACH_LAUNCH, REJECT_FEATURE, WIDGET_CRITERION,
};
use common::is_running;
use common::repo::{
    critique_stub_dies, critique_stub_given, critique_stub_leaves, critique_stub_records,
    critique_stub_seat, end_critique_stub_after_each_turn, flag_value, hold_critique_turn,
    hold_critique_turns, hook_words, words_in, write_critique_stub, StubEnds, StubHold,
};

use rigger::conductor::{
    is_settle_record, unit_branch, unit_of_gate_key, META_ESCALATION_REASON, META_WORKTREE_SHA,
};
use rigger::contextgraph::TYPE_GATE_VERDICT;
use rigger::eventstore::{Event, META_REPLAY_KEY};
use rigger::ledger::{CAUSE_REJECT, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_STATUS};
use rigger::metrics::{meeting_ends, MeetingEnd};
use rigger::run::{TYPE_RUN_HELD, TYPE_RUN_RELEASED};
use rigger::spawn::{TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use rigger_conductor::prompt_surface::{
    FILES_SILENT, FILE_ON_RECORD, PRIOR_UNANSWERED, REVIEW_ANSWER, REVIEW_PART, REVIEW_PARTS,
};
use rigger_domain::agent::{CONDUCTOR_FAULT, FAULT_RECURRED};
use rigger_domain::prompt_surface::{fill, PART_MEMBERS, PART_STANDS, PART_SYSTEM, PART_WHOLE};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The reviewers of [`Met`]'s piece by role, in seat order, and its builder's seat.
const REVIEWERS: [&str; 3] = ["lens:arch", "lens:sdet", "adversary"];
const BUILDER: &str = "implementer";

/// The verdict of a decider that approves and turns down the claim [`meet`] has a reviewer make.
const APPROVES: &str = r#"{"verdict":"approve","claims_turned_down":["c-x"]}"#;

/// The status of the mark an outage of an attempt leaves, whose replay key counts the rerun it asks for.
const OUTAGE: &str = "infra-retry";

/// A turn that holds a point for the decider.
const HELD: &str = "For the decider: the fault is in the piece that landed before.";

/// The points two reviewers raise, and the builder's answer to them.
const POINT: &str = "The bound is off by one.";
const OTHER_POINT: &str = "No test covers eight.";
const ANSWER: &str = "It stands: the loop ends at seven.";

/// What an answer of the builder's in the room says a file is for.
const IS_FOR: &str = "Where the loop ends.";

/// What the gate `mended` says of a tree whose `change.rs` is broken, and what a broken and a mended one
/// hold.
const IS_BROKEN: &str = "error: change.rs is BROKEN";
const BROKEN: &str = "BROKEN\n";
const MENDED: &str = "it ends at seven\n";

/// A run of the one piece `solo`, reviewed in a meeting of the lenses `arch` and `sdet` and the adversary
/// `hunter`, whose decider is `judge`.
struct Met {
    project: tempfile::TempDir,
    /// What `rigger run` printed on stdout, and that with its stderr.
    out: String,
    output: String,
    /// The stand-in that builds and judges, which keeps every launch of the run on record.
    fake: tempfile::TempDir,
    /// The stand-in that holds the seats of the meetings.
    seats: tempfile::TempDir,
    /// The `PATH` that finds the stand-in first, and the scratch root of the run.
    path: String,
    scratch: tempfile::TempDir,
}

/// What a run of `solo` meets.
#[derive(Clone, Copy, Default)]
struct Play<'a> {
    /// The bound on attempts.
    max_retries: u32,
    /// What each seat says turn by turn over every attempt, the last of its words again; any other seat
    /// says [`NOTHING`].
    says: &'a [(&'a str, &'a [&'a str])],
    /// What the decider answers, and its first session in place of that where it is some.
    verdict: &'a str,
    first_verdict: Option<&'a str>,
    /// Whether `arch` claims as it is first seated that a question holds the piece.
    claims: bool,
    /// The type of event the log refuses, or the replay key of one, whose first holds the run and ends its
    /// driver: the log then takes them, an operator releases the run, and a second driver goes on from the
    /// record.
    refused: Option<&'a str>,
    /// The spawn the API refuses to start, or a shell pattern of several, which holds the run and ends its driver as a write the log refuses
    /// does, and is gone on from as that is.
    api_refuses: Option<&'a str>,
    /// Whether an outage is on record by then, so that the second driver has the piece at its next rerun.
    outage: bool,
    /// What a turn leaves in its tree: the seat, which of its turns over every attempt, counted from 0,
    /// the path, and what it holds.
    leaves: &'a [(&'a str, usize, &'a str, &'a str)],
    /// The files that turns of the builder's, counted as in `leaves`, tell its account again with an answer
    /// about, one that names none telling nothing. Every other turn that leaves a file tells it with an answer
    /// about each file of its tree, and one that leaves none tells nothing.
    tells: &'a [(usize, &'a [&'a str])],
    /// Whether the piece is raced by a group of two lanes.
    is_raced: bool,
    /// Whether a gate that first runs at the door is red on what the piece's first attempt built.
    is_red_at_the_door: bool,
    /// The turns a seat's session dies in ([`critique_stub_dies`]).
    dies: &'a [(&'a str, &'a [usize])],
    /// Whether every session of a seat ends by itself after each turn.
    ends_each_turn: bool,
    /// Whether a piece that landed before, `base`, wrote the account of `base.rs`, which `solo` changes too
    /// and says still holds, each of the two saying besides what the system is for.
    confirms: bool,
    /// Whether a piece that landed before, `base`, wrote `base.rs` and `more.rs`, whose functions call each
    /// other, and said what that group is for, and the builder's first turn in the room deletes `more.rs`.
    deletes: bool,
}

/// Run `solo` as `play` says.
fn meet(play: Play) -> Met {
    let mut met = set_up(play);
    met.drive();
    met
}

/// `solo` as `play` says, its run started where a write or a spawn of it is refused, and [`Met::drive`] to go on with.
fn set_up(play: Play) -> Met {
    let Play {
        max_retries,
        says,
        verdict,
        first_verdict,
        claims,
        refused,
        api_refuses,
        outage,
        leaves,
        tells,
        is_raced,
        is_red_at_the_door,
        dies,
        ends_each_turn,
        confirms,
        deletes,
    } = play;
    let lanes = if is_raced { 2 } else { 1 };
    // Its `inputs` meet no file of the piece, so only the checks that skip no gate run it.
    let (door, at_door) = match is_red_at_the_door {
        true => (
            "  door: { run: \"! grep -qs 'solo/implementer#0$' feature.rs\", kind: core, inputs: [none] }\n",
            ", door",
        ),
        false => ("", ""),
    };
    let first_verdict = first_verdict.unwrap_or(verdict);
    let seats = tempfile::tempdir().unwrap();
    let bin = seats.path().join("bin");
    let (hold, held) = (bin.join("hold-mended"), bin.join("held-mended"));
    let (hold, held) = (hold.display(), held.display());
    let (founds, needs) = match confirms || deletes {
        true => (
            "  base:\n    agent: worker\n    gates: [ok]\n    on_pass: merge\n",
            "base",
        ),
        false => ("", ""),
    };
    let builds = match confirms {
        true => format!(
            "own_account=1; echo more >> base.rs; {}",
            emit_answers_and_system("solo", &answers_in_the_room(), SYSTEM_NOW)
        ),
        false => ":".to_string(),
    };
    let founded = json!([{"path": "base.rs", "account": "It keeps the counts."}]);
    let mut founded = emit_answers_and_system("base", &founded, SYSTEM_BEFORE);
    if deletes {
        let group = json!([{"of": "group", "member": "more.rs", "account": GROUP_IS_FOR}]);
        let files = answers_about(&["base.rs", "more.rs"]);
        founded = format!(
            "echo 'pub fn count() {{ keep(); }}' > base.rs; \
             echo 'pub fn keep() {{ count(); }}' > more.rs; {} || {}",
            // Refused it would end with no account, and hold the run where this is to fail.
            emit_answers_and_parts("base", &files, &group),
            emit_answers("base", &files),
        );
    }
    let workflow = format!(
        r#"defaults:
  grounder: nop
  max_retries: {max_retries}
gates:
  ok: {{ run: "true", kind: core }}
  mended: {{ run: "if [ -e change.rs ] && [ -e '{hold}' ]; then echo $$ > '{held}'; while [ -e '{hold}' ]; do sleep 0.05; done; fi; if grep -qs BROKEN change.rs; then echo '{IS_BROKEN}'; exit 1; fi", kind: core }}
{door}stages:
{founds}  solo:
    needs: [{needs}]
    agent: worker
    gates: [ok, mended{at_door}]
    on_pass: merge
    speculation_width: {lanes}
    review: {{ meeting: true, lenses: [arch, sdet], adversary: hunter, adjudicator: judge }}
"#
    );
    let agents = ["worker", "arch", "sdet", "hunter", "judge"].map(|id| (id, "Take your part."));
    let project = project_of_agents(&agents, &workflow);
    let root = project.path();
    write_critique_stub(seats.path(), &[NOTHING]);
    for (seat, words) in says {
        critique_stub_seat(seats.path(), seat, words);
    }
    for (seat, turn, path, holds) in leaves {
        critique_stub_leaves(seats.path(), seat, *turn, path, holds);
        if *seat == BUILDER {
            critique_stub_records(seats.path(), seat, *turn, "record_account solo");
        }
    }
    for (turn, files) in tells {
        let told = match files {
            [] => ":".to_string(),
            files => emit_answers("solo", &answers_about(files)),
        };
        critique_stub_records(seats.path(), BUILDER, *turn, &told);
    }
    if deletes {
        critique_stub_records(seats.path(), BUILDER, 0, "rm more.rs");
    }
    for (seat, turns) in dies {
        critique_stub_dies(seats.path(), seat, turns);
    }
    if ends_each_turn {
        end_critique_stub_after_each_turn(seats.path(), StubEnds::Answered);
    }
    init_event_log(root);
    let claim = if claims {
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        let claim = claiming("c-x", QUESTION_ID, a_harm());
        format!(r#""$RIGGER_TEST_BIN" emit DecisionMade '{claim}' >&2"#)
    } else {
        ":".to_string()
    };
    let arms = format!(
        r#"  *"Take your part."*)
{RECORD_EACH_LAUNCH}    case "$RIGGER_SPAWN" in
    'solo/lens:arch#0~turn1') {claim} ;;
    {api_refuses})
        echo '{{"type":"assistant","message":{{"content":[]}},"error":"invalid_request"}}' >&3
        exit 1 ;;
    esac
    case "$RIGGER_SPAWN" in
{takes_its_turn}    base/implementer#*) own_account=1; echo base > base.rs; {founded} ;;
    solo/implementer#*) echo "// built by $RIGGER_SPAWN" >> feature.rs; {builds} ;;
    'solo/adjudicator#0') echo '{first_verdict}' ;;
    solo/adjudicator#*) echo '{verdict}' ;;
    *) exit 1 ;;
    esac
    ;;
"#,
        takes_its_turn = taken_by_the_seats(seats.path()),
        api_refuses = api_refuses.unwrap_or("none"),
    );
    let (fake, path) = install_fake_claude(&arms);
    let scratch = tempfile::tempdir().unwrap();
    let met = Met {
        project,
        out: String::new(),
        output: String::new(),
        fake,
        seats,
        path,
        scratch,
    };
    let (root, envs) = (met.project.path(), met.envs());
    if refused.is_some() || api_refuses.is_some() {
        let refused = refused.unwrap_or("none");
        let refused = format!("NEW.type = '{refused}' OR instr(NEW.meta, '\"{refused}\"')");
        run_until_refused(root, &refused, &envs);
        if outage {
            let mark = serde_json::json!({"id": "solo", "status": OUTAGE, "attempt": 0});
            let mark = ev_value(TYPE_UNIT_STATUS, mark);
            let key = format!("solo/{OUTAGE}#0~0");
            seed_on_the_run(root, mark.with_meta(META_REPLAY_KEY, &key));
        }
    }
    met
}

/// The `case` over the running spawn by which an arm of [`install_fake_claude`] leaves each turn of `solo`'s
/// meeting to the seats' stand-in under `seats`. That one reads the messages that follow the first and
/// prints its own frames, so the arm ends as it, by an `exec`: the session ends when and as it does.
fn taken_by_the_seats(seats: &Path) -> String {
    format!(
        r#"    *'~turn'*)
        seat=${{RIGGER_SPAWN#solo/}}
        mkfifo "$here/messages.$$"
        exec 4<&0
        {{ printf '%s\n' "$first"; cat; }} <&4 >"$here/messages.$$" 2>/dev/null 3>&- 4<&- &
        export RIGGER_TEST_TURN="$RIGGER_SPAWN"
        export RIGGER_SPAWN="meeting/seat:${{seat%%#*}}#0"
        exec '{seats}' "$@" <"$here/messages.$$" >&3 3>&- 4<&- ;;
"#,
        seats = seats.join("bin/claude").display()
    )
}

impl Met {
    /// The environment that puts the stand-in first and the run's scratch where it is thrown away.
    fn envs(&self) -> [(&str, &str); 2] {
        common::cli::fake_claude_env(&self.path, self.scratch.path())
    }

    /// Drive the run to its end.
    fn drive(&mut self) {
        let (out, err, _) = run_rigger_envs(self.project.path(), &["run"], &self.envs());
        self.ended(out, &err);
    }

    /// Keep what the driver that ended printed.
    fn ended(&mut self, out: String, err: &str) {
        self.output = format!("stderr:\n{err}\nstdout:\n{out}");
        self.out = out;
    }

    /// Start a driver of the run, and wait until the turn of a seat, or the gate, that `hold` stops is at
    /// work and the words of every turn of `others` are on record.
    fn drive_until(&self, hold: &StubHold, others: &[String]) -> LiveCall {
        let call = LiveCall::start(self.project.path(), &["run"], &self.envs());
        hold.await_held();
        self.await_spoken(others);
        call
    }

    /// Wait until the words of every turn of `turns` are on record.
    fn await_spoken(&self, turns: &[String]) {
        let spoken = || {
            let said = run_payloads(self.project.path(), TYPE_SPAWN_RESULT);
            turns
                .iter()
                .all(|id| said.iter().any(|of| of["id"] == **id))
        };
        assert!(wait_until_for(2400, spoken), "{turns:?} are on record");
    }

    fn launches(&self) -> PathBuf {
        self.fake.path().join("bin").join("launches")
    }

    /// The id of every spawn the run asked for, in order.
    fn asked(&self) -> Vec<String> {
        let requests = run_payloads(self.project.path(), TYPE_SPAWN_REQUESTED);
        let id = |request: serde_json::Value| request["id"].as_str().unwrap().to_string();
        requests.into_iter().map(id).collect()
    }

    /// Every spawn a session was started as, sorted.
    fn started(&self) -> Vec<String> {
        let launches = stand_in_launches(&self.launches());
        launches.into_iter().map(|launch| launch.spawn).collect()
    }

    /// The value of `flag` among the arguments the session of `spawn` was started with.
    fn flag(&self, spawn: &str, flag: &str) -> String {
        let launches = stand_in_launches(&self.launches());
        let launch = launches.iter().find(|launch| launch.spawn == spawn);
        flag_value(&launch.expect(spawn).argv, flag).to_string()
    }

    /// Each session started, by the spawn it was started as, with the spawn that began the session it
    /// continued, empty where it began its own; sorted.
    fn sessions(&self) -> Vec<(String, String)> {
        let launches = stand_in_launches(&self.launches());
        let named = |argv: &[String], flag: &str| {
            let at = argv.iter().position(|arg| arg == flag);
            at.map(|at| argv[at + 1].clone())
        };
        let began = |session: &String| {
            let of = |launch: &&StandInLaunch| {
                named(&launch.argv, "--session-id").as_ref() == Some(session)
            };
            let began = launches.iter().find(of);
            began.map_or(format!("no launch began {session}"), |of| of.spawn.clone())
        };
        let sessions = launches.iter().map(|launch| {
            let continued = named(&launch.argv, "--resume");
            (
                launch.spawn.clone(),
                continued.as_ref().map(began).unwrap_or_default(),
            )
        });
        sessions.collect()
    }

    /// Whether the run ended with the piece landed.
    fn landed(&self) -> bool {
        self.out.contains("done: every unit integrated")
    }

    /// The cause of each attempt the piece was charged for.
    fn charged(&self) -> Vec<String> {
        let failed = run_payloads(self.project.path(), TYPE_UNIT_FAILED);
        let cause = |failed: &serde_json::Value| failed["cause"].as_str().unwrap().to_string();
        failed.iter().map(cause).collect()
    }

    /// What `path` holds at `revision`, without its last line break; `None` where it is not there.
    fn holds(&self, revision: &str, path: &str) -> Option<String> {
        git_answer(
            self.project.path(),
            &["show", &format!("{revision}:{path}")],
        )
    }

    /// Each gate that ran on the piece's own tree and each spawn asked for, in the order of the record, which shows that no
    /// reviewer was at work while the builder was.
    fn told(&self) -> Vec<String> {
        // Not the settling of a run of gates, nor the gates of the merged tree.
        let is_the_pieces = |event: &Event| {
            let key = event.meta.get(META_REPLAY_KEY);
            !is_settle_record(event) && key.and_then(|key| unit_of_gate_key(key)) == Some("solo")
        };
        let mut at_work: Vec<String> = Vec::new();
        let mut told = Vec::new();
        for event in read_run_events(self.project.path()) {
            let said = || serde_json::from_slice::<serde_json::Value>(&event.data).unwrap();
            let id = || said()["id"].as_str().unwrap().to_string();
            match event.type_.as_str() {
                TYPE_GATE_VERDICT if is_the_pieces(&event) => {
                    let (gate, passed) = (said()["gate"].clone(), said()["pass"] == true);
                    let ended = if passed { "green" } else { "red" };
                    told.push(format!("{} {ended}", gate.as_str().unwrap()));
                }
                TYPE_SPAWN_REQUESTED => {
                    let id = id();
                    let is_builder = |id: &String| id.contains(BUILDER);
                    let alone = match is_builder(&id) {
                        true => at_work.is_empty(),
                        false => !at_work.iter().any(is_builder),
                    };
                    assert!(alone, "{id} was asked with {at_work:?} at work");
                    at_work.push(id.clone());
                    told.push(id);
                }
                TYPE_SPAWN_RESULT => {
                    let id = id();
                    at_work.retain(|other| *other != id);
                }
                _ => {}
            }
        }
        told
    }

    /// The commit the piece was approved at.
    fn approved(&self) -> String {
        let events = read_run_events(self.project.path());
        let reviewed = events.iter().find(|event| {
            let said = || serde_json::from_slice::<serde_json::Value>(&event.data).unwrap();
            event.type_ == TYPE_UNIT_STATUS && said()["status"] == "reviewed"
        });
        reviewed.expect("it was approved").meta[META_WORKTREE_SHA].clone()
    }
}

/// What an account of `solo` answers about each of `files`.
fn answers_about(files: &[&str]) -> Value {
    let answer = |path: &&str| json!({"path": path, "account": IS_FOR});
    files.iter().map(answer).collect()
}

/// What the builder of a piece that [`Play::confirms`] answers about the two files it changed.
fn answers_in_the_room() -> Value {
    json!([
        {"path": "feature.rs", "account": IS_FOR},
        {"path": "base.rs", "holds": true},
    ])
}

/// What the piece `base` says the system is for, and then the builder of `solo`.
const SYSTEM_BEFORE: &str = "It counts.";
const SYSTEM_NOW: &str = "It counts to seven.";

/// What the piece `base` says the group of its two files is for, where the builder of `solo` deletes one.
const GROUP_IS_FOR: &str = "It counts and keeps the count.";

/// The id of the turn `turn` of `seat` at `attempt`.
fn turn(seat: &str, attempt: u32, turn: u32) -> String {
    format!("solo/{seat}#{attempt}~turn{turn}")
}

/// GIVEN what each seat says, WHEN the run is driven, THEN the piece lands uncharged: every reviewer is
/// asked in each exchange and the builder alone between two, each seat's turns are in the one session it
/// had, the builder's going on from the one that built the piece, and the decider is called once, given
/// the conversation, where a point is held for it, where one is raised through all eight asks, whose last
/// the builder answered, or where a claim waits; and else never, the reviewers named in its place.
#[test]
fn a_piece_lands_once_its_meeting_settles_or_its_decider_approves_what_is_left() {
    struct Row<'a> {
        name: &'a str,
        says: &'a [(&'a str, &'a [&'a str])],
        /// How many times every reviewer is asked, and how many times the builder answers.
        asked: u32,
        answered: u32,
        claims: bool,
        /// The words the decider is given, in order, where it is called.
        decided_on: Option<&'a [&'a str]>,
    }
    let answers = [
        "Answer one.",
        "Answer two.",
        "Answer three.",
        "Answer four.",
        "Answer five.",
        "Answer six.",
        "Answer seven.",
        "Answer eight.",
    ];
    let rows = [
        Row {
            name: "nothing to add at once",
            says: &[],
            asked: 1,
            answered: 0,
            claims: false,
            decided_on: None,
        },
        Row {
            name: "a point the builder answers",
            says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
            asked: 2,
            answered: 1,
            claims: false,
            decided_on: None,
        },
        Row {
            name: "a point held once it is answered",
            says: &[("lens:arch", &[POINT, HELD]), (BUILDER, &[ANSWER])],
            asked: 2,
            answered: 1,
            claims: false,
            decided_on: Some(&[POINT, ANSWER, HELD]),
        },
        Row {
            name: "a point raised through every answer",
            says: &[("adversary", &[POINT]), (BUILDER, &answers)],
            asked: 8,
            answered: 8,
            claims: false,
            decided_on: Some(&[
                POINT, answers[0], answers[1], answers[2], answers[3], answers[4], answers[5],
                answers[6], answers[7],
            ]),
        },
        Row {
            name: "a claim, with nothing to add",
            says: &[],
            asked: 1,
            answered: 0,
            claims: true,
            decided_on: Some(&[]),
        },
    ];
    let builds = "solo/implementer#0".to_string();
    let decides = "solo/adjudicator#0".to_string();
    for row in rows {
        let name = row.name;
        let met = meet(Play {
            max_retries: 3,
            says: row.says,
            verdict: APPROVES,
            claims: row.claims,
            ..Play::default()
        });
        let output = &met.output;
        assert_eq!(
            (met.landed(), met.charged()),
            (true, vec![]),
            "{name}: {output}"
        );

        let mut asked = vec![builds.clone()];
        for n in 1..=row.asked {
            asked.extend(REVIEWERS.map(|seat| turn(seat, 0, n)));
            asked.extend((n <= row.answered).then(|| turn(BUILDER, 0, n)));
        }
        let mut started = vec![builds.clone()];
        started.extend(REVIEWERS.map(|seat| turn(seat, 0, 1)));
        if row.answered > 0 {
            started.push(turn(BUILDER, 0, 1));
            assert_eq!(
                met.flag(&turn(BUILDER, 0, 1), "--resume"),
                met.flag(&builds, "--session-id"),
                "{name}: the builder answers in the session that built the piece"
            );
        }
        if row.decided_on.is_some() {
            asked.push(decides.clone());
            started.push(decides.clone());
        }
        started.sort();
        assert_eq!(met.asked(), asked, "{name}: who was asked when; {output}");
        assert_eq!(
            met.started(),
            started,
            "{name}: the sessions started; {output}"
        );

        if let Some(words) = row.decided_on {
            let given = served_task(&met.launches(), &decides);
            let known = [&[POINT, HELD, ANSWER][..], &answers].concat();
            assert_eq!(words_in(&given, &known), words, "{name}: {given}");
        }
        let checked = match row.decided_on {
            Some(_) => "judge",
            None => "arch, sdet, hunter",
        };
        let status = run_rigger_ok(met.project.path(), &["status"]);
        let line =
            format!("the run's closing account: that of its one piece, solo, checked by {checked}");
        assert!(
            status.lines().any(|said| said == line),
            "{name}: {line}\nin:\n{status}"
        );
    }
}

/// GIVEN a piece whose builder answered for the two files it changed, saying of one that the account an
/// earlier piece wrote still holds, WHEN its meeting goes to the decider, THEN every reviewer as it is seated
/// and the decider are given both answers, and beneath the one that confirms an account that account.
#[test]
fn every_seat_and_the_decider_are_given_each_answer_and_the_account_one_confirms() {
    let met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[HELD])],
        verdict: APPROVES,
        confirms: true,
        ..Play::default()
    });
    assert_eq!(
        (met.landed(), met.charged()),
        (true, vec![]),
        "{}",
        met.output
    );
    let holds = [
        ("path", "base.rs"),
        ("key", "holds"),
        ("words", ""),
        ("account", ""),
    ];
    let holds = fill(REVIEW_ANSWER, &holds);
    let written = answer_given("feature.rs", IS_FOR);
    let seated = |seat| (seat, critique_stub_given(met.seats.path(), seat, 0));
    let decides = (
        "the decider",
        served_task(&met.launches(), "solo/adjudicator#0"),
    );
    for (who, given) in REVIEWERS.map(seated).into_iter().chain([decides]) {
        assert_eq!(given.matches(&written).count(), 1, "{who}: {given}");
        let (_, account) = given.split_once(&holds).expect(&given);
        let account = account.lines().next().unwrap();
        assert!(account.contains("It keeps the counts."), "{who}: {account}");
    }
}

/// GIVEN a piece whose builder says what the system is for, as an earlier piece of its run did, WHEN its
/// meeting goes to the decider, THEN every reviewer as it is seated and the decider are given what it wrote
/// and, as what is on record, the earlier piece's.
#[test]
fn every_seat_and_the_decider_are_given_what_the_parts_of_the_project_are_for() {
    let met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[HELD])],
        verdict: APPROVES,
        confirms: true,
        ..Play::default()
    });
    assert!(met.landed(), "{}", met.output);
    let stands = [("account", PART_STANDS), ("words", SYSTEM_BEFORE)];
    let told = format!("  {}\n", fill(PART_WHOLE, &stands));
    let on_record = fill(FILE_ON_RECORD, &[("path", PART_SYSTEM), ("told", &told)]);
    let written = [
        ("unit", "solo"),
        ("part", PART_SYSTEM),
        ("words", SYSTEM_NOW),
    ];
    let written = fill(REVIEW_PART, &written);
    let expected = fill(
        REVIEW_PARTS,
        &[("written", &written), ("parts", &on_record)],
    );
    let seated = |seat| (seat, critique_stub_given(met.seats.path(), seat, 0));
    let decides = (
        "the decider",
        served_task(&met.launches(), "solo/adjudicator#0"),
    );
    for (who, given) in REVIEWERS.map(seated).into_iter().chain([decides]) {
        assert_eq!(
            given.matches(&expected).count(),
            1,
            "{who}: {expected}\nin\n{given}"
        );
    }
}

/// GIVEN a piece whose reviewers were seated while it touched no part that has an account, WHEN its builder
/// deletes in the room a file of a group an earlier piece of the run made and wrote of, about which it owes no
/// answer, THEN every reviewer is given that group's account as it is asked again, and was not before.
#[test]
fn a_file_the_builder_deletes_in_its_meeting_brings_the_account_of_its_group() {
    let met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
        verdict: APPROVES,
        deletes: true,
        ..Play::default()
    });
    assert_eq!(
        (met.landed(), met.charged()),
        (true, vec![]),
        "{}",
        met.output
    );
    assert_eq!(met.holds("rigger/item/spec", "more.rs"), None);
    let stands = [("account", PART_STANDS), ("words", GROUP_IS_FOR)];
    let stands = fill(PART_WHOLE, &stands);
    let fits = fill(
        PART_MEMBERS,
        &[("written", "4"), ("here", "2"), ("others", "0")],
    );
    for seat in REVIEWERS {
        let [before, after] = [0, 1].map(|n| critique_stub_given(met.seats.path(), seat, n));
        assert!(!before.contains(&stands), "{seat}: {before}");
        assert_eq!(after.matches(&stands).count(), 1, "{seat}: {after}");
        assert_eq!(after.matches(&fits).count(), 1, "{seat}: {after}");
    }
}

/// GIVEN two reviewers that each raise a point of their own at once, WHEN the run is driven, THEN the
/// builder is given both in the one message it is asked with, each reviewer is given its answer beside
/// what the others said and not its own words again, and no reviewer was given another's words before.
#[test]
fn the_builder_is_given_every_point_at_once_and_each_reviewer_the_others_with_its_answer() {
    let says: &[(&str, &[&str])] = &[
        ("lens:arch", &[POINT, NOTHING]),
        ("lens:sdet", &[OTHER_POINT, NOTHING]),
        (BUILDER, &[ANSWER]),
    ];
    let met = meet(Play {
        max_retries: 3,
        says,
        verdict: APPROVES,
        ..Play::default()
    });
    assert!(met.landed(), "{}", met.output);
    let known = [POINT, OTHER_POINT, ANSWER];
    // (the seat, which of its turns, what it was given of what was said)
    let turns: [(&str, usize, &[&str]); 7] = [
        ("lens:arch", 0, &[]),
        ("lens:sdet", 0, &[]),
        ("adversary", 0, &[]),
        (BUILDER, 0, &[POINT, OTHER_POINT]),
        ("lens:arch", 1, &[OTHER_POINT, ANSWER]),
        ("lens:sdet", 1, &[POINT, ANSWER]),
        ("adversary", 1, &[POINT, OTHER_POINT, ANSWER]),
    ];
    for (seat, n, expected) in turns {
        let given = critique_stub_given(met.seats.path(), seat, n);
        // The two points are recorded in whichever order their turns ended.
        let mut words = words_in(&given, &known);
        words.sort_by_key(|said| known.iter().position(|of| of == said));
        assert_eq!(words, expected, "{seat}, turn {n}: {given}");
    }
    let asked = met.asked();
    let judged = asked.iter().filter(|id| id.contains("adjudicator"));
    assert_eq!(judged.count(), 0, "{asked:?}");
}

/// GIVEN a builder that answers a point by changing a file, WHEN the run is driven, THEN every gate of the
/// piece runs on the change before any reviewer is asked: a red one goes back to the builder alone, in its
/// open session and with what the gate said, until a change turns it green, uncharged, or its eight asks
/// are spent, which fails the attempt on that gate with no decider called. Every reviewer, one that had
/// nothing to add too, is then given the change at the commit that is approved and lands, and what a
/// reviewer left in the tree, before the builder worked there and after, does not land. So it is where the
/// log refused the mark that starts the gates on the change, or the one that says they are green on it, and
/// a second driver goes on from the record: the change is not put back, nor is a gate run on it twice.
#[test]
fn what_the_builder_changes_is_gated_then_given_to_every_reviewer_and_lands() {
    let left = |turn, holds| (BUILDER, turn, "change.rs", holds);
    let probe = |seat, turn| (seat, turn, "probe.rs", "a probe\n");
    let (early, late) = (probe("lens:sdet", 0), probe("adversary", 1));
    // (what the turns leave, whether `mended` is green after each turn of the builder's that changed the
    // tree, the turns the builder takes, the mark the log refuses at first)
    let green = || vec![early, left(0, MENDED), late];
    let rows = [
        (green(), vec![true], 1, None),
        (green(), vec![true], 1, Some("solo/checks-start#0~turn1")),
        (
            green(),
            vec![true],
            1,
            Some("solo/review-round-start#0~turn1"),
        ),
        (
            vec![early, left(0, BROKEN), left(1, MENDED), late],
            vec![false, true],
            2,
            None,
        ),
        (vec![early, left(0, BROKEN)], vec![false], 8, None),
    ];
    for (leaves, gated, answers, refused) in rows {
        let met = meet(Play {
            max_retries: 1,
            says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
            verdict: APPROVES,
            leaves: &leaves,
            refused,
            ..Play::default()
        });
        let is_mended = gated.last() == Some(&true);
        let output = format!("{leaves:?}, refused: {refused:?}: {}", met.output);
        let charged = match is_mended {
            true => vec![],
            false => vec!["gate:mended".to_string()],
        };
        assert_eq!(
            (met.landed(), met.charged()),
            (is_mended, charged),
            "{output}"
        );

        let builds = format!("solo/{BUILDER}#0");
        let ran = |passed: bool| {
            let mended = if passed { "mended green" } else { "mended red" };
            ["ok green", mended].map(String::from)
        };
        let mut told = vec![builds.clone()];
        told.extend(ran(true));
        told.extend(REVIEWERS.map(|seat| turn(seat, 0, 1)));
        for n in 1..=answers {
            told.push(turn(BUILDER, 0, n));
            // A turn that left the tree as it was has no gate run again.
            told.extend(
                gated
                    .get(n as usize - 1)
                    .into_iter()
                    .flat_map(|passed| ran(*passed)),
            );
        }
        if is_mended {
            told.extend(REVIEWERS.map(|seat| turn(seat, 0, 2)));
        }
        assert_eq!(met.told(), told, "{output}");
        let of_the_builder = met.started().into_iter().filter(|id| id.contains(BUILDER));
        assert_eq!(
            of_the_builder.collect::<Vec<_>>(),
            [builds, turn(BUILDER, 0, 1)],
            "{output}"
        );

        for n in 0..answers as usize {
            let given = critique_stub_given(met.seats.path(), BUILDER, n);
            assert_eq!(given.contains(IS_BROKEN), n > 0, "turn {n}: {given}");
        }
        let landed = ["change.rs", "probe.rs"].map(|path| met.holds(NO_SPEC_ITEM, path));
        let change = is_mended.then(|| MENDED.trim().to_string());
        assert_eq!(landed, [change.clone(), None], "what landed: {output}");
        if !is_mended {
            let failed = run_payloads(met.project.path(), TYPE_UNIT_FAILED);
            let evidence = serde_json::json!([format!("mended: FAIL\n{IS_BROKEN}")]);
            assert_eq!(failed[0]["gate_evidence"], evidence, "{output}");
            continue;
        }
        let approved = met.approved();
        assert_eq!(met.holds(&approved, "change.rs"), change, "{output}");
        let is_in = ["merge-base", "--is-ancestor", &approved, NO_SPEC_ITEM];
        git_ok(met.project.path(), &is_in);
        for seat in REVIEWERS {
            let given = critique_stub_given(met.seats.path(), seat, 1);
            for told in [&format!("..{approved}"), "+it ends at seven", ANSWER] {
                assert!(given.contains(told), "{seat}: {told} is not in {given}");
            }
            assert!(!given.contains("BROKEN"), "{seat} was given {given}");
        }
    }
}

/// GIVEN a builder that changes files in its meeting, of a piece built alone or by the first of two lanes,
/// WHEN the run is driven, THEN each file its account has no answer for is asked of it alone, before any gate
/// runs or any reviewer is asked, and again while it records nothing, one it answered before and no longer
/// does included; once it answers for every one the gates run, every reviewer is given the new answers and the
/// piece lands with no attempt charged. One that changes a test alone is asked nothing. Where it never answers
/// no gate runs: the attempt fails naming the file, or its lane loses and the other lands.
#[test]
fn a_file_the_builder_changes_in_its_meeting_is_answered_for_before_any_gate_or_reviewer() {
    const ALL: &[&str] = &["feature.rs", "other.rs", "change.rs"];
    const CHANGE: &[&str] = &["change.rs"];
    const NO_FILE: &[&str] = &[];
    struct Row<'a> {
        name: &'a str,
        leaves: &'a [&'a str],
        /// The files each turn of the builder's answers for, one that names none recording nothing.
        tells: &'a [&'a [&'a str]],
        /// The files each of those turns is asked about.
        asked_about: &'a [&'a [&'a str]],
        is_answered: bool,
    }
    let rows = [
        Row {
            name: "one file its account answers and one it does not",
            leaves: &["change.rs", "other.rs"],
            tells: &[&["feature.rs", "other.rs"], ALL],
            asked_about: &[&[], CHANGE],
            is_answered: true,
        },
        Row {
            name: "a reply that records nothing",
            leaves: CHANGE,
            tells: &[&[], &[], ALL],
            asked_about: &[&[], CHANGE, CHANGE],
            is_answered: true,
        },
        Row {
            name: "an account told again without an earlier answer",
            leaves: CHANGE,
            tells: &[CHANGE, ALL],
            asked_about: &[&[], &["feature.rs"]],
            is_answered: true,
        },
        Row {
            name: "a test alone",
            leaves: &["tests/ends.rs"],
            tells: &[&[]],
            asked_about: &[&[]],
            is_answered: true,
        },
        Row {
            name: "never answered",
            leaves: CHANGE,
            tells: &[NO_FILE; 8],
            asked_about: &[&[], CHANGE, CHANGE, CHANGE, CHANGE, CHANGE, CHANGE, CHANGE],
            is_answered: false,
        },
    ];
    for (row, is_raced) in rows.iter().flat_map(|row| [(row, false), (row, true)]) {
        let leaves = row.leaves.iter().map(|path| (BUILDER, 0, *path, MENDED));
        let leaves: Vec<_> = leaves.collect();
        let tells: Vec<_> = row.tells.iter().copied().enumerate().collect();
        let met = meet(Play {
            max_retries: 1,
            says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
            verdict: APPROVES,
            leaves: &leaves,
            tells: &tells,
            is_raced,
            ..Play::default()
        });
        let output = format!("{}, raced: {is_raced}: {}", row.name, met.output);
        let charged = match row.is_answered || is_raced {
            true => vec![],
            false => vec!["unanswered".to_string()],
        };
        let lands = charged.is_empty();
        assert_eq!((met.landed(), met.charged()), (lands, charged), "{output}");

        let turns = 1..=row.tells.len() as u32;
        let mut expected = reviewers(1);
        expected.extend(turns.map(|n| turn(BUILDER, 0, n)));
        if row.is_answered {
            expected.extend([green(), reviewers(2)].concat());
        }
        let told = met.told();
        let seated = turn("lens:arch", 0, 1);
        let met_at = told.iter().position(|id| *id == seated);
        let mut told = told[met_at.expect(&output)..].to_vec();
        if is_raced && !row.is_answered {
            // The other lane's gates and meeting follow.
            let others = told.split_off(expected.len());
            assert_eq!(others[..2], green(), "{output}");
            assert_eq!(others[2], turn("lens:arch", 1, 1), "{output}");
        }
        assert_eq!(told, expected, "{output}");

        for (n, files) in row.asked_about.iter().enumerate() {
            let given = critique_stub_given(met.seats.path(), BUILDER, n);
            assert_eq!(asked_about(&given), *files, "turn {n}: {given}: {output}");
        }
        for path in ["change.rs", "other.rs", "tests/ends.rs"] {
            let lands = row.is_answered && row.leaves.contains(&path);
            let has_landed = met.holds(NO_SPEC_ITEM, path).is_some();
            assert_eq!(has_landed, lands, "{path}: {output}");
        }
        if row.is_answered {
            for seat in REVIEWERS {
                let given = critique_stub_given(met.seats.path(), seat, 1);
                for path in *row.tells.last().unwrap() {
                    let answer = answer_given(path, IS_FOR);
                    assert!(given.contains(&answer), "{seat}: {path} in {given}");
                }
            }
        } else if !is_raced {
            let failed = run_payloads(met.project.path(), TYPE_UNIT_FAILED);
            assert_eq!(failed[0]["unanswered"], json!(CHANGE), "{output}");
        }
    }
}

/// GIVEN a piece each of whose two lanes' builders changes a file in its meeting and never answers for it, WHEN
/// the run escalates it, at once or once a second driver met the lanes again, THEN nothing lands, each builder
/// was asked its eight times and no more, and the reason the operator reads gives each lane's file and nothing
/// else.
#[test]
fn a_piece_whose_every_lanes_builder_never_answers_in_its_meeting_escalates_naming_each_file() {
    let silent: Vec<(usize, &[&str])> = (0..16).map(|n| (n, &[][..])).collect();
    for refused in [None, Some(TYPE_UNIT_ESCALATED)] {
        let met = meet(Play {
            max_retries: 1,
            says: &[("lens:arch", &[POINT]), (BUILDER, &[ANSWER])],
            leaves: &[
                (BUILDER, 0, "lane0.rs", "of lane 0\n"),
                (BUILDER, 8, "lane1.rs", "of lane 1\n"),
            ],
            tells: &silent,
            is_raced: true,
            refused,
            ..Play::default()
        });
        let output = format!("refused: {refused:?}: {}", met.output);
        assert_eq!((met.landed(), met.charged()), (false, vec![]), "{output}");
        let mut answers = met.asked();
        answers.retain(|id| id.contains(BUILDER) && id.contains("~turn"));
        let of_lane = |lane| (1..=8).map(move |n| turn(BUILDER, lane, n));
        let eight_each: Vec<String> = of_lane(0).chain(of_lane(1)).collect();
        assert_eq!(answers, eight_each, "{output}");

        let events = read_run_events(met.project.path());
        let escalated = events.iter().filter(|e| e.type_ == TYPE_UNIT_ESCALATED);
        let reasons: Vec<&str> = escalated
            .map(|e| e.meta[META_ESCALATION_REASON].as_str())
            .collect();
        assert_eq!(reasons.len(), 1, "{reasons:?}: {output}");
        let of_the_lanes: Vec<[bool; 2]> = reasons[0]
            .split("; ")
            .map(|why| ["lane0.rs", "lane1.rs"].map(|path| why.contains(path)))
            .collect();
        assert_eq!(of_the_lanes, [[true, false], [false, true]], "{reasons:?}");
    }
}

/// GIVEN a piece handed to the operator since its builder never answered for a file in its meeting, WHEN the
/// operator resumes it and another driver runs it, THEN the next attempt's builder is told that file from the
/// record, and the piece lands with the change once its hand-back answers for it.
#[test]
fn a_piece_resumed_after_an_unanswered_file_tells_its_next_builder_which_and_lands() {
    let silent: Vec<(usize, &[&str])> = (0..8).map(|n| (n, &[][..])).collect();
    let mut met = meet(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
        leaves: MENDS,
        tells: &silent,
        ..Play::default()
    });
    let charged = vec!["unanswered".to_string()];
    let ended = (met.landed(), met.charged());
    assert_eq!(ended, (false, charged.clone()), "{}", met.output);

    run_rigger_ok(met.project.path(), &["resume-unit", "solo"]);
    met.drive();
    let output = &met.output;
    assert_eq!((met.landed(), met.charged()), (true, charged), "{output}");
    let rebuilt = served_task(&met.launches(), "solo/implementer#1");
    let told = fill(PRIOR_UNANSWERED, &[("files", "change.rs")]);
    assert!(rebuilt.contains(told.trim()), "{told} is not in {rebuilt}");
    let change = met.holds(NO_SPEC_ITEM, "change.rs");
    assert_eq!(change.as_deref(), Some(MENDED.trim()), "{output}");
}

/// GIVEN a gate that commits a file of its own to the piece once its builder handed it over, WHEN that builder
/// next speaks in the meeting, changing nothing, THEN it is asked for that file alone before any reviewer is
/// asked again, and the piece lands once it answers.
#[test]
fn a_file_a_gate_changed_after_the_hand_back_is_asked_for_at_the_builders_next_turn() {
    let mut met = set_up(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
        tells: &[(1, &["feature.rs", "written.rs"])],
        ..Play::default()
    });
    let workflow = met.project.path().join(".rigger/workflow.yml");
    let declared = std::fs::read_to_string(&workflow).unwrap();
    let writes = "[ -e written.rs ] || { echo one > written.rs; git add written.rs; git commit -qm written; }";
    let writing = declared.replace(r#"run: "true""#, &format!(r#"run: "{writes}""#));
    assert_ne!(writing, declared, "the gate writes");
    std::fs::write(&workflow, writing).unwrap();
    commit_definitions(met.project.path());
    met.drive();

    let output = &met.output;
    assert_eq!((met.landed(), met.charged()), (true, vec![]), "{output}");
    let told = [
        vec![format!("solo/{BUILDER}#0")],
        green(),
        reviewers(1),
        vec![turn(BUILDER, 0, 1), turn(BUILDER, 0, 2)],
        reviewers(2),
    ]
    .concat();
    assert_eq!(met.told(), told, "{output}");
    for (n, files) in [(0, &[][..]), (1, &["written.rs"])] {
        let given = critique_stub_given(met.seats.path(), BUILDER, n);
        assert_eq!(asked_about(&given), files, "turn {n}: {given}");
    }
}

/// The files the message `given` to a builder in its meeting names as left with no answer that fits.
fn asked_about(given: &str) -> Vec<&str> {
    let (opens, _) = FILES_SILENT.split_once("{files}").unwrap();
    let Some((_, told)) = given.split_once(opens.trim_start()) else {
        return Vec::new();
    };
    let of_the_files = told.lines().take_while(|line| line.starts_with(['-', ' ']));
    of_the_files
        .filter_map(|line| line.strip_prefix("- "))
        .collect()
}

/// GIVEN a decider that rejects a piece whose reviewer kept its point through all eight asks, WHEN the run is
/// driven, THEN each reviewer of the next meeting is given what the piece changed since it was last asked:
/// what the builder left in its eighth answer, after which no reviewer was asked, and not what it left in
/// its first, which they have read.
#[test]
fn the_next_meeting_gives_every_reviewer_the_change_none_was_asked_on() {
    let points = [&[POINT; 8][..], &[NOTHING]].concat();
    // (the answer that leaves the change, counted from 0, whether a reviewer was asked after it)
    for (answer, is_read) in [(0, true), (7, false)] {
        let met = meet(Play {
            max_retries: 2,
            says: &[("lens:arch", &points), (BUILDER, &[ANSWER])],
            verdict: REJECT_FEATURE,
            leaves: &[(BUILDER, answer, "change.rs", MENDED)],
            ..Play::default()
        });
        let output = format!("left by answer {answer}: {}", met.output);
        let charged = vec![CAUSE_REJECT.to_string()];
        assert_eq!((met.landed(), met.charged()), (true, charged), "{output}");
        let change = Some(MENDED.trim().to_string());
        assert_eq!(met.holds(NO_SPEC_ITEM, "change.rs"), change, "{output}");
        for seat in REVIEWERS {
            let given = critique_stub_given(met.seats.path(), seat, 8);
            // (a line a commit of the piece adds, whether the seat is given it)
            for (line, is_given) in [
                ("+it ends at seven", !is_read),
                ("+// built by solo/implementer#1", true),
                ("+// built by solo/implementer#0", false),
            ] {
                let name = format!("left by answer {answer}, {seat}: {line}");
                assert_eq!(given.contains(line), is_given, "{name} in {given}");
            }
        }
    }
}

/// GIVEN a piece raced by two lanes, whose first is sent back by its decider, WHEN the run is driven, THEN
/// each lane's builder answers in the session that built it and in its own tree, asked as it stops
/// whether that tree can be committed to its own lane's branch, as no reviewer is; and what the second
/// lane's builder changed lands, nothing of the first's with it.
#[test]
fn each_lanes_builder_answers_in_its_own_tree_and_one_lane_lands() {
    let met = meet(Play {
        max_retries: 1,
        says: &[
            ("lens:arch", &[POINT, HELD, POINT, NOTHING]),
            (BUILDER, &[ANSWER]),
        ],
        verdict: APPROVES,
        first_verdict: Some(REJECT_FEATURE),
        leaves: &[
            (BUILDER, 0, "lane0.rs", "of lane 0\n"),
            (BUILDER, 1, "lane1.rs", "of lane 1\n"),
        ],
        is_raced: true,
        ..Play::default()
    });
    let output = &met.output;
    assert_eq!((met.landed(), met.charged()), (true, vec![]), "{output}");
    let landed = ["lane0.rs", "lane1.rs"].map(|path| met.holds(NO_SPEC_ITEM, path));
    assert_eq!(landed, [None, Some("of lane 1".to_string())], "{output}");
    let asked = met.asked();
    let judged = asked.iter().filter(|id| id.contains("adjudicator"));
    assert_eq!(judged.collect::<Vec<_>>(), ["solo/adjudicator#0"]);

    let launches = stand_in_launches(&met.launches());
    let cwd = |spawn: &str| {
        let launch = launches.iter().find(|launch| launch.spawn == spawn);
        launch.expect(spawn).cwd.clone()
    };
    // The branch a session is asked about as it stops, `None` where it is asked nothing.
    let commits_to = |spawn: &str| {
        let settings = met.flag(spawn, "--settings");
        let settings: serde_json::Value = serde_json::from_str(&settings).unwrap();
        let asks = !settings["hooks"]["Stop"].is_null();
        asks.then(|| flag_value(&hook_words(&settings, "Stop")[0].1, "--branch").to_string())
    };
    let trees = [0, 1].map(|lane| {
        let (builds, answers) = (format!("solo/{BUILDER}#{lane}"), turn(BUILDER, lane, 1));
        assert_eq!(
            met.flag(&answers, "--resume"),
            met.flag(&builds, "--session-id"),
            "lane {lane}'s builder answers in the session that built it"
        );
        let (tree, branch) = (cwd(&builds), commits_to(&builds).expect("it builds"));
        assert!(branch.starts_with(&unit_branch("solo")), "{branch}");
        assert_eq!(
            (cwd(&answers), commits_to(&answers)),
            (tree.clone(), Some(branch.clone())),
            "lane {lane}'s builder"
        );
        for seat in REVIEWERS {
            let reviews = turn(seat, lane, 1);
            assert_eq!(
                (cwd(&reviews), commits_to(&reviews)),
                (tree.clone(), None),
                "{reviews}"
            );
        }
        (tree, branch)
    });
    assert_ne!(trees[0].0, trees[1].0, "each lane has its own tree");
    assert_ne!(trees[0].1, trees[1].1, "each lane has its own branch");
}

/// GIVEN a decider that rejects, called by a point held for it or by a claim alone, WHEN the run is driven,
/// THEN the attempt is charged as a reject, the next attempt's builder is given what the decider requires,
/// and a second meeting is held in which each reviewer goes on in its session of the first: it lands the
/// piece where nothing is left to raise, and at the bound on attempts, the point held again, the piece is
/// not landed. So it does where the log refused the charge and a second driver enters the review
/// again on the verdict on record, an outage of the attempt on record since or not: neither the decider nor a reviewer is asked again, and no reject is lost.
#[test]
fn a_deciders_reject_brings_the_piece_back_to_a_second_meeting_until_the_bound() {
    let mut turns_down: serde_json::Value = serde_json::from_str(REJECT_FEATURE).unwrap();
    turns_down["claims_turned_down"] = serde_json::json!(["c-x"]);
    let turns_down = turns_down.to_string();
    let (let_go, held): (&[&str], &[&str]) = (&[HELD, NOTHING], &[HELD]);
    let charge = Some(TYPE_UNIT_FAILED);
    // (what `arch` says at each attempt, whether it claims, the verdict, the events the log refuses at
    // first, whether an outage is on record by the second driver, the bound, whether the piece lands, how
    // often it is charged)
    let rows = [
        (let_go, false, REJECT_FEATURE, None, false, 3, true, 1),
        (held, false, REJECT_FEATURE, None, false, 2, false, 2),
        (let_go, false, REJECT_FEATURE, charge, false, 3, true, 1),
        (let_go, false, REJECT_FEATURE, charge, true, 3, true, 1),
        (&[NOTHING], true, &turns_down, None, false, 3, true, 1),
        (&[NOTHING], true, &turns_down, charge, false, 3, true, 1),
        (&[NOTHING], true, &turns_down, charge, true, 3, true, 1),
    ];
    for (says, claims, verdict, refused, outage, max_retries, lands, charges) in rows {
        let met = meet(Play {
            max_retries,
            says: &[("lens:arch", says)],
            verdict,
            claims,
            refused,
            outage,
            ..Play::default()
        });
        let output = format!(
            "{says:?}, claims: {claims}, refused: {refused:?}, outage: {outage}: {}",
            met.output
        );
        assert_eq!(
            (met.landed(), met.charged()),
            (lands, vec![CAUSE_REJECT.to_string(); charges]),
            "{output}"
        );
        let mut asked = Vec::new();
        for attempt in 0..2 {
            asked.push(format!("solo/implementer#{attempt}"));
            asked.extend(REVIEWERS.map(|seat| turn(seat, attempt, 1)));
            let decided = (attempt as usize) < charges;
            asked.extend(decided.then(|| format!("solo/adjudicator#{attempt}")));
        }
        assert_eq!(met.asked(), asked, "{output}");
        let rebuilt = served_task(&met.launches(), "solo/implementer#1");
        assert!(rebuilt.contains("close the unscoped read"), "{rebuilt}");
        for seat in REVIEWERS {
            assert_eq!(
                met.flag(&turn(seat, 1, 1), "--resume"),
                met.flag(&turn(seat, 0, 1), "--session-id"),
                "{seat} goes on in its session"
            );
        }
    }
}

/// GIVEN a decider whose first verdict blames the infrastructure, which rules on nothing, WHEN the run is
/// driven, THEN the decider alone is asked again, its meeting standing as it was, and the verdict it then
/// gives lands the piece with nothing charged.
#[test]
fn a_decider_that_blames_the_infrastructure_is_asked_again_and_no_reviewer_is() {
    let blames = r#"{"verdict":"reject","cause":"infra-fault","claims_turned_down":["c-x"]}"#;
    let met = meet(Play {
        max_retries: 1,
        verdict: APPROVES,
        first_verdict: Some(blames),
        claims: true,
        ..Play::default()
    });
    let output = &met.output;
    assert_eq!((met.landed(), met.charged()), (true, vec![]), "{output}");
    let mut asked = vec!["solo/implementer#0".to_string()];
    asked.extend(REVIEWERS.map(|seat| turn(seat, 0, 1)));
    asked.extend(["#0", "#0~retry3"].map(|ask| format!("solo/adjudicator{ask}")));
    assert_eq!(met.asked(), asked, "{output}");
}

/// What the builder's first answer leaves in a run whose meeting is cut short or held: [`MENDED`] in
/// `change.rs`.
const MENDS: &[(&str, usize, &str, &str)] = &[(BUILDER, 0, "change.rs", MENDED)];

/// The gates of the piece, green.
fn green() -> Vec<String> {
    ["ok green", "mended green"].map(String::from).to_vec()
}

/// The turn `n` of every reviewer.
fn reviewers(n: u32) -> Vec<String> {
    REVIEWERS.map(|seat| turn(seat, 0, n)).to_vec()
}

/// The sessions [`Met::sessions`] tells of for `of`, each a spawn and the one whose session it continued, and
/// for the piece's builder, the first of each reviewer's and the builder's first in the room.
fn sessions_with(of: &[(String, String)]) -> Vec<(String, String)> {
    let builds = format!("solo/{BUILDER}#0");
    let mut sessions = vec![
        (builds.clone(), String::new()),
        (turn(BUILDER, 0, 1), builds),
    ];
    sessions.extend(reviewers(1).into_iter().map(|id| (id, String::new())));
    sessions.extend_from_slice(of);
    sessions.sort();
    sessions
}

/// The turn `n` of `seat`, in a session that continues the one of its first.
fn goes_on(seat: &str, n: u32) -> (String, String) {
    (turn(seat, 0, n), turn(seat, 0, 1))
}

/// GIVEN a reviewer whose session dies in mid turn, or sessions that each end after one turn, WHEN the run is
/// driven, THEN the piece lands uncharged, the builder's change with it: the seat is started again and
/// asked anew, a second loss running being an outage of the attempt whose rerun goes on from the record, no
/// turn that has its words is asked again, and a session started for a seat that has spoken continues its own.
#[test]
fn a_meeting_outlives_the_sessions_of_its_seats() {
    let second = |others: &[&str], n| {
        let others = others.iter().map(|seat| turn(seat, 0, 2));
        others.chain([turn("lens:sdet", 0, n)]).collect::<Vec<_>>()
    };
    struct Row<'a> {
        name: &'a str,
        dies: &'a [usize],
        ends_each_turn: bool,
        /// The turns of the first exchange and of the second, sorted, and the sessions started past the
        /// first of each seat.
        exchanges: [Vec<String>; 2],
        again: Vec<(String, String)>,
        outages: usize,
    }
    let rows = [
        Row {
            name: "its first turn",
            dies: &[0],
            ends_each_turn: false,
            exchanges: [
                [reviewers(1), vec![turn("lens:sdet", 0, 2)]].concat(),
                second(&["lens:arch", "adversary"], 3),
            ],
            again: vec![(turn("lens:sdet", 0, 2), String::new())],
            outages: 0,
        },
        Row {
            name: "a later turn",
            dies: &[1],
            ends_each_turn: false,
            exchanges: [
                reviewers(1),
                [reviewers(2), vec![turn("lens:sdet", 0, 3)]].concat(),
            ],
            again: vec![goes_on("lens:sdet", 3)],
            outages: 0,
        },
        Row {
            name: "its first turn, twice running",
            dies: &[0, 0],
            ends_each_turn: false,
            exchanges: [
                [
                    reviewers(1),
                    vec![turn("lens:sdet", 0, 2), turn("lens:sdet", 0, 3)],
                ]
                .concat(),
                second(&["lens:arch", "adversary"], 4),
            ],
            again: [
                ["lens:arch", "adversary"].map(|seat| goes_on(seat, 2)),
                [2, 3].map(|n| (turn("lens:sdet", 0, n), String::new())),
            ]
            .concat(),
            outages: 1,
        },
        Row {
            name: "no session outlives its turn",
            dies: &[],
            ends_each_turn: true,
            exchanges: [reviewers(1), reviewers(2)],
            again: REVIEWERS.map(|seat| goes_on(seat, 2)).to_vec(),
            outages: 0,
        },
    ];
    for row in rows {
        let name = row.name;
        let met = meet(Play {
            max_retries: 1,
            says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
            verdict: APPROVES,
            leaves: MENDS,
            dies: &[("lens:sdet", row.dies)],
            ends_each_turn: row.ends_each_turn,
            ..Play::default()
        });
        let output = format!("{name}: {}", met.output);
        assert_eq!((met.landed(), met.charged()), (true, vec![]), "{output}");
        assert_eq!(
            met.holds(NO_SPEC_ITEM, "change.rs").as_deref(),
            Some(MENDED.trim()),
            "{output}"
        );

        let told = met.told();
        let of_the_builder = told.iter().position(|id| *id == turn(BUILDER, 0, 1));
        let (first, second) = told.split_at(of_the_builder.expect("the builder is asked"));
        let sorted = |mut turns: Vec<String>| {
            turns.sort();
            turns
        };
        let [opens, closes] = row.exchanges;
        let builds = vec![format!("solo/{BUILDER}#0")];
        let (before, opened) = first.split_at(3);
        assert_eq!(before, [builds, green()].concat(), "{output}");
        assert_eq!(sorted(opened.to_vec()), sorted(opens), "{output}");
        assert_eq!(second[1..3], green(), "{output}");
        assert_eq!(sorted(second[3..].to_vec()), sorted(closes), "{output}");

        assert_eq!(met.sessions(), sessions_with(&row.again), "{output}");
        let marks = run_payloads(met.project.path(), TYPE_UNIT_STATUS);
        let outages = marks.iter().filter(|mark| mark["status"] == OUTAGE).count();
        assert_eq!(outages, row.outages, "{output}");
    }
}

/// GIVEN runs whose meetings end in each way one can, WHEN the operator asks for the run's stats, THEN the
/// line under the review's counts says how many were held, how many settled, in how many of those the builder
/// changed the code, how many went to the decider and the turns each took, a turn lost with its session being
/// none; a settled piece is counted approved, and an attempt that failed in the room on a gate or on a file
/// left unanswered is no reject. The run's record says of each attempt's meeting how it ended, and by what
/// cause where the attempt failed with no ruling, a lane's mark naming none.
#[test]
fn rigger_stats_says_what_the_meetings_of_a_run_did() {
    use MeetingEnd::{Approved, Failed, SentBack, Settled};
    let answered: &[(&str, &[&str])] = &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])];
    let silent: Vec<(usize, &[&str])> = (0..8).map(|n| (n, &[][..])).collect();
    let once = Play {
        max_retries: 1,
        ..Play::default()
    };
    let mended = Play {
        says: answered,
        leaves: MENDS,
        ..once
    };
    let settled = || vec![(0, Settled)];
    let failed_on = |cause: &str| vec![(0, Failed(Some(cause.to_string())))];
    let rows = [
        (
            "nothing to add at once",
            once,
            "1 approved / 0 rejected",
            "1 held: 1 settled (0 changed by the builder), 0 went to the decider; 3.0 turns each",
            settled(),
        ),
        (
            "a point the builder says no to",
            Play {
                says: answered,
                ..once
            },
            "1 approved / 0 rejected",
            "1 held: 1 settled (0 changed by the builder), 0 went to the decider; 7.0 turns each",
            settled(),
        ),
        (
            "a change, a session lost on the way",
            Play {
                dies: &[("lens:sdet", &[0])],
                ..mended
            },
            "1 approved / 0 rejected",
            "1 held: 1 settled (1 changed by the builder), 0 went to the decider; 7.0 turns each",
            settled(),
        ),
        (
            "a change, its driver dead before its gates started",
            Play {
                refused: Some("solo/checks-start#0~turn1"),
                ..mended
            },
            "1 approved / 0 rejected",
            "1 held: 1 settled (1 changed by the builder), 0 went to the decider; 7.0 turns each",
            settled(),
        ),
        (
            "a decider's reject, then a meeting that settles",
            Play {
                max_retries: 3,
                says: &[("lens:arch", &[HELD, NOTHING])],
                verdict: REJECT_FEATURE,
                ..once
            },
            "1 approved / 1 rejected",
            "2 held: 1 settled (0 changed by the builder), 1 went to the decider; 3.0 turns each",
            vec![(0, SentBack), (1, Settled)],
        ),
        (
            "a change left red through every ask",
            Play {
                leaves: &[(BUILDER, 0, "change.rs", BROKEN)],
                ..mended
            },
            "0 approved / 0 rejected",
            "1 held: 0 settled (0 changed by the builder), 0 went to the decider; 11.0 turns each",
            failed_on("gate:mended"),
        ),
        (
            "a file left unanswered through every ask",
            Play {
                tells: &silent,
                ..mended
            },
            "0 approved / 0 rejected",
            "1 held: 0 settled (0 changed by the builder), 0 went to the decider; 11.0 turns each",
            failed_on("unanswered"),
        ),
        (
            "two lanes, the first rejected and the second settled on a change",
            Play {
                says: &[
                    ("lens:arch", &[POINT, HELD, POINT, NOTHING]),
                    (BUILDER, &[ANSWER]),
                ],
                first_verdict: Some(REJECT_FEATURE),
                leaves: &[
                    (BUILDER, 0, "lane0.rs", "of lane 0\n"),
                    (BUILDER, 1, "lane1.rs", "of lane 1\n"),
                ],
                is_raced: true,
                ..once
            },
            "1 approved / 1 rejected",
            "2 held: 1 settled (1 changed by the builder), 1 went to the decider; 7.0 turns each",
            vec![(0, SentBack), (1, Settled)],
        ),
        (
            "two lanes, the first left red through every ask and the second settled",
            Play {
                leaves: &[(BUILDER, 0, "change.rs", BROKEN)],
                is_raced: true,
                ..mended
            },
            "1 approved / 0 rejected",
            "2 held: 1 settled (0 changed by the builder), 0 went to the decider; 7.0 turns each",
            vec![(0, Failed(None)), (1, Settled)],
        ),
        (
            "two lanes that both settled, the first then red at the door",
            Play {
                is_raced: true,
                is_red_at_the_door: true,
                ..once
            },
            "1 approved / 0 rejected",
            "2 held: 2 settled (0 changed by the builder), 0 went to the decider; 3.0 turns each",
            vec![(0, Settled), (1, Settled)],
        ),
        (
            "two lanes, each left red through every ask",
            Play {
                says: &[("lens:arch", &[POINT]), (BUILDER, &[ANSWER])],
                leaves: &[
                    (BUILDER, 0, "change.rs", BROKEN),
                    (BUILDER, 8, "change.rs", BROKEN),
                ],
                is_raced: true,
                ..once
            },
            "0 approved / 0 rejected",
            "2 held: 0 settled (0 changed by the builder), 0 went to the decider; 11.0 turns each",
            vec![(0, Failed(None)), (1, Failed(None))],
        ),
        (
            "a point held for the decider, who approves",
            Play {
                says: &[("lens:arch", &[HELD])],
                verdict: APPROVES,
                ..once
            },
            "1 approved / 0 rejected",
            "1 held: 0 settled (0 changed by the builder), 1 went to the decider; 3.0 turns each",
            vec![(0, Approved)],
        ),
    ];
    for (name, play, review, meetings, ends) in rows {
        let met = meet(play);
        let stats = run_rigger_ok(met.project.path(), &["stats"]);
        let said: Vec<&str> = stats.lines().skip(3).take(2).collect();
        let expected = [
            format!("  review             {review}"),
            format!("  meetings           {meetings}"),
        ];
        assert_eq!(said, expected, "{name}: {stats}\n{}", met.output);
        let of_the_piece = |(attempt, end)| (("solo".to_string(), attempt), end);
        let ends: BTreeMap<_, _> = ends.into_iter().map(of_the_piece).collect();
        let ended = meeting_ends(&read_run_events(met.project.path()));
        assert_eq!(ended, ends, "{name}: {}", met.output);
    }
}

/// GIVEN a run whose piece a meeting settled, on the code as built, after an answer, or on a change that
/// was red once or asked about once (spec 221), or whose meeting went to its decider, WHEN the operator replays it against the very config
/// it ran under, THEN the re-drive holds the meeting from the words on record and every figure is the run's
/// own.
#[test]
fn rigger_replay_holds_a_meeting_again_from_the_words_on_record() {
    let answered: &[(&str, &[&str])] = &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])];
    let rows = [
        ("nothing to add at once", Play::default()),
        (
            "a point the builder says no to",
            Play {
                says: answered,
                ..Play::default()
            },
        ),
        (
            "a change red once, a session lost on the way",
            Play {
                says: answered,
                leaves: &[
                    (BUILDER, 0, "change.rs", BROKEN),
                    (BUILDER, 1, "change.rs", MENDED),
                ],
                dies: &[("lens:sdet", &[0])],
                ..Play::default()
            },
        ),
        (
            "a change answered for once it was asked about",
            Play {
                says: answered,
                leaves: MENDS,
                tells: &[(0, &[]), (1, &["feature.rs", "change.rs"])],
                ..Play::default()
            },
        ),
        (
            "a point held for the decider",
            Play {
                says: &[("lens:arch", &[HELD])],
                verdict: APPROVES,
                ..Play::default()
            },
        ),
    ];
    for (name, play) in rows {
        let met = meet(play);
        assert!(met.landed(), "{name}: {}", met.output);
        let root = met.project.path();
        git_ok(
            root,
            &["add", "-f", ".rigger/workflow.yml", ".rigger/agents"],
        );
        git_ok(root, &["commit", "-q", "--allow-empty", "-m", "config"]);
        let (diff, err, ok) = run_rigger(root, &["replay", "latest", "--against", "HEAD"]);
        assert!(ok, "{name}: {err}");
        assert!(!err.contains("did not complete"), "{name}: {err}");
        for (row, of_the_run) in [
            ("first-pass yield", "100.0%"),
            ("review approved", "1"),
            ("review rejected", "0"),
        ] {
            let said = diff.lines().find(|line| line.contains(row));
            let said = said.unwrap_or_else(|| panic!("{name}: no row {row}: {diff}"));
            let figures: Vec<&str> = said.split_whitespace().skip(2).collect();
            assert_eq!(figures, [of_the_run; 2], "{name}: {diff}\n{err}");
        }
    }
}

/// GIVEN a meeting whose driver dies with a reviewer at work, with the builder's change in the tree and in no
/// commit, with the builder at work on the answer it was asked for about that change (spec 221), which it is
/// then asked for again, with a gate at work on that change, or with its decider still to be called, or whose driver ends as
/// the API refuses a reviewer's turn, which holds the run until its release, WHEN the operator runs
/// the project again, THEN it ends as an unbroken run does: the change lands by the one decider, uncharged,
/// no turn that has its words is asked again, no gate that has its verdict on that commit runs again, a
/// seat that has spoken goes on in its session, and `rigger status` lists no agent at work.
#[test]
fn a_meeting_outlives_its_driver() {
    let decides = "solo/adjudicator#0".to_string();
    let refused = turn("lens:sdet", 0, 1);
    let built = || [vec![format!("solo/{BUILDER}#0")], green(), reviewers(1)].concat();
    let answers = |n| vec![turn(BUILDER, 0, n)];
    let others_again = || ["lens:arch", "adversary"].map(|seat| goes_on(seat, 2));
    let all_again = || REVIEWERS.map(|seat| goes_on(seat, 2)).to_vec();
    /// What ends the driver.
    enum Ends<'a> {
        /// Its death with this seat at work, or this gate, and these turns on record.
        AtWork(&'a str, Vec<String>),
        /// Its death with the builder at work on its second turn.
        Answering,
        /// The log's refusal of its request of this spawn.
        Asking(&'a str),
        /// The API's refusal to start this spawn.
        Refused(&'a str),
    }
    struct Row<'a> {
        name: &'a str,
        ends: Ends<'a>,
        /// The files the builder's turns answer for ([`Play::tells`]).
        tells: &'a [(usize, &'a [&'a str])],
        /// What ran on the piece and who was asked, in order, before the decider was.
        told: Vec<String>,
        again: Vec<(String, String)>,
    }
    // Where `lens:sdet` lost its first turn and is asked anew.
    let told_anew = || {
        [
            built(),
            vec![turn("lens:sdet", 0, 2)],
            answers(1),
            green(),
            [("lens:arch", 2), ("lens:sdet", 3), ("adversary", 2)]
                .map(|(seat, n)| turn(seat, 0, n))
                .to_vec(),
        ]
        .concat()
    };
    let seated_anew = || {
        [
            &others_again()[..],
            &[(turn("lens:sdet", 0, 2), String::new())],
        ]
        .concat()
    };
    let rows = [
        Row {
            name: "a reviewer's turn refused by the API",
            ends: Ends::Refused(&refused),
            tells: &[],
            told: told_anew(),
            again: seated_anew(),
        },
        Row {
            name: "a reviewer at work",
            ends: Ends::AtWork(
                "lens:sdet",
                ["lens:arch", "adversary"]
                    .map(|seat| turn(seat, 0, 1))
                    .to_vec(),
            ),
            tells: &[],
            told: told_anew(),
            again: seated_anew(),
        },
        Row {
            name: "the change in no commit",
            ends: Ends::AtWork(BUILDER, reviewers(1)),
            tells: &[],
            // It is unanswered too, so the builder is asked again before a gate runs on it.
            told: [built(), answers(1), answers(2), green(), reviewers(2)].concat(),
            again: [
                all_again(),
                vec![(turn(BUILDER, 0, 2), format!("solo/{BUILDER}#0"))],
            ]
            .concat(),
        },
        Row {
            name: "the change asked about and not answered for",
            ends: Ends::Answering,
            tells: &[(0, &[]), (1, &["feature.rs", "change.rs"])],
            told: [
                built(),
                [answers(1), answers(2), answers(3)].concat(),
                green(),
                reviewers(2),
            ]
            .concat(),
            again: [
                all_again(),
                vec![(turn(BUILDER, 0, 3), format!("solo/{BUILDER}#0"))],
            ]
            .concat(),
        },
        Row {
            name: "a gate at work on the change",
            ends: Ends::AtWork("mended", vec![turn(BUILDER, 0, 1)]),
            tells: &[],
            told: [built(), answers(1), green(), reviewers(2)].concat(),
            again: all_again(),
        },
        Row {
            name: "the decider still to be called",
            ends: Ends::Asking(&decides),
            tells: &[],
            told: [built(), answers(1), green(), reviewers(2)].concat(),
            again: vec![],
        },
    ];
    for row in rows {
        let name = row.name;
        let (refused, api_refuses) = match row.ends {
            Ends::AtWork(..) | Ends::Answering => (None, None),
            Ends::Asking(spawn) => (Some(spawn), None),
            Ends::Refused(spawn) => (None, Some(spawn)),
        };
        let mut met = set_up(Play {
            max_retries: 1,
            says: &[("lens:arch", &[POINT, HELD]), (BUILDER, &[ANSWER])],
            verdict: APPROVES,
            leaves: MENDS,
            tells: row.tells,
            refused,
            api_refuses,
            ..Play::default()
        });
        let seats = met.seats.path();
        let held = match &row.ends {
            Ends::AtWork(at_work, spoken) => {
                Some((hold_critique_turns(seats, Some(at_work)), spoken.clone()))
            }
            Ends::Answering => Some((hold_critique_turn(seats, BUILDER, 1), answers(1))),
            _ => None,
        };
        if let Some((hold, spoken)) = held {
            let driver = met.drive_until(&hold, &spoken);
            let pid = hold.pid().unwrap();
            #[cfg(unix)]
            let held = common::OwnedPid::new(pid);
            drop(driver);
            // What a dead driver left at work may be ended with it or not; here it always is.
            #[cfg(unix)]
            drop(held);
            let is_over = wait_until_for(2400, || !is_running(pid));
            assert!(is_over, "{name}: what was at work has ended");
            hold.release();
            if matches!(row.ends, Ends::AtWork(BUILDER, _)) {
                // So what lands is what the builder cut short had changed.
                let leaves = met.seats.path().join("bin/leaves");
                std::fs::remove_dir_all(leaves).unwrap();
            }
        }
        met.drive();
        let output = format!("{name}: {}", met.output);
        assert_eq!((met.landed(), met.charged()), (true, vec![]), "{output}");
        assert_eq!(
            met.holds(NO_SPEC_ITEM, "change.rs").as_deref(),
            Some(MENDED.trim()),
            "{output}"
        );
        let told = [row.told, vec![decides.clone()]].concat();
        assert_eq!(met.told(), told, "{output}");
        let again = [row.again, vec![(decides.clone(), String::new())]].concat();
        assert_eq!(met.sessions(), sessions_with(&again), "{output}");
        let at_work = status_agents(met.project.path());
        assert_eq!(at_work, Vec::<serde_json::Value>::new(), "{output}");
    }
}

/// GIVEN a meeting the API refuses one reviewer's every turn in, whose run was held for the orchestrator on
/// the first and released, WHEN the operator runs the project again, THEN the seat's next turn is refused and
/// holds the run for a person, as the same fault, and `rigger status` says so, with nothing charged.
#[test]
fn a_reviewer_the_api_refuses_again_after_a_release_is_held_for_a_person() {
    let mut met = set_up(Play {
        max_retries: 1,
        api_refuses: Some("solo/lens:sdet#0~turn*"),
        ..Play::default()
    });
    met.drive();
    let output = &met.output;
    assert_eq!((met.landed(), met.charged()), (false, vec![]), "{output}");
    let held = run_payloads(met.project.path(), TYPE_RUN_HELD);
    let held: Vec<_> = held
        .iter()
        .map(|hold| {
            let lines: Vec<&str> = hold["detail"].as_str().unwrap().lines().collect();
            let on = lines[1].split_once(": ").unwrap().0;
            (hold["needs_person"].as_bool(), lines[0], on)
        })
        .collect();
    let fault = "the API refused spawn solo/lens:sdet#0 of unit solo";
    let expected = [
        (Some(false), fault, "turn 1"),
        (Some(true), fault, "turn 2"),
    ];
    assert_eq!(held, expected, "{output}");
    let status = run_rigger_ok(met.project.path(), &["status"]);
    let needs_you = format!(
        "  run: held - {CONDUCTOR_FAULT} - {}",
        FAULT_RECURRED.action
    );
    let (_, listed) = status.split_once("needs you:\n").expect(&status);
    assert_eq!(listed.lines().next(), Some(&*needs_you), "{status}");
}

/// GIVEN a run its operator holds while the builder answers, WHEN that turn ends, THEN it is recorded and
/// nobody is asked for another until the operator releases the run, and the driver that waited then goes on
/// in the sessions it kept open to land the piece.
#[test]
fn a_held_run_asks_no_seat_of_its_meeting_until_its_release() {
    let mut met = set_up(Play {
        max_retries: 1,
        says: &[("lens:arch", &[POINT, NOTHING]), (BUILDER, &[ANSWER])],
        verdict: APPROVES,
        leaves: MENDS,
        ..Play::default()
    });
    let hold = hold_critique_turns(met.seats.path(), Some(BUILDER));
    let call = met.drive_until(&hold, &reviewers(1));
    hold_the_run(met.project.path());
    hold.release();
    met.await_spoken(&[turn(BUILDER, 0, 1)]);
    // Long enough for a room that does not look at the hold to ask its reviewers.
    std::thread::sleep(std::time::Duration::from_secs(3));
    run_rigger_ok(met.project.path(), &["release"]);
    let (out, err, _) = call.ended();
    met.ended(out, &err);

    let output = &met.output;
    assert_eq!((met.landed(), met.charged()), (true, vec![]), "{output}");
    let of_the_hold = |event: &Event| match event.type_.as_str() {
        TYPE_RUN_HELD | TYPE_RUN_RELEASED | TYPE_SPAWN_REQUESTED | TYPE_SPAWN_RESULT => {
            let said: serde_json::Value = serde_json::from_slice(&event.data).unwrap();
            let id = said["id"].as_str().unwrap_or_default();
            Some(format!("{} {id}", event.type_).trim_end().to_string())
        }
        _ => None,
    };
    let events = read_run_events(met.project.path());
    let record: Vec<String> = events.iter().filter_map(of_the_hold).collect();
    let held = record.iter().position(|of| of == TYPE_RUN_HELD).unwrap();
    let asks = |id: String| format!("{TYPE_SPAWN_REQUESTED} {id}");
    let expected = [
        vec![
            TYPE_RUN_HELD.to_string(),
            format!("{TYPE_SPAWN_RESULT} {}", turn(BUILDER, 0, 1)),
            TYPE_RUN_RELEASED.to_string(),
        ],
        reviewers(2).into_iter().map(asks).collect(),
    ]
    .concat();
    assert_eq!(record[held..][..expected.len()], expected, "{output}");
    assert_eq!(met.sessions(), sessions_with(&[]), "{output}");
}

/// GIVEN a new project, as `rigger setup` leaves it, and a spec of one criterion whose own meeting has settled,
/// WHEN the operator runs the spec, THEN the piece's reviewers are seated together and the point one of them
/// raises is put to the piece's builder, whose answer every reviewer is given in its next turn, and the
/// piece lands with its decider never called.
#[test]
fn a_new_projects_piece_is_reviewed_in_a_meeting_and_lands_with_no_decider_called() {
    const SPEC: &str = "spec.md";
    let reviewers = ["lens:architecture-reviewer", "lens:sdet", "adversary"];
    let project = temp_git_project_with_commit();
    let root = project.path();
    run_rigger_ok(root, &["setup"]);
    let spec = format!("# Widgets\n\n## Done when\n\n- [ ] {WIDGET_CRITERION}\n");
    std::fs::write(root.join(SPEC), spec).unwrap();
    git_commit_all(root, "set up");

    let scratch = tempfile::tempdir().unwrap();
    let critics = tempfile::tempdir().unwrap();
    let critique = write_critique_stub(critics.path(), &[NOTHING]);
    let envs = common::cli::fake_claude_env(&critique, scratch.path());
    run_rigger_envs_ok(root, &["critique", SPEC], &envs);

    let seats = tempfile::tempdir().unwrap();
    write_critique_stub(seats.path(), &[NOTHING]);
    critique_stub_seat(seats.path(), reviewers[0], &[POINT, NOTHING]);
    critique_stub_seat(seats.path(), BUILDER, &[ANSWER]);
    let mut unit = widget_unit("implementer");
    unit["id"] = "solo".into();
    let arms = format!(
        r#"  *)
{RECORD_EACH_LAUNCH}    case "$RIGGER_SPAWN" in
{takes_its_turn}    plan/*)
{proposes}    ;;
    solo/implementer#*) echo "the widget renderer" > widget.txt ;;
    */adjudicator#*) echo '{{"verdict":"approve"}}' ;;
    *) echo done ;;
    esac
    ;;
"#,
        takes_its_turn = taken_by_the_seats(seats.path()),
        proposes = emit_unit_proposed(&unit),
    );
    let (fake, path) = install_fake_claude(&arms);
    let mut met = Met {
        project,
        out: String::new(),
        output: String::new(),
        fake,
        seats,
        path,
        scratch,
    };
    let (out, err, _) = run_rigger_envs(met.project.path(), &["run", SPEC], &met.envs());
    met.ended(out, &err);

    let output = &met.output;
    assert_eq!((met.landed(), met.charged()), (true, vec![]), "{output}");
    let mut asked = met.asked();
    asked.retain(|id| id.starts_with("solo/"));
    let mut expected = ["implementer", "sdet-author"]
        .map(|role| format!("solo/{role}#0"))
        .to_vec();
    expected.extend(reviewers.map(|seat| turn(seat, 0, 1)));
    expected.push(turn(BUILDER, 0, 1));
    expected.extend(reviewers.map(|seat| turn(seat, 0, 2)));
    assert_eq!(asked, expected, "{output}");
    let answered = critique_stub_given(met.seats.path(), BUILDER, 0);
    assert_eq!(words_in(&answered, &[POINT, ANSWER]), [POINT], "{answered}");
    for (seat, words) in
        reviewers
            .into_iter()
            .zip([&[ANSWER][..], &[POINT, ANSWER], &[POINT, ANSWER]])
    {
        let given = critique_stub_given(met.seats.path(), seat, 1);
        assert_eq!(words_in(&given, &[POINT, ANSWER]), words, "{seat}: {given}");
    }
}

/// GIVEN a stage whose review is a meeting, WHEN the operator validates it, THEN it is refused where no
/// agent builds what the stage reviews, on one line that names the stage, and accepted where one does.
#[test]
fn rigger_validate_refuses_a_meeting_on_a_stage_nobody_builds() {
    let refusal =
        "rigger: config: stage \"solo\" is reviewed in a meeting and has no builder: the \
                   agent that built a piece answers its reviewers there\n";
    for (builder, refused) in [("", true), ("agent: worker, ", false)] {
        let project = temp_project();
        let root = project.path();
        let agents = ["worker", "judge"].map(|id| (id, format!("---\nid: {id}\n---\nWork.\n")));
        let agents = agents.each_ref().map(|(id, of)| (*id, of.as_str()));
        let review = "review: { meeting: true, lenses: [worker], adjudicator: judge }";
        write_scaffold(
            root,
            &agents,
            &format!("stages:\n  solo: {{ {builder}{review} }}\n"),
        );
        let (out, err, ok) = run_rigger(root, &["validate"]);
        assert_eq!(ok, !refused, "{builder:?}: {out}\n{err}");
        assert_eq!(err == refusal, refused, "{builder:?}: {err}");
    }
}
