# 316: A reject's re-plan survives a hold

## Goal

A re-plan that a plan review's reject asked for is never made when a person holds the run
before it launches. After the release the next round reviews the unchanged plan, which
spends a round and one of the gate's attempts. The same re-plan is lost where the driver
ends between the reject and the re-plan's request, and where the re-plan was requested and
never ended.

## What exists today

- A plan review's round re-plans only for a reject its own call recorded. `plan_critique_loop`
  (`crates/rigger-conductor/src/conductor/planning.rs:238`) holds that reject in memory
  (`:283`): "a round entered from the log carries none, so it re-plans nothing."
- A round entered from the log knows its attempt and the reject's words from the log alone
  (`:197`, `:278`). The reject is there as a `UnitFailed` of the gate. No record says a
  re-plan is owed.
- A re-plan is the spawn `plan/replan#N`, and `plan/replan#N~retry1` where the first
  session's record was refused (`re_plan`, `planning.rs:71`). Its request and its result are
  written by the host, not by `re_plan`.
- A re-plan parks before its request is written where a person holds the run and the driver
  was started to adopt it, as `rigger release` starts one (`HeldDriver::spawn`,
  `crates/rigger-conductor/src/held.rs:275`).
- The test `a_plan_critique_round_re_entered_in_a_later_process_opens_with_the_logged_reject`
  (`crates/rigger-conductor/src/conductor/tests.rs:54987`) holds today's behaviour: a parked
  re-plan, a round entered again, and a review told the plan is unchanged. Its driver
  records no spawn.

## Constraints

- A reject the call itself recorded is re-planned as today. The log decides only for a round
  entered from it, and nothing held in memory decides for that round.
- A round entered from the log re-plans only where the log shows that the driver records its
  spawns: the spawn of the adjudicator that rejected is on it. A project whose driver records
  none re-plans as today.
- A re-plan has ended where either of its two sessions has, by the one rule the tree has for
  an ended spawn (`ended_by`, `crates/rigger-domain/src/spawn.rs:1232`). An error a session
  ended on is an end, so that re-plan is not made again. A liveness fault alone is not one, so
  that re-plan is made again.
- A round whose own adversary or adjudicator has a request on the log finishes on the plan it
  began with and re-plans nothing, since what those reviewers said was said of that plan.
- What a round entered from the log does about its reject is what a round in one process
  does (`remediation`): a reject that spent the gate's attempts escalates and re-plans
  nothing, and a gate a person resumed past its bound re-plans before it reviews.
- The reject that stopped a gate on a defect of the spec is not re-planned when a person
  resumes the gate. The stop's own record says which reject that was (`spec_defect_stop`),
  whether or not it also spent the gate's attempts, and the round the resume opens reviews the
  plan as it stands. A later reject of that gate is re-planned like any other, and the stop
  fires where it does today.
- No new kind of record is added.
- Hyphens, not em dashes. Every gate green.

## Done when

- [ ] A round of a plan review that is entered from the log re-plans before it reviews, where
  the reject it answers is on the log with the spawn of the adjudicator that made it, neither
  session of the re-plan for it has ended (`ended_by`), no reviewer of the round has a request
  on the log, and the reject is not the one that stopped the gate on a defect of the spec
  (`plan_critique_loop`, `re_plan`, `spec_defect_stop`). This criterion owns when a round
  entered from the log re-plans. The test
  `a_plan_critique_round_re_entered_in_a_later_process_opens_with_the_logged_reject` keeps its
  present case, a driver that records no spawn, whose round re-plans nothing. Every other
  test here has a driver that records its spawns. Tests prove the re-plan is made where it
  parked on a person's hold before its request was written, the log holding no request for it
  before the release; where the driver ended between the reject and the request; where it was
  requested and never ended; and where it has a liveness fault alone. Tests prove none is
  made where the re-plan ended, where only its second session ended, where it ended in an
  error, where the round's adversary has ended or has only been requested, and where a person
  resumed a gate the reject stopped, with attempts left and with none. Tests prove that a
  reject which spent the gate's attempts escalates, that a gate with a bound of two and one
  reject on the log re-plans, and that a gate resumed past its bound with one attempt granted
  re-plans before it reviews.

## Out

- A re-plan that ended in an error. After a release the round reviews the plan as it stands,
  as today.
- Units a re-plan proposed before it was cut off. They stand beside those its relaunch
  proposes, as a first plan's do.
- What `rigger reset --runs` asks of git about an item: its own spec, once the cause that
  keeps landed items is measured.
