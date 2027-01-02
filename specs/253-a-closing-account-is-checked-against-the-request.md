# 253: A closing account is checked against what was asked for

## Goal

A run ends with a closing account, and someone other than its writer checks it. The check is against the run's
criteria, which are the spec author's reading of what was asked for. So where the spec left something out, the account
does not say so, nobody is asked to look, and a person who reads "checked by" cannot tell what it was checked against.
And nothing tells a new project that its reviewers will be asked to judge accounts at all.

With this, the check is against the request where one is on record and against the spec where none is, and `rigger
status`, `rigger graph --show` and the Briefing say which. It is so of the one account of a run of one piece too,
where that serves as the closing one. Before a project's first run rigger says that reviewing accounts is part of what
its reviewers are asked. The request is `docs/design/console-intent.md`, "Plain-words accounts, written as part of the
work".

## What exists today

- A request is a decision made at a terminal that governs the spec and holds the words of who asked in `request`.
  Those that stand are read by `standing_requests` (`crates/rigger-domain/src/review.rs:1073`).
- Every agent a run starts on a spec is sent each of the operator's decisions that govern it, whole, requests and
  replaced ones among them (`AskedDriver::told`, `crates/rigger-conductor/src/asked.rs:52`; `at_launch`,
  `crates/rigger-domain/src/telling.rs:404`). The check-in's writer and its reviewers are too.
- The seats of a review held as a meeting are given the standing requests apart, or that none is on record (`confer`,
  `crates/rigger-conductor/src/conductor/review.rs:1436`; `PieceMeeting::opening`, `review.rs:1579` of the domain).
  They are read from the log at each start, a resume's too, and where none stands the seat is told to judge the piece
  by its criterion (`ROOM_NO_REQUEST`, `crates/rigger-domain/src/prompt_surface.rs:252`). A check-in reviewed by steps
  is given neither.
- The writer is told to write from "what the run set out to do", its pieces and its own changes, and to say where the
  run revised the owner's words on a part (`CLOSING_ACCOUNT`, `crates/rigger-conductor/src/prompt_surface.rs:170`).
  The reviewers are told to find where the account disagrees with that (`REVIEW_CLOSING_ACCOUNT`, `:636`). What the
  run set out to do is its criteria (`RUN_PLAN`, `:272`; `run_plan_block`,
  `crates/rigger-conductor/src/conductor.rs:11901`).
- A review round's first record is its mark, a `UnitStatus` with the commit it judges (`review_round_start_sha`,
  `conductor/review.rs:660`). A meeting whose builder changed something records another for the same attempt
  (`take_in`, `:174`). `rigger reset --runs` leaves marks on the log.
- `accounts::closing` answers a closing account and who checked it (`Checked`,
  `crates/rigger-domain/src/run/accounts.rs:1082`, `:1074`). `closing_account_lines` (`src/cli/observe.rs:668`) and
  `Closing` of the Briefing (`crates/rigger-console/src/console/brief.rs:94`) tell it, and so does `rigger graph
  --show account:<run>` once spec 252 has landed. None says against what. Where the workflow declares no check-in, the
  reviewed account of the run's one piece serves (`Closing::OnePiece`, `:1067`).
- The plan of a run is on its record before a piece starts, and again each time it changes (`harvest_proposed`,
  `crates/rigger-conductor/src/conductor/planning.rs:1139`). `accounts::plan` (`accounts.rs:1020`) lists its pieces
  from that, and `closing` tells by the same list that there is one.
- `rigger setup`, `rigger init`, `rigger validate` and the start of `rigger run` say nothing of accounts.
  `fresh_run_if_requested` (`src/cli/run.rs:1997`) is where every start begins or adopts its run, and a run's start
  stays on the log for good.

## Design

**Which accounts.** The closing account of a check-in, and the account of a run's one piece where the workflow
declares no check-in. As that piece's writer is asked, and again as its review starts, the conductor reads from the
run's record that no check-in is declared and that the plan holds no other piece, by the list `closing` uses. Where
the plan gains a piece after that, the account does not serve, and what its mark names is not told. Where it comes
down to one piece after that piece's review began, the account serves with a mark that names nothing, and is told as
today.

**What it is checked against.** As a round of the review of such an account starts, its first mark also names the
requests of the run's spec that stand then, under `requests`: their ids, in the order of the log, or an empty list
where none does. That mark is the one authority: the reviewers are told from it and a person is told from it, and no
reader works it out from the requests on the log. A later mark of the same round, made in a meeting, has no `requests`
and changes nothing. So a round's mark is the one of its attempt that has them, wherever the account stands in the
log: a meeting can have it told again after that mark. A round resumed after a crash has the mark it made before, and
names nothing anew. A request recorded after the mark reaches the reviewers as any decision of the operator's does,
and the next round's mark names it. A run with no spec has no request and no text to check against, so its mark has no
`requests`. Nor has the mark of any other piece or of a stage that only reviews.

One read of the mark, in `accounts.rs`, serves the prompts, the reuse of an approve and a person. It answers one of
three: the requests named, an empty list, or that the mark has no `requests`. None of them is taken for another.

**What the writer is told.** Where requests stand as it is asked: their ids, that their words are among the operator's
decisions it was sent, and to say what of them is delivered and what is not. Where none stands: to write against the
spec's text, its Goal where it states one. In a run of no spec it is told neither, and writes from what the run set
out to do, as today.

**What the reviewers are told.** Where the mark names requests: their ids, that their words are among the operator's
decisions they were sent, and to check the account against them. Where it names none: that no request was on record
when the review began, and to check the account against the spec's text, its Goal where it states one. So the words
are true of a spec with no Goal. Where the mark has no `requests`, as in a run of no spec or a round an older rigger
began, they are told neither. They go on checking the account against the criteria, the pieces' accounts and the
change, as today. Reviewers by steps and the seats of a meeting are given the same words.

**The opening of its meeting** says the same. Where the mark has `requests`, `confer` gives the room the ones it
names, their words found by id, one that was replaced since included, and does not read the log for those that stand.
Where it names none, the opening leaves `ROOM_NO_REQUEST` out, since the words above say what to check against. The
meeting of any other piece, and one whose mark has no `requests`, opens as today.

A builder's session that the meeting starts, after a resume too, is given the ask for its account with them
(`starting`, `conductor/review.rs:312`). That ask goes by the mark as well, and not by the requests that stand at that
moment. Where an attempt starts there is no mark of it yet, so its writer's ask goes by the requests that stand then.

**A request can ask for more than the spec does.** The account then says what was left out. What a reviewer requires
is that the account says so, never that this run builds it.

**An approve of an unchanged tree** is reused only where the two rounds' marks name the same requests, both have an
empty list, or neither has `requests`. Else the account would read as checked against words nobody checked it against.
So an approve of a round whose mark an older rigger made is not reused in a run on a spec.

**What a person is told.** Beside who checked or refused a closing account, that of a run's one piece included: that
it was against what was asked for, with the ids, or against the spec, since no request was on record when the review
began. That stays true where one was recorded since. An id is what `rigger graph --show` takes. The words are never
said to be the owner's, because a request may hold another's. Nothing is said of an account that nobody checked, of a
round whose mark says neither, or of one from before this. Where the owner's words stand over the closing account
(spec 252), this is said of the writer's, which is told beneath his: nobody checked his words. Once an approved
account written with sight of them replaced them it is the account, and this is said of it as of any. Where it
confirmed them it stays beneath, and this is said of it there.

**The first run.** Where the project's record holds no run's start, `rigger run` says on one line of stderr, before it
begins the run, that each piece's writer leaves an account of its work in plain words, and that whoever reviews the
work is asked to judge that account with it. It is said once the start has passed what refuses it over its text. A
start that then fails before it records its run leaves the record as it was, so the next says it again. It is there
and not in `rigger setup`, because a project can be set up by `rigger init`, by hand or by a clone, and each comes to
its first run here. It is said whatever the workflow declares, and stops nothing.

## Constraints

- No event type, command, flag or config key is added.
- A run is not refused, held or slowed for want of a request.
- The brief is still answered from the run's own records alone.
- An older rigger on the same record passes over `requests` and tells who checked an account, as today.
- A test holds what is recorded, given and told, and takes a message's words from the product
  (`.rigger/instructions/tests-prove-behaviour.md`).
- Nothing assumes a host, a language, a store or an operating system. Hyphens, not em dashes. Both feature lanes
  green.

## Done when

Landing order: 1, then 2. The third needs neither, and shares no file with them. The first and the second both touch
`crates/rigger-domain/src/run/accounts.rs`, where the first adds the read of a round's mark and the second what
`closing` answers, and `tests/closing_account_periphery.rs`, where each adds its test.

- [ ] The writer of a run's closing account is asked to write it, and its reviewers to check it, against the requests
  that stand for the run's spec, or against the spec where none does, and so of the one piece whose account serves
  (`review_round_start_sha`, `mark_commit`, `account_ask`, `account_told`, `closing_block`, `account_block`,
  `REVIEW_CLOSING_ACCOUNT`, `REVIEW_ACCOUNT`, `CLOSING_ACCOUNT`, `AUTHOR_ACCOUNT`, `confer`, `starting`, `PieceRoom`,
  `opening`, `ROOM_NO_REQUEST`, `reusable_approve`). This criterion OWNS which account is so checked, the mark's
  record and its one read, both prompts, the opening of such a meeting, the reuse of an approve, and every caller of
  the functions whose signature it changes: `review_unit`, which makes the mark at two places, `take_in` for
  `mark_commit`, `reuse_approve`, and the callers of `closing_block` and `account_block` and the makers of a
  `PieceRoom` in tests. What a person is told is the second's.
  `a_closing_account_is_checked_against_the_requests_that_stand` in `tests/closing_account_periphery.rs` holds,
  through the built binary, what the writer and each reviewer of the check-in are given, by the words that say what to
  check against and not by the whole prompt, which holds every decision of the operator's: the ids of two requests
  that stand, and not that of one a later request replaced nor of one that governs another spec; with none on record,
  the spec's text in their place, and the same for a spec that states no Goal; in a second round, a request recorded
  since the first; and in a run of no spec, neither. It holds the same of the writer and the reviewers of a run's one
  piece where no check-in is declared, and that a piece of a run of two, and the one piece of a run with a check-in,
  are asked and reviewed as today. Tests beside `account_told` read the whole prompt a seat of a check-in's meeting is
  started on and hold that the closing block and the opening name the same requests, the mark's, and that neither says
  none is on record where the mark names some, nor sends the seat to its criterion where it names none: with no
  request and no resume; with a mark that names none and a request recorded before a resume; with a mark that names
  one that was replaced before a resume, its words given; and after the builder's change made another mark. They read
  the prompt of a builder's session started after a resume too, and hold that its ask, the closing block and the
  opening name the same requests, with a mark that names one that was replaced before the resume and with a mark that
  names none and a request recorded before it. One of them is of a run's one piece, and one holds that the meeting of
  any other piece opens as today. A table beside the read in `accounts.rs` holds its three answers, each from a mark
  that has them. Rows added to `a_later_round_reuses_the_approve_of_an_unchanged_tree_and_fails_closed`
  (`crates/rigger-conductor/src/conductor/tests.rs:20358`), of a check-in in a run on a spec whose second mark the run
  itself makes, hold that an approve is reused where the two marks name the same requests and where both have an empty
  list, and not where they differ, nor where the first mark has no `requests` and the second an empty list. The
  paragraph on the closing account in `docs/architecture.md` (`:441`) says it, which is read in review.
- [ ] `rigger status`, `rigger graph --show` of its address and the Briefing say what a checked closing account was
  checked against (`accounts::closing`, `Checked`, `closing_account_lines`, `Closing`, `closingBlock`,
  `checkedParts`). This criterion OWNS the read, the three tellings and every caller of `closing` and `Checked`,
  `handed_back` among them. The mark it reads is the first's. They land as one piece, because each is the one read's
  answer. `rigger_status_says_what_a_closing_account_was_checked_against` in `tests/closing_account_periphery.rs`
  holds, through the built binary and of both commands: one checked against two requests, one refused against one, one
  checked against the spec, and the same with a request recorded after the mark, still told as the spec and with no
  word that none is on record now; one told again in its meeting after the mark that names its requests; the account
  of a run's one piece, reviewed by steps and in a meeting; one the owner corrected, one that replaced his words
  since; and, each told as today, one nobody checked and one whose mark has no `requests`.
  `the_brief_says_what_a_closing_account_was_checked_against` in `tests/console_brief_periphery.rs` holds the same at
  the route's answer, and with the run's mechanics moved to the archive.
  `the_page_says_what_a_closing_account_was_checked_against` in `tests/console_brief_page_periphery.rs` holds the
  facts drawn, each id among them, for requests, for the spec and for neither, of a check-in and of a run's one piece.
  Section 6.6 of `docs/architecture-addendum-mission-control.md` says it, which is read in review.
- [ ] Before a project's first run, `rigger run` says that reviewing accounts is part of what its reviewers are asked
  (`fresh_run_if_requested`, `last_position`, `TYPE_RUN_STARTED`). This criterion OWNS that line alone.
  `a_projects_first_run_says_its_reviewers_judge_accounts` in `tests/new_run_critique_refusal_periphery.rs` holds,
  through the built binary: the line is said once, before the run's start is recorded, in a project set up by `rigger
  init` and in one by `rigger setup`; it is not said by a start refused over its text, by a relaunch, by a second run,
  by one begun with `--fresh` after the first, nor after `rigger reset --runs`. `docs/handbook/authoring-loops.md`
  says it in "Running Rigger on a new project" (`:200`), which is read in review.

## Notes

- This lands after spec 252, whose address, whose writer and time in what `closing` answers and whose telling of a
  corrected closing account it builds on, and so after specs 249 and 250. Spec 250 also changes `prompt_surface.rs`,
  `src/cli/observe.rs` and `docs/architecture.md`, each at another place.
- Spec 252 also extends `CLOSING_ACCOUNT` and `REVIEW_CLOSING_ACCOUNT`, and has `reusable_approve` ask again where a
  reviewer was not given a correction that stands. What this adds to each stands beside that.
- Specs 255 to 258 move some of the code this stands beside. Each line cited stands at `ff2d6b9ea8` and is read again
  at the launch.

## Out

- Recording the request or the Goal again at a run's start. The request is on the log already, and the start names the
  spec and the commit that holds its text, which git says who wrote.
- Showing the request's words on the Briefing.
- What the account of any other piece was checked against. It is reviewed with its change, by its criterion.
- Saying that a spec states no Goal. The account was then checked against the spec's text, which is what is told.
- Saying of a closing account that it was written late, or before its work was on the main line. Where the work landed
  is told beside it.
- Saying at a run's start that no request is on record. `rigger critique` says it before.
- Saying whether a request holds the owner's words or another's.
