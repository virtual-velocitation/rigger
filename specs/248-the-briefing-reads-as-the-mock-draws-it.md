# 248: The Briefing's Landed, Rejects and Decisions read as the drawing has them

## Goal

A person who was away reads where a run stands on one page. The Briefing of spec 323 holds every part the
approved drawing shows (`renderBrief`, `docs/design/mission-control-mock.html:1070`), but three of its parts
are not a one-page read. In one run, Landed printed a criterion of about 3,300 characters for each piece, and
Decisions taken printed all 22 decisions the run recorded. Rejects and why prints every attempt that failed for any
cause, with every finding whole. The drawing has one line for each landed piece, one line for each time a review
sent a piece back, and the planner's and the operator's decisions. Above all three the page prints each piece's whole
account, which the drawing does not have. This spec makes the three parts read as drawn, and puts the pieces'
accounts after them.

It replaces what spec 323 says these three parts hold and where the pieces' accounts stand. Everything else of
spec 323 stands.

## What exists today

- `Landed` carries the piece's whole criterion and whole commit
  (`crates/rigger-console/src/console/brief.rs:122`, `:289`), and `landedLine` prints both
  (`crates/rigger-servers/src/console/brief.html:701`). The time and the rejects before are there too.
- `accounts::pieces` answers each piece's newest account, and `brief` already reads it
  (`crates/rigger-domain/src/run/accounts.rs:753`, `brief.rs:200`). `accountsBlock` draws the closing account and
  each piece's whole account under the summary (`brief.html:681`), the one place on the page that shows a piece's
  account as one.
- `came` makes a `Failed` of every `UnitFailed`, and counts a landed piece's rejects among them
  (`brief.rs:263-294`). `reasons` gives each required finding whole, and the review's own words only where there
  is no finding (`:304`).
- A reject's `review_reason` is the decider's whole output: its words, and the JSON line that carries its
  verdict (`crates/rigger-domain/src/ledger.rs:131`, `crates/rigger-conductor/src/conductor.rs:6491`). A reject of
  the plan records no `required` of its own, so its findings stand in that line alone
  (`crates/rigger-conductor/src/conductor/planning.rs:604`).
- rigger records the cause `reject` for refusals of its own too: a record the emit guard refused
  (`conductor.rs:6039`) and a plan's commit it could not take (`:6165`, `:6180`). An attempt starts with the
  `required` list of the reject before it (`:5768`), so such a refusal can carry a review's old findings.
- After the plan's critique rejects, the planner works again under the role `replan`, as `plan/replan#1`
  (`planning.rs:114`, `:622`). `accounts::is_writer` takes the role `implementer` alone (`accounts.rs:540`).
- `decisions` takes every `DecisionMade` that `telling::is_listed` lists, but a message (`brief.rs:328`).
- A decision an agent made carries the id of its spawn. One made at a terminal carries none, and one of
  rigger's own is told by `riggers_own` (`crates/rigger-domain/src/run/stamp.rs:174`).
  `questions::stamped_by` and `questions::recorder_of` read who made one
  (`crates/rigger-domain/src/questions.rs:1876`, `:1894`).
- The run's recorded workflow says which stage makes the plan: `config::is_producer`
  (`crates/rigger-domain/src/config.rs:2200`) over `accounts::stages_of` (`accounts.rs:588`). It is in the
  run's start, which no archive takes. The plan's record, which `RunState.planning` is read from, is moved
  to the archive (`crates/rigger-domain/src/retention.rs:129`).
- An opened run's story has a line for every failed attempt (`brief.html:811`). Its Feed has a line for every
  record, with the whole words a click away.

## Design

**The dash cuts, the page prints.** What a line holds is decided in `brief`, so the route's answer, a saved copy
and the page hold the same. The page cuts nothing and hides nothing by style.

**The first sentence** of a text is the text on one line (`normalize_ws`), up to and with its first `.`, `?`
or `!` that a space follows. A text with no such mark is its own first sentence. There is no limit on its
length. One function, `first_sentence`, holds this, beside `normalize_ws` in
`crates/rigger-domain/src/reply.rs`.

**What a landed piece's line says** is the first sentence of the piece's own account, found by its id among
the accounts `brief` already reads. A landed piece can have no account: a run from before accounts, work an
earlier run landed, an account that does not decode. Its line then gives the first sentence of its criterion,
and says that this is what was asked. With neither, the line has its other facts alone. The commit is its first
7 characters. One no longer than that is whole, and a piece with none still says so. Where the account
says that something was not done, the line ends by saying that something was, so that nobody takes landed for all
done. The words themselves, which have no bound, stand whole in the piece's account below.

**The parts the drawing has read first.** The closing account stays where it is. Each piece's whole account, landed
or not, with what it left undone, stands under a heading of its own after What happens next and the Release block,
above the footer that ends the page. How many accounts could not be read is said there. A run with no piece's
account and none that could not be read has no such block. The `accounts` and `closing` of the route's answer stay
as they are.

**A reject** is a failed attempt of the cause `reject` that a review made. It is a review's where any one of these
holds:

- its `review_reason` has a verdict line (`has_verdict_line`);
- it carries a `contradiction`, as a landing that a later review took back does;
- the adjudicator of its attempt answered.

One rule, in `brief.rs`, says so. The list and a landed piece's count of rejects both read it, so they agree.
rigger's own refusals have none of the three, and are neither listed nor counted. Nor is an attempt that failed
for any other cause.

**Why** is that reject's own reason, never an earlier attempt's:

| `review_reason` | Why |
|---|---|
| has a verdict line | the first finding of the record's `required`; where that list holds none, of the verdict line's `required`, as `Adjudication::parse` reads it; where that holds none either, the decider's words |
| has words and no verdict line | those words, and never the record's `required` |
| is blank, the landing taken back | the words of the `contradiction` alone |

The words of a text are its lines that are not a JSON object. A blank finding is none. The line gives the piece,
the attempt, the first sentence of why, and, where why is a finding, how many more the same list holds, as a
number, where there are more. With nothing to say why, it has no reason.

**Whose decision it is** is read from the record's stamps and never from the name its body gives. Each
entry says which of the two made it, and names neither a role nor a person.

- The planner's: its spawn plans, as the writer (`is_writer`) or as the re-planner (`ROLE_REPLAN`), in a stage that
  produces the plan (`is_producer`) in the run's recorded workflow. Where no workflow is on record, it does so in a
  unit of `RunState.planning`. The critics of the plan do neither, so their decisions are not listed in either case.
  This is one rule of its own, `is_the_planners`, beside `is_writer` in `crates/rigger-domain/src/run/accounts.rs`.
  `is_writer` is not widened, since it also says who may give a piece's account. No stage or persona is known by
  its name.
- The operator's: no agent is stamped on it (`stamped_by`), and it is not rigger's own, which is one that
  `recorder_of` answers as rigger.
- Any other is left out of this part: a piece's builder, test author or reviewer, and rigger itself. Each
  stays on the record and in the Feed.

A listed decision's words stand whole. What a decision must be today to be listed stays. What replaced a
listed one is still looked for among every `DecisionMade` of the run, so the one named may itself not be listed.

## Constraints

- No event type, route, command, flag or config key is added.
- The brief is still answered from the run's records alone.
- The three parts read the same after the run's mechanics are moved to the archive, where its workflow is on
  record.
- Each part still counts its records that could not be read. One that does not decode says neither its cause nor
  whose it is, so it is counted.
- A test holds the facts of a line, never the page's wording
  (`.rigger/instructions/tests-prove-behaviour.md`).
- Hyphens, not em dashes. Both feature lanes green.

## Done when

Landing order: 1, 2, 3. The second uses the first's `first_sentence`. The third needs neither.

- [ ] A landed piece's line says in one sentence what the piece changed, and the pieces' whole accounts stand after
  the next steps (`Landed`, `brief`, `landedLine`, `accountsBlock`, `accountLine`). The two land as one piece,
  because the line stands for the account that leaves the top of the page. This criterion OWNS `first_sentence` in
  `crates/rigger-domain/src/reply.rs`, the `Landed` of `crates/rigger-console/src/console/brief.rs`, its line and
  the place of the accounts in `crates/rigger-servers/src/console/brief.html`, and what section 6.6 of
  `docs/architecture-addendum-mission-control.md` says of both, which is read in review. Which attempts are rejects,
  and so what the count takes, is the second criterion's; until that lands the count is as today. The decisions are
  the third's. `Landed` holds the piece, the first sentence of its account, the first sentence of its criterion
  where it has no account, the first 7 characters of its commit, when it landed, the rejects before and whether its
  account says that something was not done. The test `a_landed_piece_is_told_in_the_first_sentence_of_its_account`
  in `tests/console_brief_periphery.rs` holds, at the route's answer: a piece with an account of several sentences
  over several lines and a commit of 40 characters; one that told its account twice, which gives the newest; one of
  an account with no closing mark; one with a criterion and no account; one with neither; one that left something
  undone beside one that left nothing; and a run from before accounts. A table test beside `first_sentence` holds
  its cases: empty, blank, one sentence, several, each of the three marks, a mark inside a word as in `brief.rs`,
  and a line break. `an_opened_run_shows_its_brief_above_its_account` in `tests/console_brief_page_periphery.rs`
  holds the facts of the drawn line and the order of the blocks: the closing account under the summary, and the
  pieces' accounts after the next steps. `a_piece_not_landed_keeps_its_account` beside it holds that the account of
  a piece that has not landed is drawn there, and `a_landed_piece_with_no_account_is_told_by_what_was_asked` that
  the line of a landed piece with a criterion and no account is of another kind than an account's line.
- [ ] Rejects and why lists the attempts a review rejected alone, each with one sentence of why (`Failed`,
  `reasons`, `came`, `failedLine`). This criterion OWNS the rule of which attempts are a review's rejects, the use a
  landed piece's count makes of it, and their reason in `crates/rigger-console/src/console/brief.rs`, their line in
  `crates/rigger-servers/src/console/brief.html` and the "Rejects and why" line of section 6.6 of
  `docs/architecture-addendum-mission-control.md`, which is read in review. `first_sentence` and the rest of the
  landed line are the first criterion's, and the decisions are the third's. The test
  `the_brief_lists_each_reject_with_one_sentence_of_why` in `tests/console_brief_periphery.rs` holds, at the route's
  answer, in record order: A reject that required three findings, one of them blank and the first of several
  sentences, gives that one's first sentence and that there is 1 more. One that required one gives no number. One
  whose record holds fewer findings than its verdict line goes by the record's. A reject of the plan as rigger
  records it, with no `required` and its finding in the verdict line, gives that finding. One with no finding in
  either, whose decider wrote several sentences above the verdict line, gives the first of them. One of the verdict
  line alone, naming no finding, gives no reason. Each of the three marks carried alone makes a listed reject: a
  verdict line with no adjudicator's result on record, a `contradiction`, and an adjudicator's result with words and
  no verdict line. A refused emit that follows a reject with findings and still carries them, on a piece that then
  lands, is neither listed nor counted. A refused plan commit, an attempt failed on a gate, one refused by git and
  one failed on a conflict are not listed. A piece sent back twice and then landed has two lines, and its count
  agrees with them. `each_form_of_an_account_and_of_a_failure_is_told` in `tests/console_brief_page_periphery.rs`
  holds the facts of the drawn line, with a reason and without one, and with a number of further findings.
- [ ] Decisions taken lists the planner's and the operator's decisions alone, and says which of the two made each
  (`decisions`, `Taken`, `decisionLine`). This criterion OWNS the choice of decisions and who `Taken` says made one
  in `crates/rigger-console/src/console/brief.rs`, its line in `crates/rigger-servers/src/console/brief.html` and
  the "Decisions taken" line of section 6.6 of `docs/architecture-addendum-mission-control.md`, which is read in
  review. It OWNS `is_the_planners` in `crates/rigger-domain/src/run/accounts.rs` too, and the move of `ROLE_REPLAN`
  from `crates/rigger-conductor/src/conductor.rs` to `crates/rigger-domain/src/spawn.rs`, beside the other roles,
  where the conductor then reads it. The landed line and the rejects are the other criteria's. Each entry keeps its
  id, its words whole and what replaced it, in record order. The test
  `the_brief_lists_the_decisions_of_the_planner_and_the_operator_alone` in `tests/console_brief_periphery.rs` holds,
  at the route's answer, a run with a decision by each of: the planner, at its first attempt, at a later one, in its
  first re-plan, `plan/replan#1`, and in that one's rerun after a refused record, `plan/replan#1~retry1`; the
  adversary and the adjudicator of the plan's critique; a piece's builder, its test author and its reviewer; rigger
  itself; and the operator, one naming who made it, one naming nobody and one of several paragraphs. The planner's
  and the operator's are listed and no other. It holds a builder's decision whose body names the operator, which is
  not listed; an operator's replaced by a builder's, which names it; the same answer with the run's mechanics moved
  to the archive; and a run with no workflow on record, whose planner is known from its plan, with the same re-plans
  listed and the same two critics not.

## Landing step

The seat that lands this opens the built Briefing beside the drawing, on a run with landed pieces, with rejects and
with decisions of both kinds, before the work is marked complete on the list. This is no criterion and no test.

## Notes

- Tests that change with this, in `tests/console_brief_periphery.rs`: `the_brief_says_what_came_of_a_run` and
  `the_brief_tells_a_part_with_nothing_in_it_from_one_that_cannot_be_read`. Their `worked` has a builder's decision
  `d-list`, which leaves the list, and an attempt failed on a gate, which does too. The stages `recorded` makes
  name no product, so its `plan` comes to have one. In `tests/console_brief_page_periphery.rs`:
  `an_opened_run_shows_its_brief_above_its_account`, which marks the second decision, and the others that draw the
  accounts block, `what_happens_next_stands_where_nothing_else_does` among them;
  `each_form_of_an_account_and_of_a_failure_is_told`; `a_part_that_cannot_be_read_says_so_in_its_place`, which
  draws a decision of nobody's; and `no_figure_is_told_as_fact_where_the_archive_may_hold_more`, which counts the
  lines. In `tests/console_saved_copy_periphery.rs`, the test that lists the brief's blocks in order (`:285`).
- The rejects of the fixtures in both brief test files, those of `worked` and of the other failure rows, carry none
  of the three marks, so each gains the shape rigger records: a verdict line in its `review_reason` is enough. The
  closing-account row that has its adjudicator's answer is a review's already, and a landing taken back keeps its
  own row. The reject of `critique` in `worked` has a filled `required`, which rigger does not write for a plan.
- `Failed` comes to hold rejects alone, so its name and that of its part in the answer say so, and the page's
  words for the other causes (`causeParts`, `brief.html:717`) go.
- Where neither a run's workflow nor its plan is on record, nothing says who planned, so only the operator's
  decisions stand. The page already says that the workflow is not on record, and that the plan is not or that
  the archive could not be read.
- A sentence that ends in an abbreviation, as "e.g. a list" does, is cut there. The drawing's own cut of a
  reject has the same limit (`mission-control-mock.html:1072`).

## Out

- The figures line, which already says what the drawing says but for its tokens. Spec 324 builds those.
- The words of the closing account and of each piece's account, and the closing account's place.
- The date beside a time: a run spans days.
- "Replaced by" on a decision: a ruling that no longer holds would read as one that does.
- The notices of what could not be read or is not on record: the page never passes a gap over.
- The summary's clause for each piece: spec 323 settled it, and it says where each one stands.
- The headline's words: they say the same as the drawing's.
- The "why" clause of a What happens next entry, which the drawing has and the page does not. It is still owed:
  the rail and the Briefing draw the same entries, so one change gives it to both, and the work list carries it
  as item G52. The rows of the list that wait for the Briefing to read as drawn stay open until it lands too.
- What `rigger status`, `rigger peers`, the story and the Feed print.
- A title for a piece, which no record holds.
- The Knowledge view, which the same request names: it is spec 244's.
