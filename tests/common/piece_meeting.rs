//! THE PLAY OF A PIECE'S MEETING (spec 234) that more than one suite needs: a run of the built `rigger` over
//! one piece whose panel meets, its reviewers and its builder in stand-in sessions that stay open behind
//! every layer `rigger run` starts a session through, and what each of them says and does turn by turn
//! ([`Play`]).

use super::cli::{
    emit_answers, emit_answers_and_parts, emit_answers_and_system, emit_decision, fake_claude_env,
    init_event_log, install_fake_claude, project_of_agents, read_run_events, run_payloads,
    run_rigger_envs, run_until_refused, seed_on_the_run, LiveCall,
};
use super::fixtures::{
    a_harm, a_question, claiming, ev_value, git_answer, raising, stand_in_launches, wait_until_for,
    StandInLaunch, NOTHING, QUESTION_ID, RECORD_EACH_LAUNCH,
};
use super::repo::{
    critique_stub_dies, critique_stub_leaves, critique_stub_records, critique_stub_seat,
    end_critique_stub_after_each_turn, flag_value, write_critique_stub, StubEnds, StubHold,
};

use crate::common::fixtures::is_settle_record;
use rigger::conductor::{unit_of_gate_key, META_WORKTREE_SHA};
use rigger::contextgraph::TYPE_GATE_VERDICT;
use rigger::eventstore::{Event, META_REPLAY_KEY};
use rigger::gate::STORE_FENCE_ENV;
use rigger::ledger::{TYPE_UNIT_FAILED, TYPE_UNIT_STATUS};
use rigger::spawn::{TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The reviewers of [`Met`]'s piece by role, in seat order, and its builder's seat.
pub const REVIEWERS: [&str; 3] = ["lens:arch", "lens:sdet", "adversary"];
pub const BUILDER: &str = "implementer";

/// The verdict of a decider that approves and turns down the claim [`meet`] has a reviewer make.
pub const APPROVES: &str = r#"{"verdict":"approve","claims_turned_down":["c-x"]}"#;

/// The verdict of a decider that blames the infrastructure, which rules on nothing, and turns that claim down.
pub const BLAMES: &str =
    r#"{"verdict":"reject","cause":"infra-fault","claims_turned_down":["c-x"]}"#;

/// The status of the mark an outage of an attempt leaves, whose replay key counts the rerun it asks for.
pub const OUTAGE: &str = "infra-retry";

/// A turn that holds a point for the decider.
pub const HELD: &str = "For the decider: the fault is in the piece that landed before.";

/// The points two reviewers raise, and the builder's answer to them.
pub const POINT: &str = "The bound is off by one.";
pub const OTHER_POINT: &str = "No test covers eight.";
pub const ANSWER: &str = "It stands: the loop ends at seven.";

/// What an answer of the builder's in the room says a file is for.
pub const IS_FOR: &str = "Where the loop ends.";

/// What the gate `mended` says of a tree whose `change.rs` is broken, and what a broken and a mended one
/// hold.
pub const IS_BROKEN: &str = "error: change.rs is BROKEN";
pub const BROKEN: &str = "BROKEN\n";
pub const MENDED: &str = "it ends at seven\n";

/// A run of the one piece `solo`, reviewed in a meeting of the lenses `arch` and `sdet` and the adversary
/// `hunter`, whose decider is `judge`.
pub struct Met {
    pub project: tempfile::TempDir,
    /// What `rigger run` printed on stdout, and that with its stderr.
    pub out: String,
    pub output: String,
    /// The stand-in that builds and judges, which keeps every launch of the run on record.
    pub fake: tempfile::TempDir,
    /// The stand-in that holds the seats of the meetings.
    pub seats: tempfile::TempDir,
    /// The `PATH` that finds the stand-in first, and the scratch root of the run.
    pub path: String,
    pub scratch: tempfile::TempDir,
}

/// What a run of `solo` meets.
#[derive(Clone, Copy, Default)]
pub struct Play<'a> {
    /// The bound on attempts.
    pub max_retries: u32,
    /// What each seat says turn by turn over every attempt, the last of its words again; any other seat
    /// says [`NOTHING`].
    pub says: &'a [(&'a str, &'a [&'a str])],
    /// What the decider answers, and its first session in place of that where it is some.
    pub verdict: &'a str,
    pub first_verdict: Option<&'a str>,
    /// The decision, as JSON, that the decider's first session records before it answers.
    pub first_records: Option<&'a str>,
    /// Whether `arch` claims as it is first seated that a question holds the piece.
    pub claims: bool,
    /// The type of event the log refuses, or the replay key of one, whose first holds the run and ends its
    /// driver: the log then takes them, an operator releases the run, and a second driver goes on from the
    /// record.
    pub refused: Option<&'a str>,
    /// The spawn the API refuses to start, or a shell pattern of several, which holds the run and ends its driver as a write the log refuses
    /// does, and is gone on from as that is.
    pub api_refuses: Option<&'a str>,
    /// Whether an outage is on record by then, so that the second driver has the piece at its next rerun.
    pub outage: bool,
    /// What a turn leaves in its tree: the seat, which of its turns over every attempt, counted from 0,
    /// the path, and what it holds.
    pub leaves: &'a [(&'a str, usize, &'a str, &'a str)],
    /// The files that turns of the builder's, counted as in `leaves`, tell its account again with an answer
    /// about, one that names none telling nothing. Every other turn that leaves a file tells it with an answer
    /// about each file of its tree, and one that leaves none tells nothing.
    pub tells: &'a [(usize, &'a [&'a str])],
    /// Whether what `rigger status` prints is kept as the first gate runs on what each builder of `solo`
    /// built ([`Met::status_at`]).
    pub asks_status: bool,
    /// Whether the piece is raced by a group of two lanes.
    pub is_raced: bool,
    /// Whether a gate that first runs at the door is red on what the piece's first attempt built.
    pub is_red_at_the_door: bool,
    /// The turns a seat's session dies in ([`critique_stub_dies`]).
    pub dies: &'a [(&'a str, &'a [usize])],
    /// Whether every session of a seat ends by itself after each turn.
    pub ends_each_turn: bool,
    /// Whether a piece that landed before, `base`, wrote the account of `base.rs`, which `solo` changes too
    /// and says still holds, each of the two saying besides what the system is for.
    pub confirms: bool,
    /// Whether a piece that landed before, `base`, wrote `base.rs` and `more.rs`, whose functions call each
    /// other, and said what that group is for, and the builder's first turn in the room deletes `more.rs`.
    pub deletes: bool,
}

/// Run `solo` as `play` says.
pub fn meet(play: Play) -> Met {
    let mut met = set_up(play);
    met.drive();
    met
}

/// `solo` as `play` says, its run started where a write or a spawn of it is refused, and [`Met::drive`] to go on with.
pub fn set_up(play: Play) -> Met {
    let Play {
        max_retries,
        says,
        verdict,
        first_verdict,
        first_records,
        claims,
        refused,
        api_refuses,
        outage,
        leaves,
        tells,
        asks_status,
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
    // The last line of `feature.rs` ends in the attempt's number. A later run of its gates keeps nothing. The
    // status is of this throwaway project's own record, as an operator beside the run reads it, so it is asked
    // without the fence a gate has, as every `rigger` of a test is ([`super::rigger_courier`]).
    let ok = match asks_status {
        true => json!(format!(
            r#"kept='{}'-$(sed -n '$s/.*#//p' feature.rs); [ -e "$kept" ] || (cd "$(git rev-parse --git-common-dir)/.." && env -u {STORE_FENCE_ENV} '{}' status) > "$kept""#,
            bin.join("status").display(),
            super::rigger_bin().display(),
        )),
        false => json!("true"),
    };
    let workflow = format!(
        r#"defaults:
  grounder: nop
  max_retries: {max_retries}
gates:
  ok: {{ run: {ok}, kind: core }}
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
    let emits = |data: &str| format!(r#""$RIGGER_TEST_BIN" emit DecisionMade '{data}' >&2"#);
    let first_records = first_records.map_or(":".to_string(), emits);
    let claim = if claims {
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        emits(&claiming("c-x", QUESTION_ID, a_harm()).to_string())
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
    'solo/adjudicator#0') {first_records}; echo '{first_verdict}' ;;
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
pub fn taken_by_the_seats(seats: &Path) -> String {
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
    pub fn envs(&self) -> [(&str, &str); 2] {
        fake_claude_env(&self.path, self.scratch.path())
    }

    /// Drive the run to its end.
    pub fn drive(&mut self) {
        let (out, err, _) = run_rigger_envs(self.project.path(), &["run"], &self.envs());
        self.ended(out, &err);
    }

    /// Keep what the driver that ended printed.
    pub fn ended(&mut self, out: String, err: &str) {
        self.output = format!("stderr:\n{err}\nstdout:\n{out}");
        self.out = out;
    }

    /// Start a driver of the run, and wait until the turn of a seat, or the gate, that `hold` stops is at
    /// work and the words of every turn of `others` are on record.
    pub fn drive_until(&self, hold: &StubHold, others: &[String]) -> LiveCall {
        let call = LiveCall::start(self.project.path(), &["run"], &self.envs());
        hold.await_held();
        self.await_spoken(others);
        call
    }

    /// Wait until the words of every turn of `turns` are on record.
    pub fn await_spoken(&self, turns: &[String]) {
        let spoken = || {
            let said = run_payloads(self.project.path(), TYPE_SPAWN_RESULT);
            turns
                .iter()
                .all(|id| said.iter().any(|of| of["id"] == **id))
        };
        assert!(wait_until_for(2400, spoken), "{turns:?} are on record");
    }

    /// What `rigger status` printed while the attempt numbered `attempt` was being built, its first gate at
    /// work, where that is kept ([`Play::asks_status`]).
    pub fn status_at(&self, attempt: u32) -> String {
        let kept = self.seats.path().join(format!("bin/status-{attempt}"));
        std::fs::read_to_string(kept).expect("a gate asked for the status")
    }

    pub fn launches(&self) -> PathBuf {
        self.fake.path().join("bin").join("launches")
    }

    /// The id of every spawn the run asked for, in order.
    pub fn asked(&self) -> Vec<String> {
        let requests = run_payloads(self.project.path(), TYPE_SPAWN_REQUESTED);
        let id = |request: serde_json::Value| request["id"].as_str().unwrap().to_string();
        requests.into_iter().map(id).collect()
    }

    /// Every spawn a session was started as, sorted.
    pub fn started(&self) -> Vec<String> {
        let launches = stand_in_launches(&self.launches());
        launches.into_iter().map(|launch| launch.spawn).collect()
    }

    /// The value of `flag` among the arguments the session of `spawn` was started with.
    pub fn flag(&self, spawn: &str, flag: &str) -> String {
        let launches = stand_in_launches(&self.launches());
        let launch = launches.iter().find(|launch| launch.spawn == spawn);
        flag_value(&launch.expect(spawn).argv, flag).to_string()
    }

    /// Each session started, by the spawn it was started as, with the spawn that began the session it
    /// continued, empty where it began its own; sorted.
    pub fn sessions(&self) -> Vec<(String, String)> {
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
    pub fn landed(&self) -> bool {
        self.out.contains("done: every unit integrated")
    }

    /// The cause of each attempt the piece was charged for.
    pub fn charged(&self) -> Vec<String> {
        let failed = run_payloads(self.project.path(), TYPE_UNIT_FAILED);
        let cause = |failed: &serde_json::Value| failed["cause"].as_str().unwrap().to_string();
        failed.iter().map(cause).collect()
    }

    /// What `path` holds at `revision`, without its last line break; `None` where it is not there.
    pub fn holds(&self, revision: &str, path: &str) -> Option<String> {
        git_answer(
            self.project.path(),
            &["show", &format!("{revision}:{path}")],
        )
    }

    /// Each gate that ran on the piece's own tree and each spawn asked for, in the order of the record, which shows that no
    /// reviewer was at work while the builder was.
    pub fn told(&self) -> Vec<String> {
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
    pub fn approved(&self) -> String {
        let events = read_run_events(self.project.path());
        let reviewed = events.iter().find(|event| {
            let said = || serde_json::from_slice::<serde_json::Value>(&event.data).unwrap();
            event.type_ == TYPE_UNIT_STATUS && said()["status"] == "reviewed"
        });
        reviewed.expect("it was approved").meta[META_WORKTREE_SHA].clone()
    }
}

/// What an account of `solo` answers about each of `files`.
pub fn answers_about(files: &[&str]) -> Value {
    let answer = |path: &&str| json!({"path": path, "account": IS_FOR});
    files.iter().map(answer).collect()
}

/// What the builder of a piece that [`Play::confirms`] answers about the two files it changed.
pub fn answers_in_the_room() -> Value {
    json!([
        {"path": "feature.rs", "account": IS_FOR},
        {"path": "base.rs", "holds": true},
    ])
}

/// What the piece `base` says the system is for, and then the builder of `solo`.
pub const SYSTEM_BEFORE: &str = "It counts.";
pub const SYSTEM_NOW: &str = "It counts to seven.";

/// What the piece `base` says the group of its two files is for, where the builder of `solo` deletes one.
pub const GROUP_IS_FOR: &str = "It counts and keeps the count.";

/// The id of the turn `turn` of `seat` at `attempt`.
pub fn turn(seat: &str, attempt: u32, turn: u32) -> String {
    format!("solo/{seat}#{attempt}~turn{turn}")
}
