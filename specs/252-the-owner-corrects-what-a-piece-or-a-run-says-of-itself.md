# 252: The owner corrects what a piece or a run says of itself

## Goal

Each piece of work leaves an account of its change, and each run a closing account. `rigger status` and the Briefing
give both to a person, and the check-in and the reviewers are given the pieces'. Agents alone can write them: the emit
guard refuses an account its writer did not record (`read`, `crates/rigger-domain/src/run/accounts.rs:393`). An owner
who reads there that something was done that was not can only record a decision beside it, and every read goes on
giving the words he knows are wrong.

With `rigger correct` (spec 249) he corrects what a part of the project is for, until an account written with sight of
his words counts, or he accepts the one beside them. The command refuses an account of a change. The request is
`docs/design/console-intent.md`, "Plain-words accounts, written as part of the work": "The owner can correct any of
them", until the same two things, and "Each account says who wrote it and when, and every earlier version stays
readable". A run that revised his words says so in its closing account, and one that confirmed them is named beside
them, under his name and date. With this, all of that holds of each account rigger tells.

## What exists today

- A piece's account is a `summary` and what was `not_done`. A closing account is a `summary` and what was `planned`,
  `delivered` and `changed`. Each is the newest its writers told, or that of the lane that won (`of_piece`, `of_run`,
  `accounts.rs:976`, `:982`). Where a workflow has no check-in, the reviewed account of a run's one piece serves as
  the closing one (`closing`, `:1082`).
- One writer can tell its account again: in a later attempt, or in its piece's meeting. Once the piece or the check-in
  is over, nobody does. The newest is told and the earlier ones nowhere (`newest`, `:957`), and neither `PieceAccount`
  nor `RunAccount` says who wrote it or when (`:93`, `:114`). The record has both.
- A session's request (`SpawnRequested`) holds the prompt it was started on, and is recorded once. A turn asked of a
  session that is open has a request too, which holds its message alone (`request`,
  `crates/rigger-conductor/src/conductor/review.rs:254`).
- A review of an unchanged tree is not held again where the writer's account is what the approve before judged
  (`reusable_approve`, `conductor/review.rs:2801`). An account's answer records which correction of a file it was
  written over, so a file corrected since has the panel asked. Nothing does that for the account itself.
- The closing account says where the run wrote over his correction of what a file or a part is for, and its reviewers
  find fault where it does not (`CLOSING_ACCOUNT`, `REVIEW_CLOSING_ACCOUNT`,
  `crates/rigger-conductor/src/prompt_surface.rs:170`, `:636`).
- A check-in with no reviewer records no approval (`review_unit`, `conductor/review.rs:1098`), and its account is told
  as checked by nobody.
- A person is told them by `rigger status`, of the clone's current run (`piece_account_lines`,
  `closing_account_lines`, `src/cli/observe.rs:648`, `:668`), and by the Briefing, of any run (`brief`, `Landed`,
  `Closing`, `crates/rigger-console/src/console/brief.rs:182`, `:129`, `:94`), through `accounts::pieces` and
  `accounts::closing` (`accounts.rs:1001`). `rigger graph --show` tells neither.
- Agents are given them in three places. The check-in and its reviewers get every piece's in the run's plan
  (`run_plan_block`, `crates/rigger-conductor/src/conductor.rs:11901`). Reviewers get the one they judge
  (`account_told`, `crates/rigger-conductor/src/conductor/review.rs:744`). A stage that only reviews gets those of the
  landed pieces (`landed_accounts`, `:1720`). No other run is given any.
- `rigger correct` records a `DecisionMade` whose `account` is `of: "correction"`, with one entry in `files` or in
  `parts` (`correcting`, `accounts.rs:655`), or a decision whose `supersedes` names the one that stands (`accepting`,
  `:688`). `corrected` refuses one with no such entry (`:475`), and `refuse_ending` an agent's decision that names a
  correction (`:844`). `which_stands` says which of two stands (`crates/rigger-domain/src/run/part_accounts.rs:356`).
  Every reader of the corrections of parts takes them from `corrections` (`:324`).
- `rigger graph --show` takes `account:<run>/<unit>/<n>`, one account of a part (`ADDRESS`, `Asked::of`,
  `PartAccounts::at`, `crates/rigger-domain/src/run/part_accounts/parts.rs:57`, `:453`, `:830`). Nothing answers the
  same with less after the run. `rigger correct` refuses the one it takes, since an account is no part (`owner_says`,
  `:525`).
- A record that names a run is that run's wherever it stands in the log (`RunPlace::holds`,
  `crates/rigger-domain/src/run/opened.rs:178`), and the store leaves a run its writer named (`Stamp::mark`,
  `crates/rigger-domain/src/run/stamp.rs:141`). What is made at a terminal names the run live in that clone, or none.
  No argument of an emit can name one (`append_emit`, `crates/rigger-servers/src/mcpserver.rs:1199`).
- `rigger reset --runs` leaves every decision on the log. Over a local log it moves a run's plan and its sessions'
  requests to the archive beside it, and with no plan nothing tells whether one piece's account serves
  (`without_its_plan`, `brief.rs:261`).
- In the peers lists a correction is labelled by what ended it (`endings`, `part_accounts.rs:481`), and one that is
  not in that answer as any decision is: HISTORICAL once a later one names it in `supersedes` (`Evidence::superseder`,
  `crates/rigger-domain/src/sidecar.rs:311`).

## Design

**The rule.** From when he records them, the owner's words are that account wherever rigger tells it, in his name,
with the writer's own newest account beneath them. They end when he corrects it again, when he accepts the writer's,
or when an account its writer told with sight of them, in other words than his, counts. No end and no reset of a run
ends them.

**When an account counts.** A piece's counts once the attempt that told it is integrated into the run, and a run's
closing one once its check-in is approved. Where no reviewer is declared for the check-in, it counts once that is
integrated, and is told as not reviewed. Of what an attempt told, the newest counts. Until then his words are the
account. Where that attempt is rejected they still stand, and the next attempt is given them again. Where a landing is
taken back, its account no longer counts.

**What is sight.** An account is written with sight of a correction where it is told after a session of its seat in
that attempt was started on a prompt that gives his words. The record shows that by its order: the correction, then a
request whose prompt names the correction's id, which every prompt gives with his words, then the account. Nothing new
is recorded. An account told before that request has no sight, whatever session its seat had since. A builder asked
for another turn in a session that was open when he corrected is not given his words, so they stand over what it then
tells.

**Confirmed.** Where an account told with sight says his own words again and counts, his words stay the account, under
his name and date, and every read adds which run and piece confirmed them. Its `summary` is then his words, blank
space aside. The rest of it is told beneath as the writer's. The correction has not ended. Until it counts it is told
as any other told with sight, and where its attempt is rejected nothing is named as confirming.

**Revised.** Where an account told with sight replaced his words, the run's closing account says that the run revised
them, of which piece, and what is said now. Where it is the closing account itself that was retold, or the account of
the one piece that serves as it, that account says it revises his words. Silence is a reviewer's finding, as it is for
a file.

**Naming one.** `account:<run>/<piece>` is a piece's account and `account:<run>` a run's closing one. `<run>` is the
run's whole id. `rigger graph --show` and the `show` of `rigger_graph` take both, and so does `rigger correct`. It
still refuses `account:<run>/<unit>/<n>`. `rigger status` and the Briefing give the address of each account they tell,
to be copied. Where a run's closing account is that of its one piece, `account:<run>` is that piece's: it is told and
corrected as that.

**The acts** are spec 249's. `rigger correct <address> "<words>"` records a correction, and a second one replaces the
first. `rigger correct <address> --accept` ends the one that stands, and the writer's account is the account again. A
correction that was replaced does not come back. Each prints what `--show` then says. Refused, with nothing recorded:
what spec 249 refuses (blank words, an acceptance where none stands, an act made in a run), and an address no account
is at. An account is corrected by this command alone: a decision recorded with `rigger emit` that is such a
correction, or that names one in `supersedes`, is refused with the `rigger correct` command shown, whether or not a
run is live in that clone. So a piece with no account, a run that ended without one and a run from before accounts are
refused, because there is nothing there to correct.

**The record** is a correction whose `account` has, in place of its entry of `files` or `parts`, the key `whose`: the
`run` and, for a piece's, the `unit`. It has his words under `account`. It has exactly one of the three. It has no
`base`, `commit` or `over`, since the run's own record says what ends it. Its `summary` names the piece or the run and
holds the words. What it replaces it names in `supersedes`. `refuse_ending` holds for it as for any correction, in
words that fit an account. `corrections` passes it over, so no read, launch or count of a part sees it, and `endings`
answers for it beside those of parts.

**Whose it is.** The correction, and the decision of an acceptance, name the run the account is of, whichever clone
they are given in and whether or not any run is live there. So a read of that run has both and reads nothing more. The
guard takes the command's record as the owner's and of that run. One that names a run and no clone counts as rigger's
own today (`riggers_own`, `stamp.rs:179`), so the command hands the guard what tells them apart. What it hands is the
builder's choice, and no argument of an emit can say it.

**One read.** Which correction stands over an account, and what ended each other, is `which_stands`' answer over those
of that account. What replaced one is there the first account told with sight of it, in other words, that counts. His
own later correction or acceptance comes first where he made one. No second rule is written, and every read takes its
answer: the peers lists too, so that of two corrections that raced they show the earlier as ended, as `--show` does.

`pieces`, `plan` and `closing` answer it with the writer's account, who wrote that and when. `of_piece`, `of_run`,
`account_of` and `closing_of` stay the writer's alone, because what was handed back, what a review judges and whether
an approve is reused go by what the writer said. What an account answers about files and parts is not touched: those
are corrected by spec 249.

**What `--show` reads** is the run as the console opens one (`dash_read_opened_run`, `src/cli/dashboard.rs:869`), the
archive beside a local log included, for the command, the tool and `rigger correct` alike. Where the run's plan cannot
be read and no closing account is on the log, `account:<run>` says that it cannot be told, as the Briefing does, and a
correction of it is refused. `rigger status`, the peers lists and the Briefing read a session's request that a reset
moved from there too, and only where an account that counts was told after a correction of it. Where the archive is
gone, sight cannot be told: his words stand, and the read says why. An address of no run and one of no account are
answered as any term nothing is found for.

**What a person is told.** Of every account, who wrote it and when. Of a corrected one, first his words, that they are
the owner's, when he recorded them and the id of the record, and "not reviewed" because he wrote them. Then the
writer's whole account with who wrote or checked it, and that it was written before his correction, after it without
sight of it, or with sight of it and does not count yet. He can accept it in each case. His words stand for the whole
account. So what the writer says was not done, or was planned, delivered or changed, is told beneath and nowhere as a
fact. Once an account written with sight replaced his words, it is told as any. Once one confirmed them, his words are
told first as before, with who confirmed them.

`--show` also lists what came before: each account the writer told earlier, whole, with who wrote it and when, the one
he corrected first; and each correction that ended, with his words, its date and how it ended.

**What agents are told.** Whatever gives an agent an account that is corrected gives his words first, as the owner's,
and the writer's beneath: the run's plan, so that the check-in writes its closing account from his words; what the
reviewers of that piece or that check-in are given; and the landed accounts. What the run wrote over his correction of
a file or a part follows a piece there as today (`RUN_PLAN_REVISED`). A writer asked for an account that is corrected,
in a later attempt, a lane or a session started on its meeting, is given his words with the ask (`account_ask`). Once
an account written with sight of them counts, the check-in's writer and its reviewers are given that as the piece's
own, and his words only as a correction that has ended, beside that piece. The check-in's writer is asked to say so
(`CLOSING_ACCOUNT`), and its reviewers to look for it (`REVIEW_CLOSING_ACCOUNT`). Where the closing account itself is
corrected, and where a corrected piece is the run's one and no check-in is declared, the ask with his words is also to
say that the account revises them where it does, or to give them again as its `summary` where they are right, and the
reviewers are told the same. The writer of any other corrected piece is told that second thing alone. Nothing is
refused for want of an account that follows them: that is a reviewer's finding. An agent already at work is not
interrupted. A reviewer whose session stays open in a meeting has them at its next turn, as it has an account told
again (`changed_since_asked`, `review.rs:217`).

**A reused approve.** An approve is reused only where each reviewer who gave it was given every correction that stands
of the accounts it judged: a piece's own, and for a check-in the run's and its pieces'. The record shows that as it
does for a writer: a request of that review that comes after the correction and names its id, whether it started a
session or asked an open one for a turn. A review of steps reads the account once, as its round starts (`review_unit`,
`review.rs:1126`), and a meeting's open session has his words at its next turn. Of an approve that was itself reused,
the review that first gave it is asked. Otherwise the panel runs and is given his words beside the account, so that a
reviewer compares the two.

## Constraints

- No event type, command, flag or config key is added. `account:<run>` and `account:<run>/<piece>` are new addresses.
- With no correction of an account on record, every read and prompt is as today and reads nothing more, but for the
  addresses, the writers and the times that `rigger status` and the Briefing give.
- A correction changes nothing else of its run: not its state, its pieces, its counts nor the moment and the length
  the Briefing gives it, as a landing does not.
- An older rigger on the same record lists such a correction as a decision and tells the writer's account.
- A test holds what is recorded and told, and takes a message from the product
  (`.rigger/instructions/tests-prove-behaviour.md`).
- Nothing assumes a host, a language, a store or an operating system. Hyphens, not em dashes. Both feature lanes
  green.

## Done when

Landing order: 1, then 2 and 3 in any order. Where the first changes what `pieces`, `plan` or `closing` answers, it
changes their callers in `brief.rs` and `conductor.rs` only so far that each goes on giving the writer's account. What
those two files then say of a correction is the second's and the third's, which share no file. The first and the third
both touch `docs/architecture.md` and `tests/closing_account_periphery.rs`, each at the places its own text names.

- [ ] At a terminal the owner corrects a piece's account or a run's closing one, or accepts the writer's, and `rigger
  graph --show` and `rigger status` say so (`accounts::refuse_emit`, `corrected`, `refuse_ending`, `correcting`,
  `accepting`, `corrections`, `which_stands`, `pieces`, `plan`, `closing`, `cmd_correct`, `owner_says`, `Asked`,
  `what_for`, `graph_answer`, `check_emit`, `emitted`, `emit_event`, `cmd_emit`, `Server::emit`,
  `migrate_project_identity`, `endings`, `read_beside_live_runs`, `piece_account_lines`, `closing_account_lines`).
  This criterion OWNS the addresses, the record, the run it names, the refusals, what is sight and when an account
  counts, which correction stands, the writer and the time that `pieces`, `plan` and `closing` answer, the two reads
  at a terminal, the label in the peers lists and every caller of the functions whose signature it changes. They land
  as one piece, because neither the act nor a read can be observed without the other. The Briefing is the second's,
  and what a run's agents are given the third's. `the_owners_words_are_an_account_until_one_written_with_sight_counts`
  in `tests/piece_account_periphery.rs` holds, through the built binary, for a landed piece, for one that never landed
  and for a closing account: both reads give the owner's words as his, with the date and the id, and beneath them the
  writer's account, who wrote it, when, and that it was before his correction; a second correction replaces the first;
  an acceptance gives the writer's newest account back and not the first correction; and `--show` lists each that
  ended and how, and the writer's earlier accounts, the one he corrected first. Over a run's records it holds both
  sides of sight, for a piece and for a closing account: an account of a session whose prompt gave his words ends the
  correction once it is integrated or approved, and neither before nor where it was rejected; one of a session already
  at work does not, integrated or not, nor does one of a turn in a session that was open, and each is told as written
  without sight; and his own acceptance, made before the account counted, is what `--show` says ended it. An account
  told before a session of its seat was started with his words, which then told none, leaves his words the account
  once the piece is integrated; and one that says his words again leaves them the account, in his name, and not among
  those that ended, with the run and the piece that confirmed them once it counts, and with none named before that nor
  where it was rejected. `rigger peers` lists for that run the correction that stands as LIVE, and as ended, by what
  ended it, one he replaced, one he ended by an acceptance, one that an account with sight ended, and the earlier of
  two that raced; one that was confirmed is LIVE. It holds that `--show`, `rigger status` and `rigger peers` say the
  same of each after `rigger reset --runs`, and that with the archive gone his words stand over an account told with
  sight and the read says why; that `--show` says the same in another clone, and of a run another clone made and
  corrected from this one while this one has a run live, whose own accounts stay as they were; that a piece of the
  same name in another run is not corrected; that the address `rigger status` gives is taken; that `account:<run>` of
  a run whose one piece serves corrects that piece, after such a reset too, and says that it cannot be told once the
  archive is gone; and that `--show` of a file the piece changed is as it was. It holds that these record nothing:
  blank words, an acceptance where none stands, an address of no run, of no piece, of a piece with no account, of a
  run that told no closing one and of one from before accounts, an act made in a run, a correction of an account made
  by `rigger emit`, by a person or by an agent, and a decision made by `rigger emit` that names one in `supersedes`,
  by an agent and by the owner, with that run live in his clone and with none, each of the owner's answered with the
  `rigger correct` command. A test beside `graph_answer` holds that the tool's `show` of an address answers what the
  command prints. Tables beside the domain's functions hold the shape, which of two that raced stands and that neither
  comes back once it is accepted, that an account given the first of two corrections does not end the second, that a
  landing taken back leaves his words standing, that a closing account of a check-in with no reviewer counts once that
  is integrated and is told as not reviewed, and that his words are the same again whatever blank space lies between
  them. The tests that hold whole lines of `rigger status` (`told_of_pieces`, `told_of_the_run` and
  `tests/piece_meeting_periphery.rs:178`) gain the address, the writer and the time and no other change. The passage
  on corrections in `docs/architecture.md` (`:563`), `docs/handbook/tools-and-context.md` (`:101`) and the usage text
  of `src/main.rs` (`:426`) and `src/cli/correct.rs` say what the act takes, which is read in review.
- [ ] The Briefing gives a corrected account in the owner's words, with the writer's beneath (`brief`, `Landed`,
  `Closing`, `came`, `lasted`, `landedLine`, `accountLine`, `accountsBlock`, `closingBlock`). This criterion OWNS
  `crates/rigger-console/src/console/brief.rs`, `crates/rigger-servers/src/console/brief.html` and section 6.6 of
  `docs/architecture-addendum-mission-control.md`, which is read in review. Which correction stands is the first's.
  `the_brief_gives_a_corrected_account_in_the_owners_words` in `tests/console_brief_periphery.rs` holds, at the
  route's answer: each piece's entry and the closing one with its address, its writer and the time, and, corrected,
  with his words, their date, the record's id, whether the writer's was told before or since, with sight or without,
  and the writer's account whole; a landed piece's line with the first sentence of his words, said to be his, and
  without the mark that something was not done, which the writer said; an accepted one, and one that an account
  written with sight of his words replaced, as if never corrected; a confirmed one with his words, his date and which
  run and piece confirmed them; the headline's moment and the run's length unchanged by a correction and by an
  acceptance days later; the correction among the decisions taken as the operator's, as any of his is, with what
  replaced it; and the same with the run's mechanics moved to the archive.
  `a_corrected_account_is_drawn_as_the_owners` in `tests/console_brief_page_periphery.rs` holds the facts drawn of a
  piece and of a closing account, over the built dash after `rigger correct` was run, as
  `the_briefing_draws_the_built_dashs_brief_of_the_current_run` does. The expected answers of both files, which
  `told_account` and `told_closing` make, gain the address, the writer and the time and no other change.
- [ ] An agent of a run that is given a corrected account, or asked for it again, is given the owner's words with it
  (`run_plan_block`, `account_told`, `account_block`, `closing_block`, `landed_accounts`, `account_ask`,
  `CLOSING_ACCOUNT`, `REVIEW_CLOSING_ACCOUNT`, `reusable_approve`). This criterion OWNS what the prompts of the
  account's own run hold of it and when an approve is reused over a correction, in
  `crates/rigger-conductor/src/prompt_surface.rs`, `conductor.rs` and `conductor/review.rs`, the callers of those
  functions in the conductor's tests, and the two paragraphs of `docs/architecture.md` on a piece's and a run's
  account (`:409`, `:441`), which are read in review. `a_runs_agents_are_given_the_owners_words_over_an_account` in
  `tests/closing_account_periphery.rs` holds, through a real run: a piece landed and was corrected, and the check-in's
  writer and its reviewer are each given his words, as the owner's, and that piece's own beneath; a piece was
  corrected and then rejected, and the writer of its next attempt is given his words with the ask, its reviewers his
  words and the new account; that attempt is rejected too, and the writer of the third is given his words again; the
  piece lands with no attempt charged for the correction, and the check-in's writer and its reviewer are given the
  account that landed as the piece's own and his words as a correction that has ended; a piece was corrected while its
  writer was at work and landed by that attempt, and they are given his words, as the owner's, and the writer's
  account beneath; a closing account was corrected and its check-in sent back, the next writer is given his words, and
  its account is the run's once approved; the ask to say that his words were revised is made of the check-in's writer
  where a piece's account replaced them, of the writer of a closing account that was corrected, and of the writer of a
  run's one corrected piece where no check-in is declared, and the reviewers of each are told to look for it; the
  writer of each corrected account is asked to give his words again as its `summary` where they are right; neither ask
  is made where nothing was corrected; and after an acceptance the next prompt holds the writer's alone. A test beside
  `account_told` holds the same of the landed accounts, of a lane, and of a reviewer's open session in a meeting once
  its piece was corrected between two of its turns, and that the builder's open session is not given his words there,
  while one started on the meeting is. Rows added to
  `a_later_round_reuses_the_approve_of_an_unchanged_tree_and_fails_closed`
  (`crates/rigger-conductor/src/conductor/tests.rs:20358`) hold, for a piece and for a check-in, that an approve of an
  unchanged tree and an unchanged account is reused where none was corrected, and where one was corrected before those
  reviewers were asked, so that they had his words; and that the panel runs where it was corrected while they were at
  work and they were not given his words, and where it was corrected after the approve. A row for a meeting holds that
  it is reused where each reviewer was given his words at a later turn.

## Notes

- This lands after specs 249 and 250. Spec 250 changes the same emit guard, `src/cli/graph.rs`, the peers lists and
  `docs/architecture.md`, each at another place than this does. Spec 253 is built on this one.
- Spec 251 changes how the dash reads an opened run (`dash_read_opened_run`), which the first criterion's `--show`
  also reads. Neither waits for the other, and the later one takes the reader as it finds it.
- Specs 255 to 258 move code this names: 256 the emit guard (`check_emit`), 255 the reading of the archive. Each line
  cited stands at `ff2d6b9ea8` and is read again at the launch.

## Out

- Giving words to a piece or a run that told no account.
- A later run that confirms or revises an account of an earlier one: none is given another run's account or tells it.
- Correcting one part of an account alone, as what was not done. His words are the whole.
- The mark that something was not done on a corrected piece. Nothing reads his words for it.
- Telling the writer of a closing account that a piece was corrected after it was written. That piece says so itself.
- An account as an entry of a meeting's transcript or a line of the Feed. Each shows what was recorded at that moment,
  and the correction has its own line.
- A correction as a ruling on files for agents of other runs. None is given a change's account, and a correction of
  the part by spec 249 or a plain decision tells them what the owner wants known of a file.
- Correcting from the console's pages.
- Which agents were given a correction, and telling one already at work.
