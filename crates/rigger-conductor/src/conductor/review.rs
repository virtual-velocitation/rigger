use rigger_domain::agent::task_of;
use rigger_domain::questions;
use rigger_domain::review::{reviewers_of, standing_requests, start_turns};
use rigger_domain::review::{PieceMeeting, PieceRoom};

use super::{
    accounts, adjudicator_contract, adjudicator_roster, audit_id, check_in_contract,
    checkpoint_attempt, contextgraph, debug_escaped, degenerate_reviewer, emitted_verdict_approves,
    escaped_list, failed_key, failures_since, fan_out_lenses, fill, gate_evidence_block,
    gate_failure_cause, git_step, has_verdict_line, infra_fault, integrates, is_check_in,
    is_parked, is_parked_or_refused, json, last_mark, later_round_finders, ledger, logged_under,
    normalize_ws, output_tail, recorded_review_round_start_sha, recorded_review_tier, refusal_text,
    refused_unit_work, review_evidence, review_retry_window, review_roster, review_round_start_key,
    review_step_role, review_tier_key, reviewed_key, reviewer_cache, reviewer_discipline,
    round_delta_base, round_findings, round_findings_block, round_reviewed_from, route_review_tier,
    safety, seats_of_the_meeting, spawn, spawn_crash, spawn_crash_of, spawn_failed, spawn_halt,
    spawn_id, spawn_request, spawn_retry_id, step_adjudicator, step_ordinal, step_roster,
    turn_mark_key, turns_of_the_meeting, unit_review_evidence, unstamped_round_authors,
    verdict_approves, verdict_compensates, verdictless_reviewer, AgentResult, BTreeMap, ChoiceTold,
    Error, Event, GateOutcome, GateSelection, Go, HashSet, InfraRetries, LaterRounds, Ordering,
    PacketChange, PriorFailure, RefusedRecord, RequiredItem, ReviewKind, ReviewOutcome,
    ReviewPacket, ReviewRound, ReviewStep, ReviewerOutput, RunAtMap, RunCtx, SpawnHalt, SpawnOpts,
    Stage, Step, TierRouting, TreeDuty, UnitTree, Value, CAUSE_INTEGRATE_CONFLICT, CAUSE_REJECT,
    META_MODEL_ALIAS, META_MODEL_RESOLVED, META_SPAWN, META_WORKTREE_SHA, REVIEW_ACCOUNT,
    REVIEW_ACCOUNT_ALL_DONE, REVIEW_CLOSING_ACCOUNT, REVIEW_ONLY_NO_ARTIFACT, ROLE_IMPLEMENTER,
    STATUS_CHECKS_START, STATUS_DOOR_CHECKS_START, STATUS_MEETING_SETTLED,
    STATUS_REVIEW_ROUND_START, STATUS_REVIEW_TIER, STREAM,
};
use crate::room::{self, speaking, Asked, Meeting, Session};
use crate::spawn_store;

/// The fault [`run_reviewer`](RunCtx::run_reviewer) says through [`Deps::log`](super::Deps::log) when the
/// GATING spawn `id` (`agent`'s `tier` in `stage`) exits with no verdict line and its review is
/// re-driven: what happened, that the unit is charged nothing, and the output's tail.
pub(super) fn no_verdict_line(
    stage: &str,
    tier: &str,
    agent: &str,
    id: &str,
    output: &str,
) -> String {
    format!(
        "stage {stage:?} {tier} {agent:?}: the reviewer exited with no verdict line on spawn \
         {id:?} - an infrastructure fault on the spawn, not a reject; the review is re-driven \
         once as a fresh attempt and the unit is charged nothing. Its output ended: {}",
        output_tail(output)
    )
}

/// What is recorded of a turn of a unit's meeting that was lost with nothing on record that ended it
/// ([`UnitMeeting::end_the_lost`]).
const LOST_TURN: &str = "no words of it were recorded before its meeting went on";

/// How a unit's meeting ended ([`RunCtx::confer`]).
enum Conferred {
    /// Every reviewer had nothing to add, and no claim waits for a verdict.
    Settled,
    /// The adjudicator is called on what is left, given this conversation.
    ForTheDecider(String),
    /// Nobody rules: the builder's last change is not as it must be for anybody to be asked about it, and it
    /// has no ask left to mend it. The review's outcome, which says what is wrong.
    Unmended(Box<ReviewOutcome>),
}

/// What the builder's last turn in its unit's meeting left that nobody else is asked about until it is
/// mended ([`UnitMeeting::take_in`]).
enum Unmended {
    /// The piece's account has no answer that fits for these files it leaves changed (spec 221).
    Silent(Vec<String>),
    /// Gates are red on it.
    Red(GateOutcome),
    /// Its turn was cut short, and git refuses to commit the tree it left, saying this.
    Refused(String),
}

/// A unit's meeting (spec 234) as its review holds it ([`room::hold`]): the domain's reading of it
/// ([`PieceMeeting`]) over the run's record, the spawn each of its turns is, and what its builder
/// changes in the unit's tree ([`Self::take_in`]).
struct UnitMeeting<'m, 'r> {
    run: &'m RunCtx<'r>,
    st: &'m Stage,
    /// The unit's tree, where every seat works.
    dir: &'m str,
    wt: Option<&'m dyn UnitTree>,
    room: &'m PieceRoom,
    /// The agent id of each reviewer, in the room's seat order.
    agents: &'m [String],
    /// Whether the unit is a speculation lane's.
    is_lane: bool,
    /// The REQUIRED list the builder of this attempt was handed.
    required: &'m [RequiredItem],
    /// The outages of the attempt, which one of its gates here is counted with.
    infra: &'m mut InfraRetries,
    /// The outcome the meeting ended on with nobody ruling ([`Conferred::Unmended`]).
    ended: Option<ReviewOutcome>,
}

impl<'m> UnitMeeting<'m, '_> {
    /// The meeting as the run's record holds it now.
    fn read(&self) -> Result<PieceMeeting<'m>, Error> {
        Ok(self.room.meeting(self.run.read_current_run()?))
    }

    /// END THE TURNS THAT WERE LOST, those `record` holds no end of while no seat is at work: one its driver
    /// died in, one the API refused, one whose session was over before it was asked. Each is recorded as
    /// failed ([`LOST_TURN`]), never over a result that ended it, so a turn that is under way no more is on no
    /// list of what is. It is no turn its seat has had, as no failed one is: the seat is asked anew for it.
    fn end_the_lost(&self, record: &PieceMeeting) -> Result<(), Error> {
        for id in record.unended() {
            let lost = spawn::SpawnResult::failed(id, LOST_TURN);
            spawn_store::record_result_unless_ended(self.run.deps.store, &lost)
                .map_err(infra_fault)?;
        }
        Ok(())
    }

    /// TAKE IN WHAT THE BUILDER'S LAST TURN LEFT in the unit's tree, where that is not done yet
    /// ([`RunCtx::builders_turn`]), a turn cut short too: commit it as an attempt's work is
    /// ([`checkpoint_attempt`]), and where the piece's account does not answer for every file it leaves
    /// changed by then ([`Self::silent_files`], spec 221), return those, as after every turn until it does.
    /// Else, where the commit is not the one last judged, run every gate of the unit on it, an outage of
    /// one rerun uncharged ([`RunCtx::gates_past_outages`]). Green, it is the commit the round judges from
    /// now on ([`STATUS_REVIEW_ROUND_START`]). Red, this returns the gates' verdicts, and returns them again
    /// after a turn that left the tree as it was. Once those gates were started the turn's work is committed
    /// and its files answered for, so neither is looked at again, and what is in no commit then is a gate's
    /// that its driver died at, and is cleared. Git refusing the commit is the error, the tree left as the
    /// builder left it; but of a turn `record` holds no words of, cut short, the refusal is returned for the
    /// builder to mend, as a halted builder is told of it.
    fn take_in(&mut self, record: &PieceMeeting) -> Result<Option<Unmended>, Error> {
        let UnitMeeting {
            run,
            st,
            dir,
            wt,
            room,
            ..
        } = *self;
        let (unit, attempt) = (&*st.name, room.attempt);
        let Some(turn) = run.builders_turn(st, attempt)? else {
            return Ok(None);
        };
        let marks = run.recorded(&[ledger::TYPE_UNIT_STATUS])?;
        let started = turn_mark_key(unit, STATUS_CHECKS_START, attempt, turn);
        let is_committed = logged_under(&marks, &started).is_some();
        if let Some(wt) = wt {
            git_step(wt.ensure_present())?;
            if is_committed {
                git_step(wt.restore_reviewed_sha(&self.run.deps.trees.head(dir)))?;
            }
        }
        if !is_committed {
            match checkpoint_attempt(wt, unit, attempt) {
                Err(e) if refused_unit_work(&e) => {
                    let has_ended = record.spoken(&room.turn_id(ROLE_IMPLEMENTER, turn)).is_ok();
                    return match has_ended {
                        true => Err(e),
                        false => Ok(Some(Unmended::Refused(refusal_text(&e)))),
                    };
                }
                taken => taken?,
            }
            let silent = self.silent_files()?;
            if !silent.is_empty() {
                return Ok(Some(Unmended::Silent(silent)));
            }
        }
        let left = self.run.deps.trees.head(dir);
        let statuses = [STATUS_CHECKS_START, STATUS_REVIEW_ROUND_START];
        let judged = last_mark(&marks, unit, attempt, &statuses);
        let sha = judged.and_then(|(_, mark)| mark.meta.get(META_WORKTREE_SHA));
        let is_changed = sha.map_or("", String::as_str) != left;
        let mark = |status: &str, sha: &str| {
            let key = turn_mark_key(unit, status, attempt, turn);
            run.mark_commit(&key, unit, status, attempt, sha)
        };
        if is_changed {
            mark(STATUS_CHECKS_START, &left)?;
        }
        if is_changed || judged.is_some_and(|(status, _)| status == STATUS_CHECKS_START) {
            let gates = run.gates_past_outages(unit, attempt, self.infra, |ordinal| {
                run.run_gates_at(st, dir, attempt, ordinal, GateSelection::Exhaustive)
            })?;
            if !gates.pass {
                return Ok(Some(Unmended::Red(gates)));
            }
        }
        // Read again: a gate may commit what it writes, as the attempt's own checks may.
        mark(STATUS_REVIEW_ROUND_START, &self.run.deps.trees.head(dir))?;
        Ok(None)
    }

    /// The files the piece leaves changed in its tree that the account its builder told last, as it handed
    /// its work back or in a turn here, has no answer that fits for ([`RunCtx::silent_files`]); none where
    /// it owes no account or has no tree of its own.
    fn silent_files(&self) -> Result<Vec<String>, Error> {
        let UnitMeeting { run, st, wt, .. } = *self;
        let Some((of, wt)) = run.owes_account(st).zip(wt) else {
            return Ok(Vec::new());
        };
        let records = run.read_current_run()?;
        let built = accounts::handed_back_by(&records, &st.name, self.room.attempt);
        run.silent_files(&records, &built, of, wt)
    }

    /// What the builder is given of the `files` its account has no answer for: what is on record of each
    /// ([`RunCtx::silent_block`]), as its hand-back's refusal gives it.
    fn told_silent(&self, files: &[String]) -> Result<String, Error> {
        let records = self.run.read_current_run()?;
        let built = accounts::handed_back_by(&records, &self.st.name, self.room.attempt);
        let told = self.run.silent_block(&records, &built, self.dir, files)?;
        Ok(PieceMeeting::silent(&told))
    }

    /// What `seat`'s open session is given ahead of the words it was not given, a reviewer's: what the
    /// builder changed since that seat was last asked, with the gates' verdicts on the commit the round
    /// judges now, and the unit's account where it was told again since. Empty where nothing changed.
    fn changed_since_asked(&self, record: &PieceMeeting, seat: &str) -> Result<String, Error> {
        let UnitMeeting {
            run,
            st,
            dir,
            wt,
            room,
            is_lane,
            ..
        } = *self;
        let (unit, attempt) = (&*st.name, room.attempt);
        let now = run.read_current_run()?;
        let asked_at = record.asked_at(seat);
        let then = &now[..now.partition_point(|event| event.position < asked_at)];
        let judged = |events: &[Event]| {
            recorded_review_round_start_sha(events, unit, attempt).unwrap_or_default()
        };
        let (was, is) = (judged(then), judged(&now));
        let change = match was == is {
            true => String::new(),
            false => {
                gate_evidence_block(&now, unit, &is)
                    + &run.packet_from(st, wt, &is, Some(was), Vec::new())
            }
        };
        let told = |events: &[Event]| run.account_told(st, wt, dir, attempt, is_lane, events);
        let (was, is) = (told(then)?, told(&now)?);
        let account = if was == is { "" } else { &*is };
        Ok(PieceMeeting::changed(&change, account))
    }

    /// Record the request of the `turn`-th turn of `seat`, which is asked with `message`: by its open
    /// session where it `is_open`, else by a session started on it. A reviewer runs as any reviewer of the
    /// unit does ([`RunCtx::reviewer_spawn_opts`]), a verdict following its claims; the builder as its own
    /// agent over the unit's own build cache, asked before it stops whether what it leaves in the tree can
    /// be committed, as it is ([`Self::take_in`]). What a reviewer left there is put back before the
    /// builder is asked ([`RunCtx::guard_review_round_tree`]), so no commit of the builder's holds it.
    fn request(&self, seat: &str, turn: u32, message: &str, is_open: bool) -> Result<Asked, Error> {
        let UnitMeeting { run, st, dir, .. } = *self;
        let (id, attempt) = (self.room.turn_id(seat, turn), self.room.attempt);
        let of_the_seat = self.room.reviewers.iter().position(|role| role == seat);
        let (agent_id, cache) = match of_the_seat {
            Some(at) => (
                &self.agents[at],
                reviewer_cache(run.deps.spawn_markers, dir, seat),
            ),
            None => (&st.agent, crate::spawn::unit_cache_sibling(dir)),
        };
        let is_reviewer = of_the_seat.is_some();
        if !is_reviewer {
            run.guard_review_round_tree(self.wt, dir, st, attempt)?;
        }
        let builds_in = self.wt.filter(|_| !is_reviewer);
        let opts = SpawnOpts {
            verdict_follows: is_reviewer,
            isolation: builds_in.is_some(),
            tree_duty: builds_in.map_or(TreeDuty::None, |wt| TreeDuty::Checkpoint {
                branch: wt.branch().to_string(),
            }),
            ..run.reviewer_spawn_opts(
                &id,
                seat,
                agent_id,
                dir,
                attempt,
                is_reviewer,
                st,
                &[],
                cache,
            )?
        };
        let agent = run.stage_agent(st, seat, agent_id, attempt)?;
        let (message, opts) = if is_open {
            (message.to_string(), opts)
        } else {
            self.starting(seat, message, opts)?
        };
        let request = spawn_request(&agent, &message, &opts);
        let root = run.scratch_root();
        spawn_store::park_in_run(run.deps.store, &request, &run.run_id, &root)
            .map_err(infra_fault)?;
        Ok(Asked {
            seat: seat.to_string(),
            turn: id,
            message,
            starts: (!is_open).then_some((agent, opts)),
        })
    }

    /// The prompt a session of `seat`'s is started on, and `opts` with the session it continues where one
    /// is on record: the one its last turn ran as, here or in an earlier attempt's meeting, and of the builder
    /// before its first turn the one that built this attempt. Either is given the gates' verdicts, what the
    /// round judges now ([`RunCtx::meeting_packet`]) and `opening`, the meeting's own words to it, every word
    /// said so far among them; a session that continues none is given all else the unit's reviewers are, its criterion first, and the builder's how the
    /// account it may have to record again is told.
    fn starting(
        &self,
        seat: &str,
        opening: &str,
        opts: SpawnOpts,
    ) -> Result<(String, SpawnOpts), Error> {
        let UnitMeeting {
            run,
            st,
            dir,
            wt,
            is_lane,
            required,
            ..
        } = *self;
        if let Some(wt) = wt {
            git_step(wt.ensure_present())?;
        }
        let is_builder = seat == ROLE_IMPLEMENTER;
        let duties = match is_builder {
            true => {
                let owes = run.owes_account(st);
                let (plan, ask) = run.account_ask(st, owes, &run.read_current_run()?, wt)?;
                plan + &ask
            }
            false => reviewer_discipline(run.reviewer_has_build_cache(dir)?),
        };
        let packet = run.meeting_packet(st, dir, wt, opts.attempt, is_lane, required)?;
        let base = run.review_base_prompt(st, dir, opts.attempt, &packet)?;
        let prompt = task_of([base.trim_end(), duties.trim_start(), opening]);
        let evidence = run.review_gate_evidence(st, dir)? + &packet;
        let resume = task_of([evidence.trim(), opening]);
        let before = opts.attempt + 1;
        Ok((
            prompt,
            run.continue_session(opts, seat, before, Some(resume))?,
        ))
    }
}

impl<'m> Meeting for UnitMeeting<'m, '_> {
    type Record = PieceMeeting<'m>;

    /// Once no seat is at work, end the turns that were lost ([`Self::end_the_lost`]) and take in what the
    /// builder's last turn left ([`Self::take_in`]). Where files of it are unanswered, or its gates are red,
    /// ask the builder alone, with which files or what the gates said, or end the meeting on them where it
    /// has no ask left; where git refused what a turn cut short left, ask it alone too, with the refusal.
    /// Else ask every seat the record has asked for a turn ([`PieceMeeting::asks`]), a reviewer's open
    /// session given what changed since it was last asked; all their requests are recorded before one of
    /// them is given its message. While the run is held nobody is asked and no
    /// request is recorded ([`AgentDriver::await_release`](rigger_domain::agent::AgentDriver::await_release)),
    /// and a hold that cannot be read is an outage of the attempt, as it is before a reviewer's launch.
    /// Hear while any is at work; else the room is quiet, and the meeting over.
    fn step(
        &mut self,
        record: PieceMeeting<'m>,
        sessions: &[Session],
    ) -> Result<(PieceMeeting<'m>, room::Step), Error> {
        let at_work = speaking(sessions);
        let is_open = |seat: &str| sessions.iter().any(|s| s.open && s.seat == seat);
        let unmended = match at_work.is_empty() {
            true => {
                self.end_the_lost(&record)?;
                self.take_in(&record)?
            }
            false => None,
        };
        let mut ends_on = ReviewOutcome::rejected(String::new());
        let unmended = match unmended {
            Some(Unmended::Silent(files)) if !record.has_asks_left(ROLE_IMPLEMENTER) => {
                ends_on.unanswered = files;
                self.ended = Some(ends_on);
                return Ok((record, room::Step::Over));
            }
            Some(Unmended::Red(gates)) if !record.has_asks_left(ROLE_IMPLEMENTER) => {
                ends_on.red = Some(gates);
                self.ended = Some(ends_on);
                return Ok((record, room::Step::Over));
            }
            unmended => unmended,
        };
        let asks = |meeting: &PieceMeeting| match &unmended {
            Some(_) => vec![ROLE_IMPLEMENTER.to_string()],
            None => meeting.asks(&at_work),
        };
        let asked = asks(&record);
        if let Some(first) = asked.first() {
            let turn = self.room.turn_id(first, record.next_turn(first)?);
            let released = self.run.deps.driver.await_release(&turn);
            released.map_err(|e| match is_parked(&e) {
                true => e,
                false => spawn_crash_of(&self.st.name, first, &e),
            })?;
        }
        // What each seat is given ahead of its own message.
        let mut ahead: BTreeMap<String, String> = BTreeMap::new();
        for seat in asked {
            let given = match &unmended {
                Some(Unmended::Silent(files)) => self.told_silent(files)?,
                Some(Unmended::Red(red)) => PieceMeeting::red_gates(&red.evidence),
                Some(Unmended::Refused(why)) => {
                    let refused = PriorFailure {
                        refusal: why.clone(),
                        ..PriorFailure::default()
                    };
                    refused.block(&self.st.name, self.room.attempt)
                }
                None if is_open(&seat) && seat != ROLE_IMPLEMENTER => {
                    self.changed_since_asked(&record, &seat)?
                }
                None => String::new(),
            };
            ahead.insert(seat, given);
        }
        let messages = |meeting: &PieceMeeting| {
            let message = |seat: String| {
                let message = match is_open(&seat) {
                    true => meeting.asking(&seat),
                    false => meeting.opening(&seat),
                };
                let given = ahead.get(&seat).cloned().unwrap_or_default();
                (seat, given + &message)
            };
            asks(meeting).into_iter().map(message).collect()
        };
        let mut requested: Vec<Asked> = Vec::new();
        let request = |seat: &str, turn: u32, message: &str| {
            requested.push(self.request(seat, turn, message, is_open(seat))?);
            Ok::<_, Error>(())
        };
        let next = |meeting: &PieceMeeting, seat: &str| meeting.next_turn(seat);
        let (record, turns) = start_turns(record, messages, next, || self.read(), request)?;
        let is_started = |asked: &Asked| {
            let mut turns = turns.iter();
            turns.any(|(seat, turn, _)| self.room.turn_id(seat, *turn) == asked.turn)
        };
        requested.retain(is_started);
        let step = match (requested.is_empty(), at_work.is_empty()) {
            (false, _) => room::Step::Ask(requested),
            (true, false) => room::Step::Hear,
            (true, true) => room::Step::Over,
        };
        Ok((record, step))
    }

    /// Nobody outside the room speaks in it, so the record is read again only once a session was heard.
    fn read_again(&mut self, heard: bool) -> Result<Option<PieceMeeting<'m>>, Error> {
        heard.then(|| self.read()).transpose()
    }

    /// Why a turn recorded none is told as [`Self::cause`] tells a session's error.
    fn spoken(&self, record: &PieceMeeting<'m>, id: &str) -> Result<String, Option<String>> {
        let told = |why: String| self.cause(&Error(why));
        record.spoken(id).map_err(|why| why.map(told))
    }

    /// Nothing more to note: the words are on the run's record.
    fn said(&self, _seat: &str, _words: &str) {}

    fn line(&self, id: &str, said: &str) -> String {
        format!("{id}: {said}")
    }

    fn log(&self, line: &str) {
        (self.run.deps.log)(line);
    }

    /// An outage of the attempt, uncharged, as a reviewer's is.
    fn lost_twice(&self, line: String) -> Error {
        spawn_crash(line)
    }
}

impl RunCtx<'_> {
    /// Select the review panel for a unit by its observable risk (spec 03 / spec 13
    /// unit 4), routing to the LIGHT or FULL tier via [`route_review_tier`] over the
    /// unit's [`effective_review_panel`](crate::config::Workflow::effective_review_panel).
    /// `blast_radius` is the unit's `.safe` structural blast-radius view (spec 16 unit 3), passed down from
    /// [`review_unit`](RunCtx::review_unit) via a separate
    /// [`grounded_blast_radius`](RunCtx::grounded_blast_radius) call - the UNCAPPED
    /// structural-width superset on the symbols grounder, the grounded seed with
    /// `grep` or `nop`, and under each the files the planner named for the unit - and
    /// `flapped` is whether the unit's gates flapped (it took remediation to reach green).
    /// Which of those files the run branch's tree holds is read as the unit is routed
    /// ([`run_branch_holds`](RunCtx::run_branch_holds)); in a run with no repository, which has
    /// no such tree, each counts as held. When the effective panel carries no `tiers` policy,
    /// every unit routes to the full panel unchanged.
    pub(super) fn select_review_panel<'a>(
        &'a self,
        st: &'a Stage,
        blast_radius: &[String],
        flapped: bool,
    ) -> TierRouting<'a> {
        route_review_tier(
            self.cfg.workflow.effective_review_panel(st),
            blast_radius,
            |file| self.run_branch_holds(file).unwrap_or(true),
            flapped,
        )
    }

    /// Log a unit's review-tier routing decision with its inputs (spec 03 / spec 13
    /// unit 4: "every routing decision logged with its inputs"). Rides the existing
    /// `UnitStatus` vocabulary as the fold-neutral [`STATUS_REVIEW_TIER`] marker - a
    /// token `Status::parse` does not recognize, so folding leaves the unit's status
    /// untouched and adds NO new event type (spec 13 global constraint); the routing
    /// inputs land in the unit's evidence (all stringified - evidence is
    /// `BTreeMap<String, String>`). Keyed per unit + attempt so a resumed run
    /// re-appends it exactly once. Called ONLY when a depth policy is configured, so a
    /// workflow without tiers emits nothing new - the shipped default is byte-for-byte
    /// unchanged.
    pub(super) fn log_review_tier(
        &self,
        st: &Stage,
        attempt: u32,
        routing: &TierRouting,
    ) -> Result<(), Error> {
        self.emit_keyed(
            &review_tier_key(&st.name, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": STATUS_REVIEW_TIER,
                "evidence": {
                    STATUS_REVIEW_TIER: routing.tier,
                    "blast-radius": routing.blast_radius.to_string(),
                    "threshold": routing.threshold.to_string(),
                    "high-risk-path": routing.high_risk_hit.clone().unwrap_or_default(),
                    "empty-radius": routing.empty_radius.to_string(),
                    "flapped": routing.flapped.to_string(),
                },
            }),
        )
    }

    /// Build a REVIEWER's spawn options. A reviewer writes no code to integrate, but
    /// it still has tools that touch the filesystem (every review agent has `Bash`;
    /// the sdet lens has `Edit`/`Write`), so it must NOT run in the live main checkout
    /// either - a `sed -i`, an `Edit`, a stray `git checkout` would corrupt the very
    /// repo the run integrates into. The faithful, read-only-intent cwd is the code
    /// the reviewer is judging: the UNIT'S worktree (where the implementer committed
    /// the diff under review). So a reviewer runs IN that worktree - it reads the
    /// unit's actual code, and any accidental write lands in the throwaway worktree,
    /// never the main repo. `assert_isolated_cwd` enforces the dir is a real worktree. The builder's
    /// seat in its unit's meeting (spec 234) runs on them too, but that what it writes there is its
    /// work, which the meeting commits ([`UnitMeeting::take_in`]).
    // The reviewer coordinates (id, tier role, agent, worktree dir, attempt, parallelism,
    // stage, roster, build cache) are each a distinct spawn input threaded straight into one
    // SpawnOpts; the same primitive-argument shape run_reviewer carries, allowed for the same
    // reason.
    pub(super) fn reviewer_spawn_opts(
        &self,
        id: &str,
        role: &str,
        agent_id: &str,
        dir: &str,
        attempt: u32,
        parallel: bool,
        st: &Stage,
        // The routed review roster (spec 67, criterion 4): empty for a lens, else the role tokens
        // of every review step before this spawn's ([`step_roster`]) - always the CALLER's
        // already-computed value (`run_reviewer`'s own `reviews` parameter), never re-derived
        // here.
        reviews: &[String],
        // The build cache this spawn builds into ([`Self::spawn_env`]), the CALLER's to name: a
        // reviewer's own ([`reviewer_cache`]), or the unit's for the sdet-author.
        cache: Option<String>,
    ) -> Result<SpawnOpts, Error> {
        self.assert_isolated_cwd(role, agent_id, dir)
            .map_err(|refused| infra_fault(refused.0))?;
        let agent_def = self.stage_agent(st, role, agent_id, attempt)?;
        let site = self.spawn_env(&self.build_env()?, cache);
        Ok(SpawnOpts {
            system_prompt: self.build_system_prompt(&agent_def),
            dir: dir.to_string(),
            // A reviewer runs in the unit's existing worktree; it does not own a
            // fresh isolated worktree of its own (it must not get its writes merged).
            isolation: false,
            parallel,
            blast_radius: self.grounded_seed(st),
            // The reviewer's deterministic spawn id (its tier's role token + this
            // review's attempt), so a driver answers it from the log or parks it the
            // same way it does the implementer.
            id: id.to_string(),
            unit: st.name.clone(),
            stage: st.name.clone(),
            // The live work-line: the unit's criterion, so a reviewer spawn narrates the
            // WORK it is judging, not just `{unit}:{stage}` (spec 19a, c4).
            title: st.coverage.trim().to_string(),
            // The attempt the driver resolves this spawn's model for. The conductor stamps the
            // adjudicator's alias for the same attempt, so the two agree whether the model is
            // its persona's, a `model_ladder` rung or a chosen one.
            attempt,
            run_id: self.run_id.clone(),
            // The ONE build-environment authority resolved at the caller's `cache` - the
            // unit's own for the sdet-author, a reviewer's own for a reviewer - so a reviewer's
            // reproduction never builds into the cache the unit's gates or another reviewer use.
            env: site.vars,
            build_cache: site.cache,
            reviews: reviews.to_vec(),
            // The headless host and the cli driver read `settings_json`; the other drivers
            // ignore it.
            settings_json: String::new(),
            // A fresh session; `continue_prior_session` points a later round's spawn at the
            // session to continue.
            resumed_from: String::new(),
            resume_task: String::new(),
            ..self.spawn_opts()
        })
    }

    /// A REVIEW ROUND LEAVES THE TREE IT REVIEWED (spec 103, criterion 6, round 3,
    /// closing sdet-u103c6-r3-round-start-sha-live-not-log-derived-across-a-park): the
    /// round-start sha every guard in [`Self::review_unit`] restores residue against must
    /// itself be LOG-DERIVED, never a live `worktree::head_sha_of` read repeated on every
    /// entry into that function. A live re-read silently adopts an EARLIER tier's already-
    /// committed residue as the round's own new baseline the instant that tier's park -
    /// crossing tiers within one call (an earlier tier commits residue and returns `Ok`,
    /// a later tier parks), or a same-call SIBLING park in a concurrent chunk (one lens
    /// commits residue and returns `Ok` while a co-chunked sibling parks, so the chunk's
    /// own aggregated `Err` is the park, not a genuine error - see
    /// `run_review_agents_concurrently`) - makes `guard_review_round_tree_on_tier_err`
    /// skip its restore (correctly: an in-flight park has not resolved yet, so THIS call
    /// could not have left new residue) and this exact `(unit, attempt)` is entered again,
    /// either later in the SAME process's next step or by a wholly resumed process.
    ///
    /// Stamps a NEW dedicated, replay-keyed [`STATUS_REVIEW_ROUND_START`] mark
    /// ([`review_round_start_key`]) the FIRST time `review_unit` is entered for this
    /// `(unit, attempt)` - `attempt` is already lane-keyed on the speculation path
    /// (`review_unit`'s own `attempt` parameter IS the candidate's `lane` there) - carrying
    /// the sha `dir` holds at THAT moment, before any tier has run. A later re-entry for
    /// the SAME `(unit, attempt)` finds the key already in
    /// [`replayed_keys`](RunCtx::replayed_keys) (seeded from this run's own history at
    /// construction, or inserted by an earlier entry this same process) and reads the
    /// stamped value back via [`recorded_review_round_start_sha`] instead of re-deriving
    /// it, so a tier's residue from the FIRST entry never becomes a later entry's baseline. What the
    /// unit's builder changes in its meeting does (spec 234): the meeting stamps one more mark once
    /// every gate is green on that commit, and the last one is the value read back.
    ///
    /// Deliberately never repurposes the `verified` stamp (round 3,
    /// adv-u103c6-r3-fix-direction-fails-on-speculation-path): on the single-lane path
    /// `verified` is emitted immediately before this same call and would be self-consistent
    /// there, but the speculation phase-B call site (`run_speculation`) runs `review_unit`
    /// BEFORE that lane's own `verified`/`green` are ever emitted - they are deferred to
    /// [`Self::emit_speculation_winner_status`], which runs only for the WINNING lane,
    /// strictly after `review_unit` already returned. `verified` has no durable value yet
    /// at the speculation call site's entry, so reading it there would silently
    /// reintroduce the exact live-read bug this function exists to close.
    pub(super) fn review_round_start_sha(
        &self,
        unit: &str,
        attempt: u32,
        dir: &str,
    ) -> Result<String, Error> {
        let key = review_round_start_key(unit, attempt);
        if self.replayed_keys.contains(&key) {
            let events = self.read_current_run()?;
            return Ok(recorded_review_round_start_sha(&events, unit, attempt).unwrap_or_default());
        }
        let sha = self.deps.trees.head(dir);
        self.mark_commit(&key, unit, STATUS_REVIEW_ROUND_START, attempt, &sha)?;
        Ok(sha)
    }

    /// Record, once under `key`, the mark `status` of `unit` at `attempt` on the commit `sha`.
    fn mark_commit(
        &self,
        key: &str,
        unit: &str,
        status: &str,
        attempt: u32,
        sha: &str,
    ) -> Result<(), Error> {
        self.emit_keyed_meta(
            key,
            ledger::TYPE_UNIT_STATUS,
            json!({"id": unit, "status": status, "attempt": attempt}),
            &[(META_WORKTREE_SHA, sha)],
        )
    }

    /// The turn the builder of `st`'s unit was last asked for in its meeting at `attempt` (spec 234),
    /// while what it left in the unit's tree is not taken in ([`UnitMeeting::take_in`]); `None` at any
    /// other time. Until then the tree is the builder's, and what it holds is its work. The run's record
    /// says which, never [`replayed_keys`](RunCtx::replayed_keys), which hold the key of a mark whose
    /// write failed too.
    fn builders_turn(&self, st: &Stage, attempt: u32) -> Result<Option<u32>, Error> {
        if !self.meets(st) {
            return Ok(None);
        }
        let unit = &*st.name;
        let run = self.recorded(&[spawn::TYPE_SPAWN_REQUESTED, ledger::TYPE_UNIT_STATUS])?;
        let of_the_builder = turns_of_the_meeting(&run, unit, attempt)
            .filter(|(id, _)| spawn::spawn_role(id) == ROLE_IMPLEMENTER);
        let last = of_the_builder
            .filter_map(|(id, _)| spawn::turn_of(&id))
            .max();
        let is_taken_in = |turn: &u32| {
            let mark = turn_mark_key(unit, STATUS_REVIEW_ROUND_START, attempt, *turn);
            logged_under(&run, &mark).is_some()
        };
        Ok(last.filter(|turn| !is_taken_in(turn)))
    }

    /// A LATER REVIEW ROUND of `st`'s unit at `attempt`, which reviews the delta since the round that
    /// sent the unit back ([`Self::round_delta`]) against the `required` list that round left open;
    /// `None` on a first round, which reviews the whole unit.
    fn later_round(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        attempt: u32,
        required: &[RequiredItem],
    ) -> Option<ReviewRound> {
        let (base, delta) = self.round_delta(wt, &st.name, attempt)?;
        Some(ReviewRound {
            base,
            delta,
            required: required.to_vec(),
            audit: audit_id(&st.name, attempt),
            check_in: self.owes_the_runs_account(st),
        })
    }

    /// The account `st`'s writer recorded with the change a review judges in the tree at `dir` (spec 218),
    /// as `events` hold it and a reviewer is given it: a speculation lane's own, that at `attempt`, where
    /// it `is_lane`, else the unit's newest. The check-in's, which is never raced, is the run's closing
    /// account, given with the run it is of. Either is followed by what it answers about each file the
    /// change leaves changed ([`Self::answers_block`], spec 221) and what there is of the parts of the
    /// project that every file the change touches in the unit's tree `wt` is in or, deleted, was
    /// ([`Self::parts_block`]), as git has it of the commit the round judges by `events`
    /// ([`UnitTree::changed_by`]), whether an answer names it or not.
    fn account_told(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        dir: &str,
        attempt: u32,
        is_lane: bool,
        events: &[Event],
    ) -> Result<String, Error> {
        let (told, files, parts) = if self.owes_the_runs_account(st) {
            let Some(account) = accounts::of_run(events) else {
                return Ok(String::new());
            };
            let told = closing_block(&account) + &self.run_plan(st, events, dir)?;
            (told, account.files, account.parts)
        } else {
            let lane = spawn_id(&st.name, ROLE_IMPLEMENTER, attempt);
            let account = match is_lane {
                true => accounts::account_of(events, &lane),
                false => accounts::of_piece(events, &st.name),
            };
            let Some(account) = account else {
                return Ok(String::new());
            };
            let told = account_block(std::slice::from_ref(&account));
            (told, account.files, account.parts)
        };
        let answers = self.answers_block(events, dir, &st.name, &files)?;
        let judged = recorded_review_round_start_sha(events, &st.name, attempt);
        let judged = wt.zip(judged.filter(|sha| !sha.is_empty()));
        let touched = judged.map(|(wt, sha)| git_step(wt.changed_by(&sha)));
        let touched = touched.transpose()?.unwrap_or_default();
        let parts = self.parts_block(events, dir, &[(&st.name, &parts)], &touched)?;
        Ok(told + &answers + &parts)
    }

    /// What the seats and the decider of the meeting on `st`'s unit at `attempt` are given of what the
    /// round judges in the tree at `dir`, read now: the unit's account ([`Self::account_told`]), the packet of the commit
    /// the round judges by now ([`Self::review_packet`]) and, on a later round, what it reviews
    /// ([`ReviewRound::reviews`]).
    fn meeting_packet(
        &self,
        st: &Stage,
        dir: &str,
        wt: Option<&dyn UnitTree>,
        attempt: u32,
        is_lane: bool,
        required: &[RequiredItem],
    ) -> Result<String, Error> {
        let events = self.read_current_run()?;
        let head = recorded_review_round_start_sha(&events, &st.name, attempt).unwrap_or_default();
        let round = self.later_round(st, wt, attempt, required);
        Ok(self.account_told(st, wt, dir, attempt, is_lane, &events)?
            + &self.review_packet(st, wt, &head, round.as_ref())
            + &round.map(|round| round.reviews()).unwrap_or_default())
    }

    /// THE ROUND DELTA: what unit `unit`'s worktree `wt` changed since its reviewers last
    /// judged it, as `(base, paths)` - `None` when no review round judged the unit before
    /// `attempt` (a first round has no delta: the whole unit is new), when that round judged
    /// a sha this worktree's branch never passed through (a sibling speculation lane's tip),
    /// when the unit has no worktree, or when the delta cannot be read: every reader then
    /// treats the round as a first one, reviewed whole. `base` is [`round_delta_base`]'s;
    /// `paths` are the direct two-dot diff from it
    /// ([`crate::worktree::DiffMode::Direct`]: `base` is in this branch's history) plus
    /// whatever the worktree holds uncommitted, so a delta read at the build seam, before the
    /// pre-gate commit, still sees the implementer's edits.
    pub(super) fn round_delta(
        &self,
        wt: Option<&dyn UnitTree>,
        unit: &str,
        attempt: u32,
    ) -> Option<(String, Vec<String>)> {
        let wt = wt?;
        let events = self.read_current_run().ok()?;
        let base = round_delta_base(&events, unit, attempt).filter(|base| {
            self.deps
                .trees
                .in_history(wt.dir(), base, "HEAD")
                .unwrap_or(false)
        })?;
        let trees = self.deps.trees;
        let mut paths = trees
            .diff_names(wt.dir(), &base, crate::worktree::DiffMode::Direct)
            .ok()?;
        paths.extend(trees.uncommitted(wt.dir()).ok()?);
        paths.sort();
        paths.dedup();
        Some((base, paths))
    }

    /// AN UNCHANGED TREE KEEPS ITS APPROVE: when a later review `round` of `unit` at `attempt`
    /// judges the very tree the round it reviews from approved ([`reusable_approve`]), the tree
    /// of `round_start_sha` in `wt` being the tree of the round's base, record
    /// that approve again as this attempt's `reviewed` status and return it, spawning no
    /// reviewer. Its evidence names the approve it reuses and the sha that round judged
    /// ([`approve_reused`]) above that approve's own evidence, with who settled that round where it
    /// was a meeting that did; it carries that round's
    /// adjudicator model and this round's start sha, `round_start_sha`. `None`, so the whole
    /// panel runs, when there is no such approve or the log cannot be read. The outcome names no
    /// compensation target: the round that rendered the verdict queued its own.
    pub(super) fn reuse_approve(
        &self,
        unit: &str,
        attempt: u32,
        round: &ReviewRound,
        tier: Option<&str>,
        wt: Option<&dyn UnitTree>,
        round_start_sha: &str,
    ) -> Result<Option<ReviewOutcome>, Error> {
        let Ok(events) = self.read_current_run() else {
            return Ok(None);
        };
        let same_tree = wt.is_some_and(|w| {
            self.deps
                .trees
                .same_tree(w.dir(), &round.base, round_start_sha)
                .unwrap_or(false)
        });
        let Some((key, approve)) = reusable_approve(&events, unit, attempt, round, tier, same_tree)
        else {
            return Ok(None);
        };
        let reviewed = approve.decode::<Value>().unwrap_or_default();
        let prior = reviewed["evidence"]["review"].as_str().unwrap_or_default();
        let settled = accounts::settlers(&reviewed).unwrap_or_default();
        let reason = format!("{}\n{prior}", approve_reused(&key, &round.base));
        if let Some(w) = wt {
            git_step(w.ensure_present())?;
        }
        let model = |name: &str| approve.meta.get(name).cloned().unwrap_or_default();
        self.emit_keyed_meta(
            &reviewed_key(unit, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": unit,
                "status": "reviewed",
                "evidence": unit_review_evidence(&reason, settled),
            }),
            &[
                (META_MODEL_ALIAS, &model(META_MODEL_ALIAS)),
                (META_MODEL_RESOLVED, &model(META_MODEL_RESOLVED)),
                (META_WORKTREE_SHA, round_start_sha),
            ],
        )?;
        Ok(Some(ReviewOutcome::approved(reason)))
    }

    /// THE REVIEW PACKET of the round that judges `head`, its round-start sha, in the unit
    /// worktree `wt` ([`ReviewPacket::block`]): the commits and hunks from the base of `round`,
    /// the round that sent the unit back, or on a first round from the unit's fork point, beside
    /// the whole unit's files from that fork point. A check-in stage's fork point is the run's
    /// recorded base ([`Self::run_base_env`]) when it is an ancestor of `head`, so the check-in
    /// reviews the whole run. Empty only when there is no worktree or no `head`; a `head` with
    /// no fork point, or a read that fails, renders the packet's header over the round's base,
    /// else the run's recorded base, else the empty tree ([`History::nothing`](rigger_domain::worktree::History::nothing)), so the
    /// read it names shows every line of `head` and never reads a range with no base.
    pub(super) fn review_packet(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        head: &str,
        round: Option<&ReviewRound>,
    ) -> String {
        let required = round.map(|r| r.required.iter().map(|item| item.path.clone()).collect());
        let base = round.map(|r| r.base.clone());
        self.packet_from(st, wt, head, base, required.unwrap_or_default())
    }

    /// [`Self::review_packet`] from `base`, or the unit's fork point where it is `None`, to `head`, the
    /// paths of `required` listed where the change leaves them untouched.
    fn packet_from(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        head: &str,
        base: Option<String>,
        required: Vec<String>,
    ) -> String {
        let Some(wt) = wt.filter(|_| !head.is_empty()) else {
            return String::new();
        };
        let run_base = is_check_in(st, &self.cfg.workflow.stages)
            .then(|| self.run_base_env().to_string())
            .filter(|base| {
                !base.is_empty()
                    && self
                        .deps
                        .trees
                        .in_history(wt.dir(), base, head)
                        .unwrap_or(false)
            });
        let fork = run_base.or_else(|| wt.fork_point(head).ok());
        let base = base
            .or_else(|| fork.clone())
            .unwrap_or_else(|| self.run_base_env().to_string());
        let base = if base.is_empty() {
            self.deps.trees.nothing(wt.dir())
        } else {
            base
        };
        let read = || {
            let fork = fork.as_deref()?;
            let files = self.deps.trees.diff_files(wt.dir(), fork, head).ok()?;
            let delta = if base == fork {
                files.clone()
            } else {
                self.deps.trees.diff_files(wt.dir(), &base, head).ok()?
            };
            Some(PacketChange {
                commits: self
                    .deps
                    .trees
                    .commits_between(wt.dir(), &base, head)
                    .ok()?,
                whole: format!("{fork}..{head}"),
                files,
                delta,
            })
        };
        ReviewPacket {
            change: read(),
            head: head.to_string(),
            required,
            base,
        }
        .block()
    }

    /// Run the review of THIS unit's diff over the routed panel's steps
    /// ([`ReviewPanel::steps`](crate::config::ReviewPanel::steps)), in step order, and return
    /// the outcome (whether it is approved, plus the adjudicator's verdict reasoning) (section 3.2).
    ///
    /// A panel that is a MEETING ([`ReviewPanel::meeting`](crate::config::ReviewPanel::meeting), spec
    /// 234) runs no step: its lenses and its adversary talk with the unit's builder, who changes the unit
    /// there ([`Self::confer`]). Where they settle it the unit is approved with no adjudicator called, and
    /// its `reviewed` evidence names them; where they cannot, the adjudicator is given their conversation
    /// and its verdict is the review's, as after steps. Either approves the commit the gates last judged
    /// green, the builder's last change included. Where gates are red on that change and the builder has
    /// no ask left, nobody rules and the outcome holds them ([`ReviewOutcome::red`]). What follows on the
    /// steps is of every other panel.
    ///
    /// The steps communicate THROUGH THE CONTEXT GRAPH - the system's actual cross-agent
    /// memory - not through the conductor hand-threading one agent's stdout into the
    /// next agent's prompt. A LENS step: the expert lenses review the diff in parallel and
    /// EMIT each finding as a ReviewFinding (the review_protocol); the projector folds
    /// each finding ABOUT the unit's files live. The ADVERSARY step GROUNDS after the steps
    /// before it, so `graph_context` already surfaces their findings, and it tries to
    /// prove them wrong, emitting its own findings the same way. The ADJUDICATOR step
    /// grounds last, reads every earlier step's findings
    /// from the graph, and renders the gating verdict - it approves ONLY on an
    /// explicit `approve` (fail-closed), blocking the merge otherwise no matter what
    /// the static gates said. So the steps inform each other via the graph
    /// (concurrent lenses see each other live via the side-car), never running
    /// mutually blind and never via spliced prompts. Each step's spawns carry its
    /// [`step_roster`], the role tokens of every earlier step's spawns (a lens step's is
    /// empty), as their `SpawnOpts::reviews`. The lenses/adversary/adjudicator
    /// review the unit (they produce no code), so they DON'T own a fresh worktree -
    /// but they still run IN the unit's worktree (`dir`), reading the actual code
    /// under review, never in the live main checkout where a stray Bash/Edit would
    /// corrupt the repo (the worktree-isolation fix). After the adjudicator approves,
    /// the unit is marked `reviewed` and its evidence carries the verdict reason
    /// (item 4). An empty panel runs no review and approves trivially (the historical
    /// behavior), and a panel with no adjudicator step approves once its steps ran.
    /// `defer_reviewed` (spec 13, unit 3): when TRUE the approved `reviewed` status is NOT
    /// emitted here - it is carried on the outcome (`adj_resolved`) for the winning speculation
    /// candidate to re-emit keyed by its lane. A candidate that is approved but does NOT win
    /// (a later exhaustive-red / blocked-integrate loser) must never fold the SHARED unit id to
    /// ledger `Status::Reviewed`, which would route a resume to the review-SKIPPING
    /// `ResumePhase::Reviewed` path on the canonical lane. The single-lane path passes FALSE and
    /// emits inline, byte-for-byte unchanged.
    ///
    /// `flapped` (spec 03 / spec 13 unit 4) is the gate-outcome risk signal: TRUE when this
    /// unit needed remediation to reach green, forcing the FULL panel even on a small radius.
    /// The caller derives it, because it does NOT coincide with `attempt` on every path: the
    /// single-lane path passes whether an attempt of the unit failed (a genuine remediation flap),
    /// which one that ended for a question did not, but the speculation
    /// path passes FALSE - a candidate's `lane` index is a parallel FIRST attempt in its own
    /// worktree, not a remediation, so reusing `attempt > 0` there would force every lane>0 to
    /// the FULL panel and fold a bogus `flapped=true` into the shared unit's evidence.
    ///
    /// `blast_radius` is the unit's `.safe` structural blast-radius view (spec 16 unit 3) - the
    /// UNCAPPED structural-width superset on the symbols grounder, the grounded seed with
    /// `grep` or `nop`, and under each the files the planner named for the unit - threaded in so
    /// the risk-tier routing (spec 03 / spec 13 unit 4) selects the LIGHT or FULL
    /// panel from the observable risk (blast-radius size, a high-risk-path hit, a radius the run
    /// branch holds no file of, or flapped gates) BEFORE running any step. With no depth policy configured, routing
    /// returns the effective panel unchanged and logs nothing, so behavior is byte-for-byte
    /// unchanged (tiering is opt-in).
    ///
    /// `any_parked` (spec 64 c1 round 4, sdet-u1c1-r3-unit-worktree-torn-down-beside-genuine-
    /// park) is the CALLER's out-of-band any-parked signal, passed straight through to
    /// [`Self::run_review_agents_concurrently`] for a lens step - the ONE step kind that runs a
    /// concurrent chunk where a genuine error can mask a co-chunked sibling's park in whichever
    /// single `Result` this function propagates. `run_stage` (the single-lane caller) reads it
    /// after `run_single_stage` returns, apart from the propagated `Result`, so a lens's park
    /// still keeps the unit's worktree even when a sibling lens in the SAME chunk genuinely
    /// errors and that error is (correctly) what this function's `?` propagates - the exact
    /// mirror, one level up, of the review-worktree fix `run_fan_out_stage` already applies to
    /// `run_fan_out_review_loop`. The adversary and adjudicator are single sequential spawns (no
    /// concurrent chunk to mask), so a park from either of THEM still shows up
    /// directly on the propagated `Result`, unchanged. `run_speculation`'s call site does not
    /// read the signal back (an Err from ANY step here already propagates out of its phase-B
    /// loop via `?` without touching any candidate's worktree, so it is already conservative);
    /// it passes a throwaway `AtomicBool` to satisfy this shared signature.
    ///
    /// `prior_required` is the REQUIRED list this attempt's implementer was handed. On a LATER
    /// review round - one whose unit an earlier round of the same branch judged
    /// ([`Self::round_delta`]) - every step reviews the delta since that round against it
    /// ([`ReviewRound`]); a reject's own REQUIRED list and choice ride back on the outcome. A
    /// later round whose tree is the one that earlier round approved reuses the approve and runs
    /// no step ([`Self::reuse_approve`]). `defer_reviewed` is a speculation lane's review: its
    /// adjudicator is told of no choice, since no attempt takes one a lane's reject states.
    ///
    /// `infra` is the stage run's infra reruns (F3), which an outage of a gate in the unit's meeting is
    /// counted with.
    // Each argument is a distinct, already-documented review input (stage, worktree dir,
    // attempt, the two routing/deferral flags, the blast-radius view, the caller's
    // any-parked out-param, the unit worktree object itself for the ensure-on-park
    // re-assert, and the REQUIRED list the round holds the unit to) - the same
    // primitive-argument shape `reviewer_spawn_opts` and `run_reviewer` carry, allowed for
    // the same reason.
    pub(super) fn review_unit(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        // The stage run's infra reruns (F3), whose ordinal picks the reviewers' retry window
        // ([`review_retry_window`]); none outside a unit stage's infra rerun.
        infra: &mut InfraRetries,
        flapped: bool,
        defer_reviewed: bool,
        blast_radius: &[String],
        any_parked: &std::sync::atomic::AtomicBool,
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4): the unit's
        // OWN worktree `dir` names, threaded straight to `run_reviewer` (via each step's
        // helper below) so it can re-assert immediately before EVERY step's spawn, and
        // read again immediately before this function's own `reviewed`-sha stamp -
        // never inferred or reconstructed here.
        wt: Option<&dyn UnitTree>,
        prior_required: &[RequiredItem],
    ) -> Result<ReviewOutcome, Error> {
        // Risk-tiered review depth (spec 03 / spec 13 unit 4): route this unit to the
        // LIGHT or FULL panel from its observable risk - the grounded blast-radius size,
        // any high-risk-path hit, and whether the gates `flapped` (the caller-supplied
        // gate-outcome signal) - BEFORE running any step. When a depth policy is
        // configured, LOG the decision with its inputs; when it is not, `routing.panel`
        // IS the effective panel and nothing is logged, so behavior is byte-for-byte
        // unchanged (tiering is opt-in).
        let routing = self.select_review_panel(st, blast_radius, flapped);
        if routing.policy {
            self.log_review_tier(st, attempt, &routing)?;
        }
        let panel = routing.panel;
        if panel.is_empty() {
            return Ok(ReviewOutcome::approved(String::new()));
        }
        // A REVIEW ROUND LEAVES THE TREE IT REVIEWED (spec 103, criterion 6): the sha
        // `dir` carries at THIS unit+attempt's first entry, before any step's spawn, is
        // the sha every step below is about to judge - the one ground truth
        // `guard_review_round_tree` restores to if a step's spawn leaves residue behind.
        // LOG-DERIVED on a later re-entry (round 3): see `review_round_start_sha`'s own
        // doc comment for why a live re-read here would silently adopt an earlier step's
        // already-committed residue as this round's new baseline.
        let mut round_start_sha = self.review_round_start_sha(&st.name, attempt, dir)?;
        let round = self.later_round(st, wt, attempt, prior_required);
        // AN UNCHANGED TREE KEEPS ITS APPROVE: a later round judging the tree the round it
        // reviews from approved reuses that approve and spawns no reviewer
        // ([`Self::reuse_approve`]). Speculation defers its `reviewed` status to the winning
        // lane, so a candidate always runs the panel.
        if let Some(round) = round.as_ref().filter(|_| !defer_reviewed) {
            let tier = routing.policy.then_some(routing.tier);
            if let Some(reused) =
                self.reuse_approve(&st.name, attempt, round, tier, wt, &round_start_sha)?
            {
                return Ok(reused);
            }
        }
        // THE REVIEW PACKET every step reads: the change this round judges, read from git once,
        // here, when the round starts.
        // It opens with the account its writer recorded with that change (spec 218), so a unit with
        // no worktree gives it too. A meeting reads its own as it goes ([`Self::meeting_packet`]).
        let packet = match panel.meeting {
            true => String::new(),
            false => {
                self.account_told(
                    st,
                    wt,
                    dir,
                    attempt,
                    defer_reviewed,
                    &self.read_current_run()?,
                )? + &self.review_packet(st, wt, &round_start_sha, round.as_ref())
            }
        };
        // THE STEP LOOP: the panel's review sequence ([`ReviewPanel::steps`]) runs in step order,
        // each step grounding AFTER every step before it, so `graph_context` surfaces their
        // findings, each step spawning under its [`review_step_role`] token, computed from
        // `steps()` so a resumed process mints what the first one minted, and carrying its
        // [`step_roster`]: the role tokens of every earlier step's spawns, empty for a lens step. A
        // lens step's lenses emit their findings to the graph (review_protocol); the projector
        // folds them ABOUT the unit's files live. The adversary tries to prove the steps before it
        // wrong and emits its own findings. A step waits for every lens of an earlier step to
        // FINISH, never for the first findings to appear: it weighs each lens's final position (a
        // lens with no finding reads as "clean" only once it has ended - until then it may still be
        // about to raise one), and a lens step's join is where a lens's park or error surfaces
        // before any later step spends a spawn. The adjudicator reads every earlier step's findings
        // from the graph and renders the gating verdict.
        let steps = panel.steps();
        // WHO A LATER ROUND RE-RUNS (`review.later_rounds`): under `finders`, the members whose
        // upheld findings sent the unit back and the adjudicator ([`later_round_finders`]), each
        // spawning under its own step's token, and each step handed only the members that ran;
        // `None` runs every member. A log that cannot be read runs every member.
        let finders = match (&round, panel.later_rounds) {
            (Some(round), LaterRounds::Finders) => {
                let tier = routing.policy.then_some(routing.tier);
                self.read_current_run().ok().and_then(|events| {
                    later_round_finders(&events, &st.name, attempt, round, &steps, tier)
                })
            }
            _ => None,
        };
        let runs = |token: &String| {
            finders
                .as_ref()
                .is_none_or(|members| members.contains(token))
        };
        let in_force = self.choice_in_force(st);
        let unit_agents = self.cfg.workflow.unit_agent_ids(st);
        let offered = self.deps.spawn_host.offered.as_deref();
        let told = (!defer_reviewed).then_some((&in_force, unit_agents.as_slice(), offered));
        let judged = step_adjudicator(&steps).is_some();
        let mut verdict = None;
        // A REVIEW ROUND LEAVES THE TREE IT REVIEWED even on a genuine crash (spec 103,
        // criterion 6, adv-u103c6-guard-skipped-on-tier-err): a step has no LATER step to
        // guard the tree on its behalf if ITS OWN spawn is what errors, and residue an
        // earlier step committed must not outlive that crash either, so each step guards
        // itself via `map_err` before the `?` unwinds, and so does a meeting.
        let guarded = |e| self.guard_review_round_tree_on_tier_err(wt, dir, st, attempt, e);
        // A re-entry past the approve reads the verdicts back for a lane whose tree is its landing's by
        // now, so it leaves that tree as it is.
        let guard = || match self.door_checks_started(&st.name, attempt) {
            true => Ok(()),
            false => self.guard_review_round_tree(wt, dir, st, attempt),
        };
        // A PANEL THAT IS A MEETING RUNS NO STEP (spec 234): its reviewers talk with the unit's builder
        // ([`Self::confer`]), and the adjudicator is called, given the conversation, only for what they
        // could not settle. The verdict it gives is the attempt's: a review entered again with one on record
        // acts on that ([`Self::verdict_given`]) and asks nobody. The rule on what lies outside a later
        // round's delta binds no meeting: a reject of it keeps every item, and each seat is told what the
        // round before required. The commit the round judges is the one its builder last left green there.
        let mut settled = String::new();
        let round = if panel.meeting {
            // `rigger validate` refuses a meeting with no adjudicator; an unknown one fails.
            let id = step_adjudicator(&steps).unwrap_or_default();
            if defer_reviewed {
                // A lane runs once, so what its meeting's outages came to is read where it is used.
                let run = self.read_current_run().map_err(guarded)?;
                *infra = InfraRetries::recorded(&run, &st.name, attempt);
            }
            let mut judged = self.verdict_given(&st.name, attempt).map_err(guarded)?;
            if judged.is_none() {
                let (roles, agents): (Vec<String>, Vec<String>) =
                    reviewers_of(&steps).into_iter().unzip();
                let met = self.confer(
                    st,
                    dir,
                    attempt,
                    wt,
                    (&roles, &agents),
                    defer_reviewed,
                    prior_required,
                    infra,
                );
                match met.map_err(guarded)? {
                    Conferred::Settled => settled = agents.join(", "),
                    Conferred::Unmended(outcome) => return Ok(*outcome),
                    Conferred::ForTheDecider(conversation) => {
                        guard()?;
                        let packet = self.meeting_packet(
                            st,
                            dir,
                            wt,
                            attempt,
                            defer_reviewed,
                            prior_required,
                        );
                        let packet = packet.map_err(guarded)? + &conversation;
                        let asked = self.run_adjudicator(
                            st,
                            id,
                            dir,
                            attempt,
                            infra.ordinal,
                            wt,
                            &roles,
                            None,
                            &packet,
                            told,
                        );
                        judged = Some(asked.map_err(guarded)?);
                    }
                }
            }
            round_start_sha = self.review_round_start_sha(&st.name, attempt, dir)?;
            verdict = judged.map(|judged| (id, judged));
            None
        } else {
            round
        };
        let in_sequence = steps.iter().enumerate().filter(|_| !panel.meeting);
        for (index, step) in in_sequence {
            let k = step_ordinal(&steps, index);
            let roster: Vec<String> = step_roster(&steps, index, review_step_role)
                .into_iter()
                .filter(runs)
                .collect();
            let agents: Vec<String> = step
                .agents()
                .iter()
                .filter(|agent| runs(&review_step_role(step.kind(), agent, k)))
                .cloned()
                .collect();
            if agents.is_empty() {
                continue;
            }
            let ran = match step {
                // Spec 64 c1 round 4: forward the CALLER's any-parked signal (see this
                // function's doc comment) rather than a throwaway local - `run_stage` reads it
                // back after `run_single_stage` returns, so the unit's own worktree survives a
                // lens park even when a co-chunked sibling's genuine error is what this call's
                // `?` propagates below.
                ReviewStep::Lenses(_) => self.run_review_agents_concurrently(
                    st,
                    &agents,
                    dir,
                    attempt,
                    infra.ordinal,
                    k,
                    any_parked,
                    wt,
                    round.as_ref(),
                    &packet,
                    &roster,
                    judged,
                ),
                ReviewStep::Adversary(id) => self.run_finding_reviewer(
                    st,
                    ReviewKind::Adversary,
                    id,
                    dir,
                    attempt,
                    infra.ordinal,
                    k,
                    wt,
                    round.as_ref(),
                    &packet,
                    &roster,
                    judged,
                ),
                ReviewStep::Adjudicator(id) => self
                    .run_adjudicator(
                        st,
                        id,
                        dir,
                        attempt,
                        infra.ordinal,
                        wt,
                        &roster,
                        round.as_ref(),
                        &packet,
                        told,
                    )
                    .map(|judged| verdict = Some((id.as_str(), judged))),
            };
            ran.map_err(guarded)?;
        }
        // The round's last result is now recorded (the last step's own spawn): guard the tree
        // BEFORE acting on the verdict either way, so a reject sees the judged sha too
        // (`failed_sha` below reads `dir` after this returns) and an approve's own stamp (right
        // below) never has to re-derive it.
        guard()?;
        let (adjudicator, (approved, reason, adj_resolved)) = match verdict {
            Some((id, judged)) => (Some(id), judged),
            // A meeting that settled approves the unit with no adjudicator called.
            None if !settled.is_empty() => (None, (true, String::new(), String::new())),
            // A panel with no adjudicator step renders no gating verdict, so it approves.
            None => return Ok(ReviewOutcome::approved(String::new())),
        };
        let alias = adjudicator.map(|id| self.agent_model(st, id, attempt));
        // A COMPENSATION target (spec 12, unit 4): the verdict may name a PRIOR integrated
        // unit as the real defect source, INDEPENDENTLY of whether it approves this unit.
        // Carried on the outcome so the run loop can roll that unit back after the wave.
        let compensate = verdict_compensates(&reason);
        let (approved, reason, required, run_at) = if approved {
            (true, reason, Vec::new(), RunAtMap::default())
        } else {
            self.split_reject(&st.name, attempt, infra.ordinal, round.as_ref(), reason)?
        };
        if approved {
            if defer_reviewed {
                // Speculation DEFERS the `reviewed` status to the winning candidate (see
                // `emit_speculation_winner_status`): emitting it here for a candidate that may
                // NOT win would fold the SHARED unit id to `Status::Reviewed`, and a resume of a
                // still-in-flight group would then route to the review-SKIPPING
                // `ResumePhase::Reviewed` path on the canonical lane - landing a non-selected
                // (possibly review-rejected) candidate UNREVIEWED. Carry the adjudicator's
                // resolved id so the winner path re-emits the deferred `reviewed` keyed by its
                // lane with the same audit metadata this inline emit would have.
                let mut outcome = ReviewOutcome::approved(reason);
                outcome.compensate = compensate;
                outcome.adj_resolved = adj_resolved;
                // THE sha this round judged (spec 103, criterion 6) - carried on the
                // outcome so the winning candidate's deferred `reviewed#{lane}` stamp
                // (`emit_speculation_winner_status`) can use it in place of a live
                // `self.deps.trees.head(dir)` read after real wall-clock work (the
                // exhaustive gate run, and on the merge path `integrate_and_emit`) has
                // had a chance to move `dir`'s tip past it.
                outcome.round_start_sha = round_start_sha;
                if !settled.is_empty() {
                    // Nothing else on record says so until the lane wins ([`Self::stood`]).
                    self.mark(&st.name, STATUS_MEETING_SETTLED, attempt, json!({}))?;
                }
                outcome.settled = settled;
                return Ok(outcome);
            }
            // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4,
            // adv-u3c3r3-reviewed-and-failed-sha-empty-sentinel-inversion, UPHELD):
            // `run_reviewer` re-asserted before the adjudicator's OWN spawn above, but
            // that spawn is itself real wall-clock time in which its OWN side effect (or
            // an out-of-band actor) could delete the tree AFTER it returns approved and
            // BEFORE the sha read immediately below. `guard_review_round_tree` above
            // already re-asserted presence AND restored the tree to `round_start_sha` if
            // the adjudicator's own spawn left it dirty or moved its tip (spec 103,
            // criterion 6) - re-assert once more anyway, never relying on either of those
            // to still be valid by the time this line runs.
            if let Some(w) = wt {
                git_step(w.ensure_present())?;
            }
            // The adjudicator's verdict reason is folded into the unit's `reviewed`
            // evidence (item 4). Replay-keyed on unit + attempt: a repo-less unit that
            // reached `reviewed` but does not merge (on_pass: none) re-runs its review
            // over the recorded verdicts every step, so the status is appended once
            // (spec 04, criterion 4). It is the adjudicator SPAWN's unit event, so it
            // carries the adjudicator's requested alias and resolved id (spec 05 line 52),
            // and, of a meeting that called none, who settled it instead.
            self.emit_keyed_meta(
                &reviewed_key(&st.name, attempt),
                ledger::TYPE_UNIT_STATUS,
                json!({
                    "id": st.name,
                    "status": "reviewed",
                    "evidence": unit_review_evidence(&reason, &settled),
                }),
                &[
                    (META_MODEL_ALIAS, &alias.unwrap_or_default()),
                    (META_MODEL_RESOLVED, &adj_resolved),
                    // The approved worktree sha (spec 11, unit 1): pairs with a prior
                    // reject on the SAME sha to surface reviewer flip-flop. THE sha the
                    // round judged (spec 103, criterion 6) - never a fresh `head_sha_of`
                    // read here, which could silently pick up residue `guard_review_
                    // round_tree` missed by a hair; `round_start_sha` is the one ground
                    // truth, and the guard above already made `dir` match it again.
                    (META_WORKTREE_SHA, &round_start_sha),
                ],
            )?;
            let mut outcome = ReviewOutcome::approved(reason);
            outcome.compensate = compensate;
            Ok(outcome)
        } else {
            let mut outcome = ReviewOutcome::rejected(reason);
            outcome.compensate = compensate;
            outcome.required = required;
            outcome.run_at = run_at;
            Ok(outcome)
        }
    }

    /// HOLD THE MEETING on `st`'s unit at `attempt` (spec 234), from where the record of the run has it, so
    /// a rerun goes on from what was said: `reviewers`, by role token and by agent id, and the unit's
    /// builder talk in open sessions in its tree at `dir` ([`room::hold`]), each first given what the
    /// round judges ([`Self::meeting_packet`]), with the requests its run's spec answers. What the builder
    /// leaves in the tree is committed, answered for and gated before anybody else is asked
    /// ([`UnitMeeting::take_in`]), an outage of a gate counted on `infra`. Returns how it ended: on a file
    /// unanswered or gates red with no ask of the builder's left to mend it; else the conversation where
    /// the adjudicator is called on it, since a reviewer holds a point for it or has no asks left and has not let its point go, or a claim made in the
    /// meeting waits for a verdict; else that it settled. So it
    /// is asked only while the adjudicator has given no verdict in the attempt ([`Self::verdict_given`]),
    /// which would have decided that claim: one that stands is acted on, never read here as a meeting that
    /// settled. Each session is recorded as it ended, so a later attempt continues it.
    // Each argument is a distinct review input `review_unit` already holds, the shape its other
    // spawns' helpers carry this allow for.
    fn confer(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        wt: Option<&dyn UnitTree>,
        (roles, agents): (&[String], &[String]),
        is_lane: bool,
        required: &[RequiredItem],
        infra: &mut InfraRetries,
    ) -> Result<Conferred, Error> {
        let read_log = || questions::read_log(self.deps.store, STREAM).map_err(infra_fault);
        let requests = match &self.deps.spawn_host.spec {
            Some(spec) => standing_requests(&read_log()?, &spec.recorded, &spec.root),
            None => Vec::new(),
        };
        let room = PieceRoom {
            unit: st.name.clone(),
            attempt,
            reviewers: roles.to_vec(),
            requests: requests.into_iter().map(|(_, request)| request).collect(),
        };
        let mut meeting = UnitMeeting {
            run: self,
            st,
            dir,
            wt,
            room: &room,
            agents,
            is_lane,
            required,
            infra,
            ended: None,
        };
        let record = meeting.read()?;
        let (met, sessions) = room::hold(&mut meeting, self.deps.driver, record);
        for session in &sessions {
            if let Some(ended) = &session.ended {
                self.record_session(&session.opts, ended)?;
            }
        }
        let met = met?;
        if let Some(outcome) = meeting.ended {
            return Ok(Conferred::Unmended(Box::new(outcome)));
        }
        let asked = questions::asked(&read_log()?);
        let is_settled = met.is_settled() && questions::to_decide(&asked, &st.name).is_empty();
        Ok(match is_settled {
            true => Conferred::Settled,
            false => Conferred::ForTheDecider(met.conversation()),
        })
    }

    /// THE VERDICT A MEETING'S ADJUDICATOR HAS GIVEN on `unit` at `attempt` (spec 234), as
    /// [`Self::run_adjudicator`] returns one, `None` while it has given none. It is called once in an
    /// attempt, so what it ruled stands at whichever infra round or retry it ruled, and is read from the
    /// run's record: a host asked to answer for it could lose that answer to an outage, and the
    /// adjudicator asked anew would find the claim that called it decided and nothing open. A verdict that
    /// blames infrastructure, a spawn that failed and one that ended with no verdict line ruled on nothing
    /// ([`spawn::SpawnResult::gives_a_ruling`]), so after any of them it is asked anew.
    fn verdict_given(
        &self,
        unit: &str,
        attempt: u32,
    ) -> Result<Option<(bool, String, String)>, Error> {
        let run = self.read_current_run()?;
        let results = spawn::latest_results_lenient(&run).into_values();
        let mut results = results.filter_map(Event::decode::<spawn::SpawnResult>);
        let given = results.find(|result| {
            spawn::unit_of(&result.id) == Some(unit)
                && spawn::attempt_of(&result.id) == attempt
                && result.gives_a_ruling()
        });
        Ok(given.map(|given| {
            let resolved_model = given.meta_str(spawn::META_RESOLVED_MODEL);
            (
                verdict_approves(&given.output),
                given.output,
                resolved_model,
            )
        }))
    }

    /// Split a review round's reject (`reason`, the adjudicator's output) into what still holds
    /// the unit back and what goes to the operator. On a LATER round, each REQUIRED item
    /// [`ReviewRound::blocks`] does not keep is recorded as a lesson for the operator about its
    /// file and leaves the verdict; a reject that leaves no item converges to an approve whose
    /// evidence is [`CONVERGED`] above the verdict text, so the notes that round upheld are
    /// read from it like an approve's. Returns the verdict, its reason, the REQUIRED list the
    /// next round holds the unit to, and the choice the reject states, none when it converges. A
    /// first round's reject keeps every item, and so do the check-in's and a reject blaming
    /// infrastructure.
    /// `ordinal` is the stage run's infra retry ordinal, so an infra rerun's review records its
    /// own lessons.
    pub(super) fn split_reject(
        &self,
        unit: &str,
        attempt: u32,
        ordinal: u32,
        round: Option<&ReviewRound>,
        reason: String,
    ) -> Result<(bool, String, Vec<RequiredItem>, RunAtMap), Error> {
        let adjudication = spawn::Adjudication::parse(&reason).unwrap_or_default();
        // A reject blaming infrastructure judged no code (F3): it reaches the stage's failure
        // cause whole, so the stage reruns uncharged.
        let Some(round) = round.filter(|_| !spawn::rejects_for_infra(&reason)) else {
            return Ok((false, reason, adjudication.required, adjudication.run_at));
        };
        let (kept, dropped): (Vec<_>, Vec<_>) = adjudication
            .required
            .into_iter()
            .partition(|item| round.blocks(item));
        for (n, item) in dropped.iter().enumerate() {
            // Replay-keyed on unit + attempt + infra retry ordinal + item: a re-run review over
            // the recorded verdict records each lesson once, and an infra rerun's fresh review
            // records its own.
            self.record_lesson(
                Some(&format!("{unit}/operator-lesson#{attempt}~{ordinal}.{n}")),
                &format!("lesson-{unit}-{attempt}-{ordinal}-operator-{n}"),
                &format!(
                    "For the operator: review of unit {unit:?} at attempt {attempt} found, \
                     outside the delta it reviewed, an item that is no correctness defect, so \
                     it no longer holds the unit back - {}: {}",
                    debug_escaped(&item.path),
                    debug_escaped(&item.finding)
                ),
                vec![item.path.clone()],
            )?;
        }
        if kept.is_empty() && !dropped.is_empty() {
            let converged = format!("{CONVERGED}\n{reason}");
            return Ok((true, converged, kept, RunAtMap::default()));
        }
        Ok((false, reason, kept, adjudication.run_at))
    }

    /// A REVIEW ROUND LEAVES THE TREE IT REVIEWED (spec 103, criterion 6): reviewers never
    /// write the unit worktree - the [`REVIEWER_DISCIPLINE`](crate::prompt_surface::REVIEWER_DISCIPLINE) every lens, the adversary and the
    /// adjudicator carry (through [`review_protocol`](super::review_protocol) and [`Self::run_adjudicator`]) forbids it,
    /// and the working-discipline body's `## When you review` section, which reaches each of them
    /// through [`crate::instructions::compose`] unless a same-named operator file replaces or
    /// switches it off, has them reproduce a suspected failure in their
    /// OWN scratch worktree instead - so a worktree the round leaves dirty, or whose tip has
    /// moved off the sha the round of `st`'s unit at `attempt` judges (the one [`Self::review_unit`] captured
    /// before spawning ANY tier, or the builder's last change in a meeting that every gate is green
    /// on, [`recorded_review_round_start_sha`]), is residue: a reviewer's own tooling breaking
    /// protocol, or an out-of-band actor, never legitimate implementer work (the implementer already
    /// committed and gated before the round began). In a meeting (spec 234) the tree is the builder's
    /// from its request until what it left is taken in ([`Self::builders_turn`]), and nothing is put
    /// back then: a change a gate is red on or git refuses is still its work. Called from `review_unit` on EVERY exit (spec 103 criterion 6, round 2,
    /// adv-u103c6-guard-skipped-on-tier-err): directly, once after the step loop or the meeting on
    /// the SUCCESS path (whichever of the adjudicator, the adversary, or the lenses actually ran
    /// last), before the verdict is acted on either way, and in a meeting before each request of
    /// its builder's and once more before the adjudicator it calls; and via
    /// [`Self::guard_review_round_tree_on_tier_err`] on the ERROR path, when
    /// any tier's own spawn returns a genuine (non-parked) error - so residue an EARLIER
    /// tier left behind before a LATER tier's crash is still named and restored rather than
    /// surviving on the kept branch for the next attempt to silently inherit. The
    /// overwhelmingly common case - a clean worktree still at that sha - is a
    /// cheap no-op (one `ensure_present`, one `git status`). Residue is never silently
    /// discarded: it is named in a lesson FIRST (the dirty paths, plus, when the tip moved,
    /// the committed diff since it), and only then are the worktree and its
    /// branch hard-restored to it - so the caller's OWN later reads of `dir`
    /// (the `reviewed` stamp, the reject arm's `failed_sha`, and eventually
    /// `integrate_and_emit`) all address exactly the sha the round judged, never the
    /// residue. This never charges a remediation attempt: it is infrastructure hygiene, not
    /// a gate failure or a review verdict, so it never touches the caller's `attempts`
    /// counter - it only ever returns `Err` for a genuine infra fault (e.g. `ensure_present`
    /// failing to restore a deleted worktree), exactly like every other guard in this
    /// function.
    pub(super) fn guard_review_round_tree(
        &self,
        wt: Option<&dyn UnitTree>,
        dir: &str,
        st: &Stage,
        attempt: u32,
    ) -> Result<(), Error> {
        let Some(w) = wt else {
            // Repo-less / `isolation: none` unit: no worktree to guard.
            return Ok(());
        };
        if self.builders_turn(st, attempt)?.is_some() {
            return Ok(());
        }
        let unit = &*st.name;
        let marks = self.recorded(&[ledger::TYPE_UNIT_STATUS])?;
        let Some(round_start_sha) = recorded_review_round_start_sha(&marks, unit, attempt) else {
            // No resolvable sha at round start (mirrors every other empty-sha no-op in this
            // file) - nothing to compare against, nothing to restore to.
            return Ok(());
        };
        git_step(w.ensure_present())?;
        let dirty = git_step(self.deps.trees.uncommitted(w.dir()))?;
        let tip = self.deps.trees.head(dir);
        let moved = !tip.is_empty() && tip != round_start_sha;
        if dirty.is_empty() && !moved {
            return Ok(());
        }
        let mut residue = dirty;
        if moved {
            // Two-dot, never the merge-base three-dot: `round_start_sha` is
            // THIS worktree's own prior tip, not a possibly-diverged base branch, and a
            // non-ancestor moved tip (residue that rewrote history rather than just
            // adding to it) must not have its named paths inflated by merge-base
            // anchoring (sdet-u103c6-committed-diff-names-triple-dot-non-ancestor).
            residue.extend(git_step(self.deps.trees.diff_names(
                w.dir(),
                &round_start_sha,
                crate::worktree::DiffMode::Direct,
            ))?);
            residue.sort();
            residue.dedup();
        }
        let where_at = if moved {
            format!("its tip moved to {tip}")
        } else {
            "it is dirty".to_string()
        };
        let _ = self.emit_lesson(
            wt,
            unit,
            &format!(
                "a review round left unit {unit:?}'s worktree as residue after judging \
                 {round_start_sha} - {where_at}: {}. Restored to the reviewed sha; no \
                 attempt charged.",
                escaped_list(&residue)
            ),
            None,
            None,
        );
        git_step(w.restore_reviewed_sha(&round_start_sha))?;
        Ok(())
    }

    /// The ERROR-path twin of [`Self::guard_review_round_tree`] (spec 103, criterion 6,
    /// round 2, adv-u103c6-guard-skipped-on-tier-err): `review_unit` runs each step of the
    /// panel through `?`, so a genuine spawn crash used to propagate straight out, BEFORE that
    /// function's own call site (which only sits on the SUCCESS path, after a step returns
    /// `Ok`) ever ran. That let residue an
    /// EARLIER step committed by breaking protocol survive - unrestored, unnamed in any
    /// lesson - on the branch a later attempt resumes from, which then treats it as the
    /// implementer's own committed work: exactly the failure this criterion exists to
    /// prevent.
    ///
    /// Called on the error of every step of `review_unit`, and of a meeting and its adjudicator there,
    /// via `.map_err(...)`, so it sees EVERY such error, parked or not - and only acts on the genuine ones. A PARKED exit
    /// (`is_parked`) is not a crash: the driver has not resolved this spawn yet (an
    /// unrecorded frontier, [`is_parked`]), so THIS call could not have left new residue,
    /// and the caller must unwind with the tree untouched for a later step to resume - the
    /// guard is skipped entirely rather than risk disturbing a still in-flight round. Every
    /// other error (a genuine crash, which is not "parked")
    /// guards the tree exactly like the success path does, restoring it to
    /// the sha the round judges and naming any residue in a lesson first.
    ///
    /// Returns the error to propagate: `e` unchanged when the guard runs clean (the
    /// overwhelmingly common case - the tree was already at that sha), or the
    /// guard's OWN error when IT is what fails (a fresh infra fault, e.g. `ensure_present`
    /// failing to restore a deleted worktree, takes precedence over the tier error that
    /// triggered the guard).
    pub(super) fn guard_review_round_tree_on_tier_err(
        &self,
        wt: Option<&dyn UnitTree>,
        dir: &str,
        st: &Stage,
        attempt: u32,
        e: Error,
    ) -> Error {
        if is_parked(&e) {
            return e;
        }
        if let Err(guard_err) = self.guard_review_round_tree(wt, dir, st, attempt) {
            return Error(format!(
                "{} (guard_review_round_tree also failed to restore residue: {guard_err})",
                e.0
            ));
        }
        e
    }

    /// The accounts of every piece that landed on the run branch a standalone review stage reads at `dir`
    /// ([`account_block`]), by piece id, then what each answers about the files it changed
    /// ([`Self::answers_block`]), then what there is of the parts of the project that every file the run
    /// changed since it began is in or, deleted, was ([`Self::parts_block`]); empty where none that landed has
    /// one.
    fn landed_accounts(&self, dir: &str) -> Result<String, Error> {
        let events = self.read_current_run()?;
        let run = ledger::project(&events).map_err(infra_fault)?;
        let landed = (run.units.values()).filter(|unit| unit.status == ledger::Status::Integrated);
        let accounts: Vec<_> = landed
            .filter_map(|unit| accounts::of_piece(&events, &unit.id))
            .collect();
        if accounts.is_empty() {
            return Ok(String::new());
        }
        let answers = (accounts.iter())
            .map(|account| self.answers_block(&events, dir, &account.unit, &account.files));
        let answers: String = answers.collect::<Result<_, _>>()?;
        let parts: Vec<_> = (accounts.iter())
            .map(|account| (&*account.unit, &account.parts[..]))
            .collect();
        let base = self.run_base_env();
        let touched = match dir.is_empty() || base.is_empty() {
            true => HashSet::new(),
            false => git_step(self.deps.trees.changed_between(dir, base, "HEAD"))?,
        };
        let parts = self.parts_block(&events, dir, &parts, &touched)?;
        Ok(account_block(&accounts) + &answers + &parts)
    }

    /// The standalone-review-stage loop, factored out of [`Self::run_fan_out_stage`]
    /// so the throwaway review worktree it runs in is torn down on EVERY exit path -
    /// the `?` early-returns here are caught by the wrapper, which always cleans up.
    /// `dir` is the read-only review worktree the reviewers run in (empty only on a
    /// repo-less run, where there is no main checkout to protect). `any_lens_parked` is
    /// threaded straight through to [`Self::run_review_agents_concurrently`] (spec 64 c1
    /// round 3) so the wrapper can read the out-of-band any-parked signal after this call
    /// returns, independently of whatever this function's own `Result` propagates.
    ///
    /// A stage a question holds (spec 202) finishes the review under way, to its verdict, or the
    /// checks under way, and is handed back in place of the review, the checks or the end that would
    /// come next.
    pub(super) fn run_fan_out_review_loop(
        &self,
        st: &Stage,
        dir: &str,
        any_lens_parked: &std::sync::atomic::AtomicBool,
    ) -> Result<bool, Error> {
        // The fan-out lens set is `agents` when populated; a `strategy: fan-out`
        // stage that names a single `agent` (and no `agents`) runs that one agent as
        // its lone lens on the parallel path, so `strategy` is honored even without an
        // explicit lens list (§3.2).
        let lenses = fan_out_lenses(st);
        let judged = !st.adjudicator.is_empty();
        // Resume/replay-continuity, mirroring the per-unit path (`run_single_stage`):
        // go on at the attempt number the prior log leaves the stage at.
        // A rejected standalone-review stage is `Failed` - which is NOT terminal - so it
        // is re-seeded ready every step; without this seed each step would restart at
        // attempt 0, re-run the recorded rejecting reviews, and re-append a duplicate
        // UnitFailed (finding rf-fanout-replay-dup-unitfailed). Seeding makes a replay
        // step instead PARK at the next unrecorded review-attempt frontier without
        // re-emitting the recorded failure, and the escalation bound ACCUMULATES across
        // steps (the unit escalates at `max_retries` TOTAL, not per-window forever).
        let mut attempts = self.logged_unit(&st.name).at_attempt;
        loop {
            if self.starts_no_review(&st.name, attempts)? {
                return self.hand_back(st, None, attempts);
            }
            // Three-tier review (§3.2), communicating THROUGH THE CONTEXT GRAPH (item
            // 1): the expert lenses review the diff in parallel and EMIT each finding
            // as a ReviewFinding the projector folds ABOUT the diff's files live (and
            // concurrent lenses see each other's via the side-car); THEN the adversary
            // GROUNDS after them, so `graph_context` surfaces their findings, and it
            // tries to prove them wrong (a higher bar than the lenses; it reviews the
            // reviews, it is not a parallel lens), emitting its own findings the same
            // way; THEN the neutral adjudicator grounds last, reads BOTH the lenses'
            // and the adversary's findings from the graph, and its verdict gates the
            // stage. So the three tiers inform each other via the graph, not via the
            // conductor splicing one agent's stdout into another's prompt.
            // No unit worktree, so no review packet: each reviewer reads the stage's change itself,
            // given the accounts of the pieces that landed in it (spec 218).
            let packet = self.landed_accounts(dir)?;
            // `None`: this throwaway review-only worktree keeps its OWN create/discard
            // lifecycle (see this function's own doc comment), never the durable unit
            // worktree `run_reviewer`'s ensure-on-park re-assert (spec 64 criterion 3)
            // guards - unchanged by that fix.
            self.run_review_agents_concurrently(
                st,
                &lenses,
                dir,
                attempts,
                0,
                // The fan-out stage's one lens step, so its bare tokens.
                1,
                any_lens_parked,
                None,
                None,
                &packet,
                &step_roster(&[ReviewStep::Lenses(lenses.clone())], 0, review_step_role),
                judged,
            )?;
            if !st.adversary.is_empty() {
                self.run_finding_reviewer(
                    st,
                    ReviewKind::Adversary,
                    &st.adversary,
                    dir,
                    attempts,
                    0,
                    // The fan-out stage's one adversary step, so its bare token.
                    1,
                    None,
                    None,
                    &packet,
                    &review_roster(&lenses),
                    judged,
                )?;
            }
            // The neutral adjudicator's verdict gates the stage (§3.2), fail-closed:
            // it approves ONLY on an explicit `approve`, blocking integration
            // otherwise, no matter the static gates.
            let (approved, reason, adj_resolved) = if !judged {
                (true, String::new(), String::new())
            } else {
                self.run_adjudicator(
                    st,
                    &st.adjudicator,
                    dir,
                    attempts,
                    0,
                    None,
                    &adjudicator_roster(&lenses, &st.adversary),
                    None,
                    &packet,
                    None,
                )?
            };

            // A standalone review stage integrates no code of its own, so there is nothing to
            // narrow by blast radius: it runs the EXHAUSTIVE gate library (spec 12, unit 3),
            // exactly as before. Gates run ONLY when approved (short-circuit, unchanged) -
            // `gate_result` is `None` on a reject, so the cause wire (spec 69, criterion 3)
            // below can tell "the gates never ran" (reject) from "the gates ran and failed"
            // (gate:<name>) without re-deriving `approved`.
            let gate_result = if approved {
                if self.go(&st.name, attempts, Step::Door)? == Go::Back {
                    return self.hand_back(st, None, attempts);
                }
                self.mark(&st.name, STATUS_DOOR_CHECKS_START, attempts, json!({}))?;
                Some(self.run_gates(st, dir, attempts, GateSelection::Exhaustive)?)
            } else {
                None
            };
            let gates_pass = gate_result.as_ref().is_some_and(|g| g.pass);
            if gates_pass {
                if self.held(&st.name)? {
                    return self.hand_back(st, None, attempts);
                }
                // Gap 16 invariant (spec 06 unit 3): the adjudicator's verdict is folded
                // and acted on HERE - an approve (with green gates) integrates and returns
                // BEFORE the `remediate` terminal check below. So a standalone review
                // approved on its FINAL permitted attempt integrates; `max_retries` gates
                // only STARTING another attempt. This is the exact path that recorded
                // unit-2-the-adjudicator-persona's approved-on-attempt-6 review as
                // UnitFailed/UnitEscalated when the terminal check preceded the fold;
                // keep the verdict-fold ahead of the attempt-counter.
                //
                // on_pass governs integration (§3.2): any value other than empty /
                // `merge` runs the gates but does not mark the stage integrated.
                if !integrates(st) {
                    return self.end_unmerged(&st.name, attempts);
                }
                // A standalone review stage produces NO code artifact, so it must not
                // fabricate an integration (item 7). The terminal status is `reviewed`
                // and carries the adjudicator's verdict in its evidence; the unit then
                // reaches the DAG-terminal `Integrated` with an EXPLICIT "no artifact"
                // marker (REVIEW_ONLY_NO_ARTIFACT) instead of an empty commit hash
                // that reads as a dropped value. Dependents still see it as satisfied.
                //
                // `reviewed` is replay-keyed on unit + attempt (mirroring the per-unit
                // path's `verified`): it and `UnitIntegrated` are two separate appends,
                // so a crash between them - or a replay - re-reaches this line with the
                // reviewers/gates all replayed; keying `reviewed` skips the duplicate and
                // lets `UnitIntegrated` (terminal, never re-scheduled) land exactly once.
                self.emit_keyed_meta(
                    &reviewed_key(&st.name, attempts),
                    ledger::TYPE_UNIT_STATUS,
                    json!({
                        "id": st.name,
                        "status": "reviewed",
                        "evidence": review_evidence(&reason),
                    }),
                    &[
                        (
                            META_MODEL_ALIAS,
                            &self.agent_model(st, &st.adjudicator, attempts),
                        ),
                        (META_MODEL_RESOLVED, &adj_resolved),
                        // The reviewed base-HEAD sha of the throwaway review worktree
                        // (spec 11, unit 1): a standalone review re-judging the SAME sha
                        // and flipping its verdict is reviewer noise the flip-flop fold
                        // surfaces.
                        (META_WORKTREE_SHA, &self.deps.trees.head(dir)),
                    ],
                )?;
                self.emit(
                    ledger::TYPE_UNIT_INTEGRATED,
                    json!({"id": st.name, "commit": REVIEW_ONLY_NO_ARTIFACT}),
                )?;
                return Ok(true);
            }

            // Replay-keyed on the FAILING attempt so a replay that re-reaches this
            // recorded rejection (before the seeded frontier parks it) appends no
            // duplicate UnitFailed - the bound accumulates from the log, it is never
            // re-counted (finding rf-fanout-replay-dup-unitfailed).
            let max_retries = self.max_retries_for(&st.name, st);
            let safety::Remediation {
                decision,
                attempts: counted,
            } = self.remediation(st, attempts);
            // spec 69, criterion 3 (the cause wire): `approved` means the gates ran and
            // failed (`gate_result` is `Some`); otherwise the adjudicator itself rejected.
            // The failure's specifics ride along (gap 61): the failing gates' evidence, or
            // the adjudicator's rejection reasoning.
            let (cause, failure) = match gate_result {
                Some(g) => (
                    gate_failure_cause(&g.evidence),
                    PriorFailure {
                        gate_evidence: g.evidence,
                        ..Default::default()
                    },
                ),
                None => (
                    CAUSE_REJECT.to_string(),
                    PriorFailure {
                        review_reason: reason.clone(),
                        ..Default::default()
                    },
                ),
            };
            self.emit_keyed_meta(
                &failed_key(&st.name, attempts),
                ledger::TYPE_UNIT_FAILED,
                failure.failed_body(&st.name, attempts, counted, max_retries, &cause),
                // The reviewed base-HEAD sha (spec 11, unit 1): a standalone-review reject
                // pairs with a later approve on the SAME sha for the flip-flop fold.
                &[(META_WORKTREE_SHA, &self.deps.trees.head(dir))],
            )?;
            attempts += 1;
            if decision == safety::Decision::Escalate {
                if self.held(&st.name)? {
                    return self.hand_back(st, None, attempts);
                }
                let why = if approved {
                    "its gates would not pass".to_string()
                } else if reason.trim().is_empty() {
                    "the adjudicator did not approve".to_string()
                } else {
                    format!("review rejected: {}", reason.trim())
                };
                let _ = self.emit_lesson(
                    None,
                    &st.name,
                    &format!(
                        "review stage {:?} escalated after {attempts} attempts; {why}",
                        st.name,
                        attempts = counted
                    ),
                    None,
                    None,
                );
                self.emit(ledger::TYPE_UNIT_ESCALATED, json!({"id": st.name}))?;
                return Ok(false);
            }
        }
    }

    /// Run the expert lenses of one lens step concurrently. Each lens REVIEWS the diff and
    /// EMITS its findings to the shared context graph as ReviewFindings (the
    /// review_protocol), so the later steps and concurrent lenses retrieve them via
    /// grounding + the side-car rather than via the conductor splicing one lens's
    /// stdout into another agent's prompt. The lenses produce no code to integrate, so
    /// they own NO worktree of their own and never integrate (item 6: a reviewing lens
    /// must not get its writes merged into the base repo) - they run IN the unit's
    /// worktree (`dir`), reading the code under review, never the live main checkout.
    ///
    /// `any_parked` is an OUT-OF-BAND signal (adv-u1c1-r2-park-swap-swallows-concurrent-
    /// genuine-error, spec 64 criterion 1 round 3): set to `true` the moment ANY lens in
    /// ANY chunk parks, independently of which single `Result` this
    /// function returns. Two concerns share one concurrent chunk and neither may answer
    /// the other:
    ///   - "did anything here park" (the worktree-keep decision `run_fan_out_stage` makes
    ///     from `any_parked`, spec 64 c1) - a park anywhere in the chunk answers yes, no
    ///     matter what else also happened in that chunk;
    ///   - "did anything here need to halt the run loudly" (the propagated `Result`,
    ///     which `run_wave` routes through its halt arm over [`HALT_MARKERS`](super::faults::HALT_MARKERS) or its
    ///     catch-all, per spec 19c) - a GENUINE terminal error anywhere in
    ///     the chunk must reach that dispatch, not be masked by a co-chunked park.
    ///
    /// Collapsing both into the ONE `Result` this function returns (round 2's swap-to-
    /// front, whichever entry it prioritized) can only answer ONE of the two: prioritize
    /// the park and a genuine sibling error is silently swallowed with zero trace;
    /// prioritize the genuine error (as below) and the LOSING half must come from
    /// somewhere else - `any_parked` is that somewhere else, read by `run_fan_out_stage`
    /// separately from the propagated Err.
    // Each argument is a distinct review input - the stage, its lens ids, the worktree dir,
    // the attempt and its infra retry ordinal, the step's ordinal among the lens steps, the
    // any-parked out-param, the unit worktree, the later-round block, the round's review packet,
    // the lens step's roster, whether a verdict ends the round - the same primitive-argument shape
    // `run_reviewer` carries this allow for.
    pub(super) fn run_review_agents_concurrently(
        &self,
        st: &Stage,
        agent_ids: &[String],
        dir: &str,
        attempt: u32,
        ordinal: u32,
        // The step's 1-based ordinal among the lens steps ([`step_ordinal`]), the `k` of the
        // token every lens of this step spawns under.
        k: u32,
        any_parked: &std::sync::atomic::AtomicBool,
        wt: Option<&dyn UnitTree>,
        round: Option<&ReviewRound>,
        // The round's review packet ([`Self::review_packet`]), the caller's value.
        packet: &str,
        // The roster every lens of this step carries ([`step_roster`]), the caller's value.
        roster: &[String],
        // Whether a final verdict ends this review, the caller's word from the panel it routed.
        judged: bool,
    ) -> Result<(), Error> {
        // The lenses run in chunks of the declared width, each chunk a scoped thread group, and
        // an unbounded width runs them all at once. Every lens still runs.
        let width = match self.unit_width() {
            0 => agent_ids.len().max(1),
            w => w,
        };
        for chunk in agent_ids.chunks(width) {
            let mut chunk_results: Vec<Result<(), Error>> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|a| {
                        s.spawn(move || {
                            self.run_finding_reviewer(
                                st,
                                ReviewKind::Lens,
                                a,
                                dir,
                                attempt,
                                ordinal,
                                k,
                                wt,
                                round,
                                packet,
                                roster,
                                judged,
                            )
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            // Answer "did anything park" FIRST, independently of the swap below - a park
            // anywhere in this chunk sets the flag regardless of whether its Err ends up
            // being the one propagated (see the doc comment above).
            if chunk_results
                .iter()
                .any(|r| matches!(r, Err(e) if is_parked(e)))
            {
                any_parked.store(true, Ordering::SeqCst);
            }
            // `chunk_results` arrives in FIXED agent-list index order (the `map` above
            // preserves `chunk`'s order across the thread join), not completion order.
            // Prefer propagating a GENUINE terminal error over a parked
            // sibling from the SAME chunk, regardless of index, by moving it to the front
            // before the index-ordered `?` loop below - so a real crash or a Gap-18
            // degenerate-reviewer HALT still reaches `run_wave`'s dedicated halt arms even
            // when a sibling lens in the same chunk parked (the worktree survives anyway,
            // answered above via `any_parked`, so masking is no longer needed to protect
            // it). When the chunk has NO genuine error - every Err is a park, or there is
            // no Err at all - this is a no-op and plain index order
            // decides exactly as before, so a pure-park (or pure-success) chunk is
            // unaffected.
            if let Some(pos) = chunk_results
                .iter()
                .position(|r| matches!(r, Err(e) if !is_parked(e)))
            {
                chunk_results.swap(0, pos);
            }
            for r in chunk_results {
                r?;
            }
        }
        Ok(())
    }

    /// Run one reviewer whose output is its findings, never a verdict: one lens of a lens step or
    /// the adversary of an adversary step, under its step's [`review_step_role`] token. `kind` is
    /// [`ReviewKind::Lens`] or [`ReviewKind::Adversary`], an adjudicator's output being a verdict.
    /// `k` is the step's 1-based ordinal among the steps of `kind` ([`step_ordinal`]).
    ///
    /// A reviewer writes no code, so it owns NO worktree and its output is never integrated
    /// (item 6); it runs IN the unit's worktree (`dir`), so it reads the actual code under review
    /// and any stray write (every lens has Bash; the sdet lens has Edit/Write) lands in the
    /// throwaway worktree, never the live main checkout. It is prompted with the grounded base
    /// prompt plus the review_protocol, so it EMITS each finding it raises to the shared context
    /// graph (the cross-agent memory), where every later step and its fellow lenses retrieve it.
    /// Its stdout is no longer captured to thread into another agent's prompt - the graph is the
    /// channel.
    ///
    /// A lens step's lenses run side by side and judge the diff directly. An adversary step is one
    /// sequential spawn that tries to prove the steps before it wrong: it runs AFTER them, so
    /// their ReviewFindings are already folded into the graph and its grounded prompt (via
    /// `graph_context`) surfaces them. Its output does NOT gate the stage; it informs the
    /// adjudicator's judgment via the graph.
    ///
    /// `roster` is the step's routed review roster (spec 67, criterion 4) - the CALLER's
    /// already-computed value over the routed panel (light or full), [`step_roster`] or
    /// [`review_roster`], empty for a lens - stamped verbatim as this spawn's
    /// [`SpawnOpts::reviews`]. `judged` is whether a final verdict ends the round, from the same
    /// panel, stamped as its [`SpawnOpts::verdict_follows`].
    // Each argument is a distinct review input (stage, step kind, agent id, dir, attempt and its
    // infra retry ordinal, the step's ordinal, the ensure-on-park worktree, the later-round block,
    // the round's review packet, the step's roster, whether a verdict ends it) - the same
    // primitive-argument shape `run_reviewer` carries this allow for.
    pub(super) fn run_finding_reviewer(
        &self,
        st: &Stage,
        kind: ReviewKind,
        agent_id: &str,
        dir: &str,
        attempt: u32,
        ordinal: u32,
        k: u32,
        wt: Option<&dyn UnitTree>,
        round: Option<&ReviewRound>,
        packet: &str,
        roster: &[String],
        judged: bool,
    ) -> Result<(), Error> {
        // The output is not a verdict - the findings go to the graph - so the substantive result
        // is discarded here; the shared `run_reviewer` loop only needs it to be non-degenerate
        // (Gap 18) before the review proceeds. The reviewer attributes each finding to its
        // step's token so an out-of-process emit (`rigger emit`, the spawn-bound MCP server)
        // carries attribution too.
        let role = review_step_role(kind, agent_id, k);
        let prompt = self.build_review_prompt(st, dir, attempt, &role, round, packet)?;
        let resume = round
            .map(|r| self.review_resume_task(st, dir, r, packet))
            .transpose()?;
        self.run_reviewer(
            st,
            kind.tier(),
            &role,
            agent_id,
            dir,
            attempt,
            ordinal,
            kind == ReviewKind::Lens,
            // Stdout is NOT the verdict - the findings go to the graph - so an empty stdout is
            // degenerate only when the reviewer also emitted no ReviewFinding.
            ReviewerOutput::Findings,
            false,
            &prompt,
            resume.as_deref(),
            wt,
            roster,
            judged,
        )?;
        Ok(())
    }

    /// Run a single reviewer spawn of any tier (lens/adversary/adjudicator) with the
    /// Gap-18 degenerate-result respawn loop, returning its GUARANTEED-non-degenerate
    /// result. This is the ONE authority for the check-and-respawn behavior across all
    /// three tiers - [`Self::run_finding_reviewer`] discards the returned result, while
    /// `run_adjudicator` reads its verdict.
    ///
    /// A DEGENERATE reviewer result is an INFRASTRUCTURE fault, not a verdict (spec 07):
    /// the conductor respawns the SAME reviewer under a deterministic `~retry{n}` id
    /// ([`spawn_retry_id`]) - a NEW spawn a driver parks or answers from the log
    /// independently - and only a NON-degenerate result is returned to fold into the review
    /// outcome. What COUNTS as degenerate is tier-specific (see
    /// [`reviewer_result_is_degenerate`](RunCtx::reviewer_result_is_degenerate)): the
    /// adjudicator's empty stdout is degenerate (its stdout is the verdict), while a
    /// lens/adversary is degenerate only when it emitted no ReviewFinding AND an empty
    /// stdout on the LIVE path (a replayed empty result is a valid graph-channel outcome).
    /// The loop is bounded at [`REVIEWER_RESPAWN_BOUND`](rigger_domain::spawn::REVIEWER_RESPAWN_BOUND) respawns; if every spawn (its
    /// original plus the respawns) is degenerate, it returns the [`degenerate_reviewer`]
    /// halt error - a [`DEGENERATE_MARKER`](super::DEGENERATE_MARKER)-tagged error [`run_wave`](RunCtx::run_wave)
    /// routes through its dedicated no-lesson arm and propagates out of `run`, so a dead
    /// reviewer HALTS the run loudly rather than escalating the unit. The respawn loop
    /// lives INSIDE one review attempt: it never touches the unit's remediation counter, so
    /// a degenerate reviewer never charges the unit an attempt (spec 07 exclusion). The
    /// halt is RECOVERABLE on the replay driver: results are last-write-wins, so recording
    /// a substantive result for a retry id lets the next step replay it and fold normally
    /// (see [`degenerate_reviewer`]).
    ///
    /// A spawn whose RECORDED result is an error re-drives the same way, but a window that
    /// ends with a recorded error among its spawns is an outage of the round, not a dead
    /// reviewer: it returns the [`spawn_crash`] error naming the last such error, so the single
    /// lane reruns the review uncharged under its F3 infra retry in the next ordinal's window
    /// and halts on infrastructure past the taxonomy's infra limit.
    ///
    /// A spawn whose record the emit guard refused ([`Deps::check_emit`](super::Deps::check_emit)) is the reviewer's own
    /// defect, not infra: it re-runs once at the
    /// window's next id with the refusal after its prompt ([`RefusedRecord`]), so the reviewer
    /// reads why; a second refusal, or one at the window's last id, takes the stage error below,
    /// its text unmarked.
    ///
    /// `tier` is the kind label the audit trail/`reviewer_spawn_opts` and the error text use,
    /// the same for every step of a kind; `role` is the step's deterministic-id role token
    /// ([`review_step_role`], the plan-critique gate's own at that gate); `parallel` sets the
    /// reviewer's isolation-opt (lenses run in parallel); `output` selects the tier-specific
    /// degeneracy signal (see
    /// [`reviewer_result_is_degenerate`](RunCtx::reviewer_result_is_degenerate)); `prompt`
    /// is the tier's already-grounded prompt. Every spawn's task, `prompt` or the
    /// `resume_task`, closes on the [`round_findings_block`] of the findings its round already
    /// recorded: every one when `whole_round` is set (a unit's adjudicator), else the role's own,
    /// and an adjudicator's then on the claims its verdict decides ([`questions::to_decide`]). `reviews` is the routed review roster
    /// (spec 67, criterion 4) this spawn's `SpawnOpts` carries verbatim - empty for a lens,
    /// the tokens of every earlier step's spawns for an adversary or the adjudicator - always
    /// the CALLER's already-computed value, never re-derived here. So is `verdict_follows`, the
    /// spawn's [`SpawnOpts::verdict_follows`]: true for a lens or an adversary whose round ends in
    /// an adjudicator's verdict, false for the adjudicator, which gives it.
    pub(super) fn run_reviewer(
        &self,
        st: &Stage,
        tier: &str,
        role: &str,
        agent_id: &str,
        dir: &str,
        attempt: u32,
        // The stage run's infra retry ordinal (F3): this reviewer spawns over the round's
        // [`review_retry_window`], so an infra rerun's review is fresh work.
        ordinal: u32,
        parallel: bool,
        output: ReviewerOutput,
        // Whether this spawn's task lists every finding its round recorded and the claims its
        // verdict decides (a unit's adjudicator) rather than the findings its own role recorded.
        whole_round: bool,
        prompt: &str,
        // What a later review round sends this role's resumed session in place of `prompt`
        // ([`RunCtx::review_resume_task`]), or `None` when the caller has no round to
        // continue a session over (a first round, or a review that is not a unit's).
        resume_task: Option<&str>,
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4): the unit
        // worktree this tier's spawn runs in, or `None` when the caller has none to
        // offer - a review-only throwaway worktree (the standalone-review-stage and
        // plan-critique-gate callers), which keeps its OWN separate create/discard
        // lifecycle, untouched here. `Some` when the caller ultimately traces back to a
        // unit's OWN durable worktree (`review_unit`, reached from both the single-lane
        // and speculation lifecycles).
        wt: Option<&dyn UnitTree>,
        reviews: &[String],
        verdict_follows: bool,
    ) -> Result<AgentResult, Error> {
        let agent_def = self.stage_agent(st, tier, agent_id, attempt)?;
        // The round's first retry id is the reviewer's ORIGINAL spawn (its plain `spawn_id` on
        // a stage's first run); each later id is a `~retry{n}` respawn. At most
        // `1 + REVIEWER_RESPAWN_BOUND` spawns per round.
        let window = review_retry_window(ordinal);
        let first_retry = *window.start();
        let last_retry = *window.end();
        // Whether a gating result of this round already came back with no verdict line: the
        // first re-drives the review, a second halts (one bounded re-drive, never a loop).
        let mut verdictless = false;
        let mut refused = RefusedRecord::default();
        // The stage error a spawn error of this reviewer reads as, its failure class stripped.
        let failed = |e: &Error| spawn_failed(&st.name, &format!("{tier} {agent_id:?}"), e);
        // The last recorded spawn error of this round, which makes the round an outage.
        let mut errored: Option<String> = None;
        for retry in window {
            let id = spawn_retry_id(&st.name, role, attempt, retry);
            // Named by `role`, not `tier`, the same for every lens, nor a role read back out of
            // `id`, which loses what an agent id holds before a `/` or after a `#`.
            let cache = reviewer_cache(self.deps.spawn_markers, dir, role);
            let opts = SpawnOpts {
                verdict_follows,
                ..self.reviewer_spawn_opts(
                    &id, tier, agent_id, dir, attempt, parallel, st, reviews, cache,
                )?
            };
            // The findings this round already recorded, read afresh for every spawn: a reviewer
            // re-driven within its round (its driver died after it recorded, or its result was
            // degenerate or verdict-less) is told its own, and the adjudicator every one.
            let run = self.read_current_run()?;
            let found = round_findings(&run, &st.name, attempt);
            let mut not_silent = unstamped_round_authors(&run, &st.name, attempt);
            not_silent.append(&mut seats_of_the_meeting(&run, &st.name, attempt));
            let mut block = round_findings_block(&found, role, whole_round, reviews, &not_silent);
            if whole_round {
                // The claims its verdict decides, read as afresh: an earlier run may have asked the
                // question one is made on, so the read is the log's, not the run's. It reads as it
                // will once this spawn is requested, so a respawn is told the claims the verdict it
                // replaces would have decided.
                let log = questions::read_log(self.deps.store, STREAM).map_err(infra_fault)?;
                let asked = questions::asked_once_requested(&log, &id);
                block.push_str(&questions::to_decide(&asked, &st.name));
            }
            let held = found.iter().any(|f| f.role == role);
            // A later round's first spawn of this role continues the session the role's last
            // round ran as; a respawn within the round (a degenerate or verdict-less result)
            // starts fresh rather than continuing the session that produced it.
            let opts = if retry == first_retry {
                self.continue_prior_session(opts, role, resume_task.map(|t| format!("{t}{block}")))?
            } else {
                opts
            };
            // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4,
            // adv-u3c3r3-ensure-present-covers-only-the-first-tier, UPHELD): `run_reviewer`
            // is the ONE shared authority every tier (lens/adversary/adjudicator) and every
            // retry-respawn funnels through, so re-asserting HERE - immediately before the
            // spawn that is about to consume `dir` - covers all three tiers uniformly,
            // instead of the round-2 fix's single call before `review_unit` began (which
            // could only protect whichever tier ran FIRST). A no-op fast path when nothing
            // disturbed the tree since the LAST re-assert (see [`Worktree::ensure_present`]).
            if let Some(w) = wt {
                git_step(w.ensure_present())?;
            }
            // Count the ReviewFindings this spawn emits to the graph - a lens/adversary's
            // REAL work channel (the review_protocol). A reviewer that emitted its findings
            // but self-reported an empty stdout DID its work and must not be misread as
            // degenerate (Gap 18, adv-u2gap18-empty-success-is-a-valid-outcome-misread-as-
            // degenerate). The callback fires only while the agent runs IN-PROCESS.
            let findings = std::cell::Cell::new(0u32);
            let emit = |t: &str, v: Value| {
                if t == contextgraph::TYPE_REVIEW_FINDING {
                    findings.set(findings.get() + 1);
                }
                // Stamp the reviewer's ROLE token (not its raw agent id) as the actor, so
                // the in-process attribution matches the `by` role token the same reviewer
                // carries on the out-of-process emit path (see `review_protocol`): a
                // finding is attributed the ONE same way (its step's token: `lens:<id>`,
                // `adversary`, or either with `@<k>` from a kind's second step) on both
                // driver paths, which is what lets the review-quality folds key an upheld
                // finding to its tier regardless of which driver recorded it. ALSO stamp
                // this spawn's deterministic id ([`META_SPAWN`]) so an approve-shaped verdict
                // a GATING adjudicator hands through this callback is attributable to
                // THAT spawn EXACTLY - not just its shared role token,
                // which a concurrent sibling adjudicator (`run_wave` fan-out) carries too -
                // the per-spawn correlation the mismatch backstop (`gating_spawn_emitted_approve`)
                // keys on to exclude a sibling's approve.
                self.emit_agent(t, v, role, &id, dir)
            };
            let result = match self.deps.driver.spawn(
                &agent_def,
                &refused.task(&format!("{prompt}{block}")),
                &opts,
                &emit,
            ) {
                Ok(result) => {
                    self.record_session(&opts, &result)?;
                    result
                }
                Err(e) if refused.reruns(&e, retry < last_retry) => continue,
                Err(e) => {
                    // REVIEWER ERROR RE-PARK (spec 51, criterion 1): a REVIEW-stage spawn whose
                    // RECORDED result is a plain ERROR - an externally-killed reviewer (quota
                    // exhaustion, a crash) whose error the host (or the operator's `rigger
                    // result --error`) recorded on its id - is an INFRASTRUCTURE fault, NOT a
                    // verdict. An error is not a verdict: review must COMPLETE. So the
                    // conductor does NOT adopt the error as the review outcome and does NOT
                    // fail the step; it charges the unit no attempt (the work was never judged)
                    // and RE-PARKS a FRESH attempt of the SAME review by looping to the next
                    // `spawn_retry_id`. That id is unrecorded, so the host launches it fresh (a
                    // parking driver parks it for a later step); a completed real verdict then
                    // folds through the NORMAL adjudication path below. The round's window
                    // bounds it exactly like the degenerate loop: a round whose window ends
                    // with a recorded error among its spawns is an outage of the round, so it
                    // returns the crash below the loop, and the single lane reruns the review
                    // uncharged under its F3 infra retry in the next ordinal's window until the
                    // taxonomy's infra limit halts the step
                    // (op-105-errored-review-window-joins-the-infra-retry).
                    //
                    // A driver PARK (the replay frontier) unwinds the unit cleanly and PROPAGATES
                    // unchanged (its marker survives the `format!` wrapping, so `is_parked` still
                    // recognizes it upstream).
                    // The headless host RECORDS its result, and on
                    // `rigger run` the decorator records an unmarked error the host hands back
                    // for a spawn the run has not ended, so a failed hosted review re-drives
                    // through this same bound. Where no result is recorded (the cli
                    // driver records none), `review_spawn_errored` is false and the genuine
                    // crash surfaces marked ([`SPAWN_CRASH_MARKER`]), so the single lane
                    // reruns the whole review uncharged under its F3 infra retry
                    // (op-105-sdet-seam-joins-the-infra-retry) while every other caller halts
                    // on it.
                    if !is_parked(&e) && self.review_spawn_errored(&id)? {
                        errored = Some(failed(&e));
                        continue;
                    }
                    // adj-u104c5 REQUIRED FIX 2: `strip_failure_marker` drops only its own
                    // `\u{2}`-bracketed class and the emit guard's refusal marker, so a
                    // PARKED_MARKER error still passes through byte-for-byte unchanged here -
                    // `is_parked` upstream is unaffected. A park or a refused record is no crash.
                    let message = failed(&e);
                    return Err(if is_parked_or_refused(&e) {
                        Error(message)
                    } else {
                        spawn_crash(message)
                    });
                }
            };
            // A substantive result folds into the review; a degenerate one loops to respawn
            // the SAME reviewer under the next retry id.
            if !self.reviewer_result_is_degenerate(output, &id, &result, findings.get(), held)? {
                // Runtime verdict-channel mismatch backstop (spec 18, unit 3): a GATING
                // spawn (a verdict `output`) that returned a non-degenerate result with NO
                // parseable verdict line, yet emitted an approve-shaped verdict via
                // rigger_emit during the spawn, mistook the event channel for the gate. The
                // gate reads ONLY the result channel, so folding this empty verdict as a
                // reject would remediate a unit the reviewer approved, until it escalated.
                // HARD-ERROR with the SPEC-pinned fix instead - the diagnostic use of
                // events (they explain the failure) while the result channel still decides.
                // The emitted approve is read from the STORE and CORRELATED to THIS spawn's
                // own emit (`gating_spawn_emitted_approve`) by its [`META_SPAWN`] stamp: the
                // headless host's spawn-bound MCP server stamps it with its bound id, and
                // `rigger emit --spawn <id>` stamps it at record time - so on EVERY driver the
                // approve names its emitting spawn and a CONCURRENT sibling adjudicator's approve
                // (which carries the SIBLING's id) is excluded by identity, not by a shared-stream
                // position window a sibling could fall inside (addendum 2.2). So the backstop fires
                // on every driver a conductor run takes: the headless host (`rigger run`) and the
                // replay driver. The result-channel check is
                // FIRST, so the store read is taken only for a genuinely empty verdict.
                if output != ReviewerOutput::Findings
                    && !has_verdict_line(&result.output)
                    && self.gating_spawn_emitted_approve(&id)?
                {
                    return Err(spawn_halt(
                        SpawnHalt::VerdictChannelMismatch,
                        &st.name,
                        tier,
                        agent_id,
                    ));
                }
                // A GATING result with NO verdict line and no emitted verdict is an
                // INFRASTRUCTURE fault on the spawn, never a reject: a reviewer whose session
                // closed while work it started was still running (a helper it waits on, its
                // battery) exits with its narration and no verdict, and folding that as a
                // reject would charge the unit an attempt it never earned. The SAME re-drive
                // the error re-park and the degenerate respawn ride: loop to the next retry id
                // - an in-process respawn on a blocking host, a fresh park on a parking one -
                // charging nothing, and say the fault with the output's tail. A second
                // verdict-less result (or one with no retry id left) halts loudly instead.
                if output != ReviewerOutput::Findings && !has_verdict_line(&result.output) {
                    if verdictless || retry == last_retry {
                        return Err(verdictless_reviewer(
                            &st.name,
                            tier,
                            agent_id,
                            &id,
                            &result.output,
                        ));
                    }
                    (self.deps.log)(&no_verdict_line(
                        &st.name,
                        tier,
                        agent_id,
                        &id,
                        &result.output,
                    ));
                    verdictless = true;
                    continue;
                }
                return Ok(result);
            }
        }
        // A window spent with a recorded spawn error among its spawns is an outage, the crash the
        // single lane reruns under its infra retry; one spent on empty outputs alone is the
        // degenerate halt.
        Err(match errored {
            Some(message) => spawn_crash(message),
            None => degenerate_reviewer(&st.name, tier, agent_id, role, attempt, ordinal),
        })
    }

    /// Whether the GATING spawn `id` emitted an approve-shaped verdict via `rigger_emit`
    /// DURING its run (spec 18, unit 3), read from the STORE so the backstop fires on
    /// EVERY driver - the emit callback, the headless host's spawn-bound `rigger` server,
    /// `rigger emit` AND the replay driver. The emitted
    /// approve is the DIAGNOSTIC signal of a persona that recorded its verdict as an event
    /// instead of on the result channel the gate reads; the result channel still DECIDES
    /// (the caller pairs this with `!has_verdict_line`), honoring addendum 2.2.
    ///
    /// CORRELATED to THIS spawn's OWN emit by its [`META_SPAWN`] STAMP - matched EXACTLY by
    /// spawn id, NEVER a shared-stream position window a CONCURRENT sibling adjudicator (the
    /// units [`run_wave`](RunCtx::run_wave) runs in parallel, all emitting
    /// to the ONE store) could fall inside. Every driver stamps the emit with the emitting
    /// spawn's id at RECORD time, so the same one identity check works on all three:
    /// - the headless host's spawn-bound MCP server (`rigger mcp --spawn <id>`) stamps it with
    ///   its bound id;
    /// - the cli driver's emit callback stamps it in-process;
    /// - `rigger emit --spawn <id>` stamps it too - the worker's own spawn id rides that
    ///   invocation and the `rigger emit` cli records the stamp - so the recording a replay
    ///   driver later folds already carries the emitting spawn's id.
    ///
    /// A sibling's stamped emit carries the SIBLING's id and a superseded attempt's a different
    /// `#N`, so neither counts (the sequential-attempt AND concurrent-sibling pollution
    /// addendum 2.2 forbids); a sibling's park/result window OVERLAPPING this spawn's own
    /// approve is irrelevant, because attribution is by identity, not position. An UNSTAMPED
    /// emit (a legacy or stray recording) is NOT attributed at all: a bare stream position is
    /// never enough to name its emitter, so the backstop FAILS SAFE to the ordinary reject
    /// rather than a run-halting false positive that could blame an innocent unit. This retires
    /// the ambiguous position-window logic entirely (adv-u18-3r4: no bracket rule can say WHICH
    /// overlapping spawn emitted; toggling it only swaps which direction fails).
    ///
    /// All scoping is within the CURRENT run ([`current_run`](crate::run::current_run)), so a
    /// prior run's approve never counts.
    pub(super) fn gating_spawn_emitted_approve(&self, id: &str) -> Result<bool, Error> {
        let events = self.read_current_run()?;
        Ok(events.iter().any(|e| {
            e.type_ == contextgraph::TYPE_DECISION_MADE
                // Attributed EXACTLY by the emitting spawn's [`META_SPAWN`] stamp: it counts
                // only if it is THIS spawn's own emit. An unstamped emit names no emitter, so
                // it is never attributed (the backstop fails safe to the ordinary reject).
                && e.meta.get(META_SPAWN).map(String::as_str) == Some(id)
                && serde_json::from_slice::<Value>(&e.data)
                    .ok()
                    .is_some_and(|v| emitted_verdict_approves(&v))
        }))
    }

    /// Whether the review spawn `id` has a RECORDED result that is a plain ERROR (spec 51,
    /// criterion 1: REVIEWER ERROR RE-PARK) - the signal that an externally-killed reviewer
    /// (quota exhaustion, a crash) had an error result recorded on its id by the host or by the
    /// operator's `rigger result --error`. An error is NOT a verdict: review must COMPLETE, so on
    /// this signal [`run_reviewer`](RunCtx::run_reviewer) treats the result as an INFRASTRUCTURE
    /// fault on that spawn and RE-PARKS a FRESH attempt of the SAME review (the next
    /// [`spawn_retry_id`]) rather than adopting the error as the review outcome and failing the
    /// step - charging the unit NO remediation attempt, because the work was never judged.
    ///
    /// A LIVENESS fault ([`SpawnResult::is_liveness_fault`](spawn::SpawnResult::is_liveness_fault))
    /// is EXCLUDED: a hung review agent has its OWN path (the host stops a session silent past
    /// its `max_wall_clock` and records the liveness fault itself, and a later launch of the
    /// same id supersedes it), so it must never ALSO be silently re-driven here. A non-error
    /// (substantive) result is likewise excluded - it is a real verdict that folds normally.
    ///
    /// Scoped to the CURRENT run (like every execution-replay lookup, spec 06 unit 1), so a
    /// prior run's recorded review error never re-parks a fresh run's same-id review spawn. The
    /// headless host records its result, and on `rigger run` the
    /// decorator records an unmarked error the host hands back for a spawn the run has not
    /// ended, so this reads a failed hosted review as it reads a replayed one. The cli
    /// driver records no spawn result, so this is always `false` there and
    /// [`run_reviewer`](RunCtx::run_reviewer) returns a genuine in-process review failure marked
    /// as a spawn crash ([`SPAWN_CRASH_MARKER`](super::faults::SPAWN_CRASH_MARKER)).
    pub(super) fn review_spawn_errored(&self, id: &str) -> Result<bool, Error> {
        let events = self.read_current_run()?;
        Ok(spawn::result_of(&events, id)
            .map_err(infra_fault)?
            .is_some_and(|res| res.is_error() && !res.is_liveness_fault()))
    }

    /// Whether a reviewer spawn's `result` is DEGENERATE (Gap 18) - an infrastructure
    /// fault the conductor respawns/halts on rather than folding into the review. The
    /// signal DIFFERS by tier because each tier's WORK lands in a different channel:
    ///
    /// - The ADJUDICATOR's stdout IS its verdict (a verdict `output`), so an empty or
    ///   whitespace-only stdout is degenerate on EVERY path - including a recorded empty
    ///   result replayed from the log. That is the wedge Gap 18 must catch (and
    ///   let recover): `build_result` records an empty success with no non-empty check, so
    ///   an infra-broken adjudicator's empty result would otherwise fold as a silent
    ///   reject. On a later review round ([`ReviewerOutput::RoundVerdict`]) a verdict line
    ///   that rejects without naming a REQUIRED item is degenerate too: the next round
    ///   could hold the unit to nothing.
    /// - A LENS/ADVERSARY emits its findings to the GRAPH and its stdout is discarded, so
    ///   an empty stdout is the NORMAL outcome, never degeneracy by itself. It is
    ///   degenerate only when the conductor OBSERVED it produce nothing at all: zero
    ///   ReviewFindings from this spawn's emit callback AND an empty stdout. That
    ///   observation is possible only while the agent runs IN-PROCESS (the cli driver);
    ///   on the hosted and the replay path the agent ran out-of-process and its findings,
    ///   if any, are already in the graph, so a result whose outcome is already recorded
    ///   in the log is a VALID outcome, never degeneracy. This is why a healthy
    ///   lens/adversary that correctly emitted its findings and self-reported an empty
    ///   success is NOT misread as degenerate on an out-of-process driver
    ///   (adv-u2gap18-empty-success-is-a-valid-outcome-misread-as-degenerate), with no
    ///   fragile per-spawn actor attribution of the recorded findings. A lens/adversary
    ///   whose role already recorded a finding in this round (`held`, a spawn re-driven after
    ///   its driver died) did its work too, so its empty result is no degeneracy either.
    pub(super) fn reviewer_result_is_degenerate(
        &self,
        output: ReviewerOutput,
        id: &str,
        result: &AgentResult,
        findings_emitted: u32,
        // Whether this spawn's role already recorded a finding this round, before it ran.
        held: bool,
    ) -> Result<bool, Error> {
        if output == ReviewerOutput::RoundVerdict && rejects_without_required(&result.output) {
            // A later round's reject that names no REQUIRED item is no verdict the next
            // round can hold the unit to.
            return Ok(true);
        }
        if !result.output.trim().is_empty() {
            return Ok(false);
        }
        if output != ReviewerOutput::Findings {
            // The adjudicator's verdict IS its stdout: empty is degenerate on both the
            // live and the replay path.
            return Ok(true);
        }
        if findings_emitted > 0 || held {
            // A lens/adversary that emitted a ReviewFinding this spawn, or that its round
            // already holds one from, did its work.
            return Ok(false);
        }
        // Empty stdout, zero observed findings: degenerate only if the agent actually ran
        // in-process. A spawn whose result is ALREADY recorded ran out-of-process - replayed,
        // or hosted as a headless session, whose host records the result - and its findings
        // went to the graph, so its empty stdout is a valid outcome, not degeneracy. The
        // cli driver records no spawn result, so this read is `None` there and the
        // in-process observation stands.
        let events = self.read_current_run()?;
        let replayed = spawn::result_of(&events, id)
            .map_err(infra_fault)?
            .is_some();
        Ok(!replayed)
    }

    /// Run the adjudicator and return whether it approves PLUS its raw output (the
    /// verdict reasoning). Its verdict gates the stage. The adjudicator grounds LAST,
    /// so the lenses' and the adversary's ReviewFindings are already in the graph and
    /// its grounded prompt (via `graph_context`) surfaces the ones about its seed, and its
    /// task closes on every finding its round recorded, by id, whatever file each names
    /// ([`round_findings_block`]), then on the claims made in its review, which its verdict line
    /// decides apart from the work ([`questions::to_decide`]). The reviewer produces no code to integrate. The returned output is the
    /// verdict reason: it is folded into the unit's `reviewed` evidence on approval
    /// (item 4) and into the next attempt's prompt on a reject (item 5). `roster` is the
    /// step's routed review roster (spec 67, criterion 4) - the CALLER's already-computed value
    /// over the routed panel (light or full), [`step_roster`] or [`adjudicator_roster`], or the
    /// reviewers of the meeting that calls it (spec 234), whose conversation ends its `packet` -
    /// stamped verbatim as this spawn's [`SpawnOpts::reviews`].
    /// Its prompt carries the [`adjudicator_contract`] - which findings its verdict line upholds
    /// ([`UPHELD_PROTOCOL`](crate::prompt_surface::UPHELD_PROTOCOL)), how a reject names its REQUIRED list ([`REQUIRED_PROTOCOL`](crate::prompt_surface::REQUIRED_PROTOCOL)) and,
    /// when it is `told` of a choice, how a reject states the next attempt's
    /// ([`NEXT_PROTOCOL`](crate::prompt_surface::NEXT_PROTOCOL)) - and, on a later review round, ends with that round's block, where a
    /// reject naming no REQUIRED item is degenerate ([`ReviewerOutput::RoundVerdict`]).
    // Each argument is a distinct, already-documented review input (stage, agent id, dir,
    // attempt, the ensure-on-park worktree, the step's roster, the review round, its review
    // packet and the choice it is told of) - the same primitive-argument shape
    // `run_reviewer`/`reviewer_spawn_opts` already carry this allow for.
    pub(super) fn run_adjudicator(
        &self,
        st: &Stage,
        adj_id: &str,
        dir: &str,
        attempt: u32,
        ordinal: u32,
        wt: Option<&dyn UnitTree>,
        roster: &[String],
        round: Option<&ReviewRound>,
        packet: &str,
        told: Option<ChoiceTold<'_>>,
    ) -> Result<(bool, String, String), Error> {
        // A check-in's adjudicator is told after its contract what holds the check-in back, and,
        // with an empty `roster`, that it is its round's one reviewer ([`check_in_contract`]).
        //
        // Unlike the other tiers the adjudicator's result IS the verdict, so it is read
        // here (not discarded). `run_reviewer` guarantees it is non-degenerate before it
        // is judged (Gap 18): an empty/whitespace-only verdict is an infrastructure fault
        // that respawns or halts, never a silent reject.
        //
        // The adjudicator never calls `build_review_prompt` (it emits a verdict, not a
        // ReviewFinding, so the finding-recording half of `review_protocol` would be
        // noise) but it DOES run `isolation: false` in the unit's own real worktree
        // exactly like a lens or the adversary, and its own spawn is the historically
        // riskiest one (spec 64 c3's own worktree-deletion tests are all adjudicator-
        // driven) - so it carries the SAME reviewer discipline those two tiers get via
        // `review_protocol` (spec 103, criterion 6), appended directly here, its build cache
        // sentence included exactly when its spawn at `dir` carries a build cache.
        let check_in = self
            .owes_the_runs_account(st)
            .then(|| check_in_contract(roster.is_empty()));
        let prompt = format!(
            "{}{}{}{}",
            self.review_base_prompt(st, dir, attempt, packet)?,
            adjudicator_contract(self.reviewer_has_build_cache(dir)?, told),
            check_in.unwrap_or_default(),
            round.map(ReviewRound::block).unwrap_or_default()
        );
        let resume = round
            .map(|r| self.review_resume_task(st, dir, r, packet))
            .transpose()?;
        let result = self.run_reviewer(
            st,
            ReviewKind::Adjudicator.tier(),
            &review_step_role(ReviewKind::Adjudicator, adj_id, 1),
            adj_id,
            dir,
            attempt,
            ordinal,
            false,
            // The adjudicator's stdout IS the gating verdict, so an empty/whitespace-only
            // stdout is degenerate on every path (including a replayed recorded result), and
            // on a later round so is a reject that names no REQUIRED item.
            if round.is_some() {
                ReviewerOutput::RoundVerdict
            } else {
                ReviewerOutput::Verdict
            },
            // The graph slice carries only the findings about its seed; the verdict weighs
            // every finding of the round.
            true,
            &prompt,
            resume.as_deref(),
            wt,
            roster,
            false,
        )?;
        // The resolved model the adjudicator started on (spec 05 line 52) rides back with the
        // verdict so the `reviewed` status - this spawn's unit event - can carry it.
        Ok((
            verdict_approves(&result.output),
            result.output,
            result.resolved_model,
        ))
    }
}

/// Whether an adjudicator's `output` rejects without naming a single item it requires fixed:
/// a reject a later review round cannot hold the next attempt to. A reject blaming
/// infrastructure judged no code, so it requires nothing and is never this (F3).
pub(super) fn rejects_without_required(output: &str) -> bool {
    !(verdict_approves(output) || spawn::rejects_for_infra(output))
        && spawn::Adjudication::parse(output)
            .is_some_and(|a| a.verdict.is_some() && a.required.is_empty())
}

/// What a reviewer is given of the `accounts` of the pieces it reviews (spec 218), one
/// [`REVIEW_ACCOUNT`] each; empty for none, as a piece handed back under a prompt that asked for none
/// is.
pub(super) fn account_block(accounts: &[accounts::PieceAccount]) -> String {
    let block = |account: &accounts::PieceAccount| {
        let slots = [
            ("unit", &*account.unit),
            ("summary", &normalize_ws(&account.summary)),
            ("not_done", &not_done(account)),
        ];
        fill(REVIEW_ACCOUNT, &slots)
    };
    accounts.iter().map(block).collect()
}

/// What `account` says was asked and not done, on one line, or [`REVIEW_ACCOUNT_ALL_DONE`].
pub(super) fn not_done(account: &accounts::PieceAccount) -> String {
    match account.leaves_undone() {
        true => normalize_ws(&account.not_done),
        false => REVIEW_ACCOUNT_ALL_DONE.to_string(),
    }
}

/// What the reviewers of a check-in are given of the closing `account` of its run, which their verdict
/// checks (spec 218).
pub(super) fn closing_block(account: &accounts::RunAccount) -> String {
    let slots = [
        ("summary", &*normalize_ws(&account.summary)),
        ("planned", &normalize_ws(&account.planned)),
        ("delivered", &normalize_ws(&account.delivered)),
        ("changed", &normalize_ws(&account.changed)),
    ];
    fill(REVIEW_CLOSING_ACCOUNT, &slots)
}

/// The first line of the `reviewed` evidence of a later round's reject that converged: every
/// item it required was a finding outside its delta and no correctness defect, so each went to
/// the operator. The verdict text follows it.
pub(super) const CONVERGED: &str = "converged";

/// The first line of the `reviewed` evidence of a later round that reused the approve recorded
/// under `key` ([`RunCtx::reuse_approve`]) of the tree at `sha`, which it judged again unchanged.
/// The reused verdict's own evidence follows it.
pub(super) fn approve_reused(key: &str, sha: &str) -> String {
    format!("approve reused from {key}: tree unchanged since {sha}")
}

/// The approve a later review `round` of `unit` at `attempt` reuses
/// ([`RunCtx::reuse_approve`]), as its replay key and event: the `reviewed` status of the round
/// `round` reviews from, when that round approved the very tree this one judges. Every
/// condition must hold, so reuse fails closed: the tree this round judges is the tree of the
/// round's base (`same_tree`), so it is the one the earlier round judged; that round's approve
/// records that base as the sha it judged, which a decider's of a change no reviewer of its meeting was
/// asked on does not (spec 234); it recorded the review tier `tier` this round
/// routes to (`None` for both with no depth policy); and what sent the unit back since is one
/// or more merges the post-merge gates blocked ([`CAUSE_INTEGRATE_CONFLICT`]), never a reject
/// or a red gate, which condemns the approve; and the account the unit's writer recorded for this
/// round, or a check-in's for its run, says what the one that round judged said, its answers about the
/// files it changed included, since an account no reviewer read is not approved (spec 218).
pub(super) fn reusable_approve<'a>(
    events: &'a [Event],
    unit: &'a str,
    attempt: u32,
    round: &ReviewRound,
    tier: Option<&str>,
    same_tree: bool,
) -> Option<(String, &'a Event)> {
    if !same_tree {
        return None;
    }
    let (k, _) = round_reviewed_from(events, unit, attempt, round)?;
    let k = u32::try_from(k).ok()?;
    let key = reviewed_key(unit, k);
    let approve = logged_under(events, &key).filter(|e| {
        e.type_ == ledger::TYPE_UNIT_STATUS
            && e.meta.get(META_WORKTREE_SHA) == Some(&round.base)
            && e.decode::<Value>()
                .is_some_and(|v| v["id"] == unit && v["status"] == "reviewed")
    })?;
    // Read at the approve, not at its round's start: a lane's round is judged before the race names
    // its winner, whose account is the one it read.
    let judged = &events[..events.partition_point(|e| e.position < approve.position)];
    let told = |events| (accounts::of_piece(events, unit), accounts::of_run(events));
    if told(judged) != told(events) {
        return None;
    }
    let recorded = recorded_review_tier(events, unit, k);
    let blocked: Vec<bool> = failures_since(events, unit, approve, attempt)
        .map(|v| v["cause"] == CAUSE_INTEGRATE_CONFLICT)
        .collect();
    let sent_back_by_blocked_merges = !blocked.is_empty() && blocked.iter().all(|b| *b);
    (recorded.as_deref() == tier && sent_back_by_blocked_merges).then_some((key, approve))
}
