//! Periphery for spec 234's meeting on a piece: the built binary drives a piece whose panel says
//! `meeting: true`, its reviewers and its builder in stand-in sessions that stay open behind every layer
//! `rigger run` starts a session through. GIVEN what each seat says turn by turn, WHEN the operator runs
//! the project, THEN the turns are asked for in exchanges, each seat has one session, what a turn was
//! given is what the others said, the decider is called only for what the room could not settle, and
//! `rigger status` names who checked the piece. `rigger validate` refuses a meeting with no builder; the
//! panels no meeting can be held on are among those `review_steps_periphery` validates.

use crate::common;
use common::cli::{
    emit_decision, init_event_log, install_fake_claude, project_of_agents, rigger_file,
    run_payloads, run_rigger, run_rigger_envs, run_rigger_ok, seed_on_the_run, temp_project,
    write_scaffold,
};
use common::fixtures::{
    a_harm, a_question, claiming, ev_value, raising, released_event, served_task,
    stand_in_launches, NOTHING, QUESTION_ID, RECORD_EACH_LAUNCH, REJECT_FEATURE,
};
use common::repo::{
    critique_stub_given, critique_stub_seat, flag_value, words_in, write_critique_stub,
};

use rigger::eventstore::META_REPLAY_KEY;
use rigger::ledger::{CAUSE_REJECT, TYPE_UNIT_FAILED, TYPE_UNIT_STATUS};
use rigger::run::{HOLD_BY_OPERATOR, TYPE_RUN_HELD};
use rigger::spawn::TYPE_SPAWN_REQUESTED;
use std::path::PathBuf;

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
    /// The type of event the log refuses, whose first holds the run and ends its driver: the log then takes
    /// them, an operator releases the run, and a second driver goes on from the record.
    refused: Option<&'a str>,
    /// Whether an outage is on record by then, so that the second driver has the piece at its next rerun.
    outage: bool,
}

/// Run `solo` as `play` says.
fn meet(play: Play) -> Met {
    let Play {
        max_retries,
        says,
        verdict,
        first_verdict,
        claims,
        refused,
        outage,
    } = play;
    let first_verdict = first_verdict.unwrap_or(verdict);
    let workflow = format!(
        r#"defaults:
  grounder: nop
  max_retries: {max_retries}
gates:
  ok: {{ run: "true", kind: core }}
stages:
  solo:
    agent: worker
    gates: [ok]
    on_pass: merge
    review: {{ meeting: true, lenses: [arch, sdet], adversary: hunter, adjudicator: judge }}
"#
    );
    let agents = ["worker", "arch", "sdet", "hunter", "judge"].map(|id| (id, "Take your part."));
    let project = project_of_agents(&agents, &workflow);
    let root = project.path();
    let seats = tempfile::tempdir().unwrap();
    write_critique_stub(seats.path(), &[NOTHING]);
    for (seat, words) in says {
        critique_stub_seat(seats.path(), seat, words);
    }
    init_event_log(root);
    let claim = if claims {
        emit_decision(root, &raising(QUESTION_ID, "wait?", &a_question()));
        let claim = claiming("c-x", QUESTION_ID, a_harm());
        format!(r#""$RIGGER_TEST_BIN" emit DecisionMade '{claim}' >&2"#)
    } else {
        ":".to_string()
    };
    // A turn of a meeting is taken by the seats' stand-in, which reads the messages that follow the first
    // and prints its own frames, so the arm ends as an `exec` and frames nothing itself.
    let arms = format!(
        r#"  *"Take your part."*)
{RECORD_EACH_LAUNCH}    case "$RIGGER_SPAWN" in
    'solo/lens:arch#0~turn1') {claim} ;;
    esac
    case "$RIGGER_SPAWN" in
    *'~turn'*)
        seat=${{RIGGER_SPAWN#solo/}}
        {{ printf '%s\n' "$first"; cat; }} |
            RIGGER_SPAWN="meeting/seat:${{seat%%#*}}#0" '{seats}' "$@" >&3
        exec true ;;
    solo/implementer#*) echo "// built by $RIGGER_SPAWN" >> feature.rs ;;
    'solo/adjudicator#0') echo '{first_verdict}' ;;
    solo/adjudicator#*) echo '{verdict}' ;;
    *) exit 1 ;;
    esac
    ;;
"#,
        seats = seats.path().join("bin").join("claude").display(),
    );
    let (fake, path) = install_fake_claude(&arms);
    let scratch = tempfile::tempdir().unwrap();
    let envs = common::cli::fake_claude_env(&path, scratch.path());
    if let Some(type_) = refused {
        let log = rusqlite::Connection::open(rigger_file(root, "events.db")).unwrap();
        log.execute_batch(&format!(
            "CREATE TRIGGER refuse BEFORE INSERT ON events WHEN NEW.type = '{type_}'
             BEGIN SELECT RAISE(ABORT, 'the log refuses it'); END;"
        ))
        .unwrap();
        let (out, err, ok) = run_rigger_envs(root, &["run"], &envs);
        assert!(!ok, "the refused write ends the driver: {out}\n{err}");
        assert_eq!(run_payloads(root, TYPE_RUN_HELD).len(), 1, "{err}");
        log.execute_batch("DROP TRIGGER refuse").unwrap();
        seed_on_the_run(root, released_event(HOLD_BY_OPERATOR, 0));
        if outage {
            let mark = serde_json::json!({"id": "solo", "status": OUTAGE, "attempt": 0});
            let mark = ev_value(TYPE_UNIT_STATUS, mark);
            let key = format!("solo/{OUTAGE}#0~0");
            seed_on_the_run(root, mark.with_meta(META_REPLAY_KEY, &key));
        }
    }
    let (out, err, _) = run_rigger_envs(root, &["run"], &envs);
    let output = format!("stderr:\n{err}\nstdout:\n{out}");
    Met {
        project,
        out,
        output,
        fake,
        seats,
    }
}

impl Met {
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
}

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
