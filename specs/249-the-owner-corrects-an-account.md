# 249: The owner corrects an account, and his words stand until a writer has seen them

## Goal

The accounts of spec 221 say what each part of the project is for, and agents alone can write them: the emit guard
refuses an account that no run's writer recorded (`read`, `crates/rigger-domain/src/run/accounts.rs:285`). An
owner who reads that a file is for something it is not for can only wait until a piece of work changes that file.
A decision he records beside it leaves the account as it was, so `rigger graph --show` and every writer's launch
go on giving the words he knows are wrong.

The owner says what a part is for, in his own words, at a terminal. That is the part's account until a later one
is written by a writer that was shown it, or until he accepts the account shown beside it. Until then agents are
given it as they are given a ruling. The request is `docs/design/console-intent.md`, "Plain-words accounts,
written as part of the work", from "The owner can correct any of them" to the end of "Accounts are part of the
project's memory". It is narrowed: of the accounts he can correct there, this spec covers those that say what a
part of the project is for, and not a piece's account of its own change nor a run's closing account. Out says why,
and names what else is left.

## What exists today

- An account of a part rides the `DecisionMade` its writer records: one entry of `files` or of `parts`, with the
  account that existed for the writer under `over`, which rigger records (`say_what_existed`, `say_of_parts`,
  `accounts.rs:495`, `:505`). The emit guard works out which that is (`check_emit`,
  `crates/rigger-graph/src/contextgraph/mod.rs:216`).
- A record whose `account` is `of` neither `piece` nor `run` is refused by the guard, and to any reader that meets
  one it is no account but a listed decision (`is_an_account`, `accounts.rs:659`; `is_listed`,
  `crates/rigger-domain/src/telling.rs:271`).
- What stands is the latest on the main line, worked out at each read from the log and git (`Accounts::told_of`,
  `crates/rigger-domain/src/run/part_accounts.rs:800`; `PartAccounts::of`, `part_accounts/parts.rs:592`). An
  account that replaced one its writer was not given says so (`Sight`, `part_accounts.rs:196`).
- One read answers which account exists for a writer, its own run's before the main line's (`existing`,
  `part_accounts.rs:311`; `PartAccounts::exists`, `parts.rs:672`). A launch gives a writer those of the files it
  starts from and of the parts they are in, and a refused hand-back those of each silent file (`files_ask`,
  `silent_block`, `crates/rigger-conductor/src/conductor/answers.rs:94`, `:148`). Reviewers are given the account
  beneath each `holds` and `no_longer` (`answered`, `part_accounts.rs:330`).
- A refused emit costs nothing where the host answers it within the session, which emits again. Where a host's
  records are read once the session has ended, the refusal is the spawn's error, and an implementer's attempt is
  charged with it, whatever was refused (`run_single_stage`, `crates/rigger-conductor/src/conductor.rs:6069`).
- A ruling reaches agents in two ways. A planner and a reviewer are given at launch the decisions whose `governs`
  names their files, from the graph's edges, and an implementer a pointer to the lists (`graph_context`,
  `crates/rigger-conductor/src/conductor/prompt_context.rs:526`; `write_capped_decisions`, `conductor.rs:11048`).
  Any agent can ask `rigger peers` and `rigger_peers`, which list it for those files (`about_labels`,
  `crates/rigger-domain/src/sidecar.rs:379`). It reads HISTORICAL once a later decision names it in `supersedes`
  (`Label`, `sidecar.rs:211`), and the graph then ends its edges
  (`crates/rigger-graph/src/contextgraph/sqlite.rs:3015`). The lists that mark it so share one read
  (`read_beside_live_runs`, `sidecar.rs:523`).
- A record with no agent in its stamps and not rigger's own is the operator's (`is_the_operators`,
  `crates/rigger-domain/src/questions.rs:1893`). A command that is the operator's alone is refused in a run
  (`inside_a_run`, `src/cli/relaunch.rs:581`).

## Design

**The promise.** The owner's correction is the part's account until something is recorded over it with sight of
it: an account that is on the main line, another correction, or his acceptance. Nothing else ends it: no later
commit, no landing, no account whose writer had not seen it, no end or reset of a run.

**The record** is a `DecisionMade` whose `account` is `of` a third kind, `correction`, with exactly one entry, in
`files` or in `parts`, of the shape a writer's has and saying `account`. No event type is added. One correction is
of one part, so each ends alone. With it rigger records what it records with a writer's entry, the members of a
group or concept and the account that existed on the main line, and two things more: the main line a run started
there would record (`recorded_run_base`) and the commit it was at. Its `summary` names the part and holds the
words, so that one line of a list tells it whole. It is no piece's account and no run's, so nothing that reads a
hand-back, a closing account or a run's answers takes it. The guard refuses one that an agent of a run records,
one of another shape and one of blank words. Its shape and refusals live with the other two kinds' in
`accounts.rs`.

**The acts.**

- `rigger correct <part> "<words>"` records a correction. `<part>` is what `rigger graph --show` takes: a path,
  the id of a group or a concept, or `.` for the system. A part with no account can be given one so. What that
  read has nothing to say of is refused.
- `rigger correct <part> --accept` records a decision whose `supersedes` names the correction that stands. That is
  the whole of an acceptance: what stands then is what would without the correction, and a correction that one
  replaced does not come back. Where none stands it is refused.

Each prints what `--show` then says of the part. Both are refused in a run. An orchestrator that passes on his
words runs the command. The guard refuses a decision by an agent of a run that names a correction in `supersedes`,
as the owner alone accepts.

**What stands** has one home, beside the order of accounts in `part_accounts.rs`, and every reader asks it. A file
keeps its correction under the names the main line gave it since the recorded commit. A group or a concept has one
by the rule of spec 221 on members, and one that fits no part is listed with the earlier accounts. Where git
cannot tell, the correction is of the path as recorded. Of two recorded at the same moment, neither over the
other, the later in the log stands.

**The read** gives the correction as the part's account: the owner's, when, the id of its record, and "not
reviewed" because the owner wrote it. Who confirmed or disputed it since is told as of any account, so a later run
that answers `holds` leaves the owner's words, name and date and adds which run. Beside it stands the account that
would stand without it, saying that it was written without sight of the correction or that it is the one he
corrected. A correction that ended is listed with the accounts replaced, with the owner's words, its date and how
it ended: the account that replaced it, the correction that did, or his acceptance. No count of changes is given
for a correction.

**With sight of it.** An account recorded without sight of the correction that stands does not outrank it, in its
own run either. So what exists for a writer is the last account of the part to have landed in its run that was
recorded over that correction, or over an account that was, and where there is none, the correction. Files and
parts share this (`Accounts::exists`). Where the account that exists for a writer is a correction, an answer about
that file or an account of that part carries the correction's id, under `correction`. An emit without it is
refused, and the refusal gives the owner's words and that id. An emit that names under `correction` anything but
the one that exists for its writer is refused too, whatever it answers, and is shown what does exist for that
writer; where nothing does, the refusal says that none is recorded, and the writer answers as for any such file.
So no writer records anything about a corrected part without having been given the correction, by what it was
started with, by `--show` or by that refusal, unless an account written with sight of it exists in its own run:
that account alone is then what it is given and answers for. rigger then records the correction as the account
that existed. From there the rules of spec 221 hold as they are: `holds` confirms it, `no_longer` disputes it,
`only` and `not_recorded` do not fit, and an account written over it is the run's own version once its piece
landed there, and replaces it once on the main line. One that is rejected or never lands leaves it standing.

A host that answers an emit within the session charges no attempt for these two refusals. Where the records are
read once the session has ended, one is charged only where what the session was started with, its prompt or its
resumed task, already told it what the refusal says. That alone is what a writer was shown, as rigger never
guesses what a session read. An id that was never a correction of that part is the writer's own mistake and is
charged, as the guard's other refusals are. A writer that is not charged is run again as after a hand-back that
left a file silent, on the tree it left, in its session or a new one, with what the refusal says in its prompt. A
speculation lane is not run again and loses, as spec 221 has it for a missing answer.

An account recorded before the correction, whenever it lands, was written without sight of it and waits beside it.
So does one recorded where the graph could not say which part it is of. A hand-back is not judged again for a
correction recorded after its answers were. An account waiting is no matter for anybody.

**The run says so.** Where the account of a part that now exists for the run was recorded over a correction,
directly or through another account of the run, rigger gives the run's check-in, and whoever reviews it, the part,
the owner's words and that account's beside the piece that wrote it in the run's plan (`run_plan_block`). Where
the owner has since corrected the part again or accepted, nothing is given. The check-in's writer says in the
closing account that the run revised the owner's words, one its own fixes wrote over included; its reviewers judge
that, and nothing is refused for want of it. In a run with no check-in the account of its one piece, where that
serves, says it.

**As a ruling.** A correction is listed by `rigger peers` and `rigger_peers` as a decision, for the file it is of,
or for the files its group or concept had when it was recorded; one of the system is listed where no file is asked
for, and every writer is given it at launch. A launch that is given the decisions governing its files is given
beside them the correction of each of those files, of each group and concept they are in and of the system, where
that correction is what exists for its run, as for a writer of it (`existing`, `PartAccounts::known`). So where
the run's own account was written over the correction the launch is not given it, while the lists, which answer
for every run, have it LIVE until that account is on the main line. A launch goes by the members a part has now,
and the lists by those it had when it was corrected. A correction carries no `governs`, and its files are read
from its entry: what stands is git's to tell, so an edge in the graph could not end when the correction does. One
that an account replaced reads HISTORICAL with that account's piece and run, by the one read of what stands. For
the lists, git is asked only where an account was recorded over a correction the list holds.

## Constraints

- No event type or config key is added. One command is.
- With no correction on record every read, ask, emit, launch and list answers as today and asks git nothing more.
- An older rigger on the same record reads a correction as a decision, and what its agents write is without sight.
- A correction recorded outside a run is the owner's.
- A test holds what is recorded and told, and takes a message from the product
  (`.rigger/instructions/tests-prove-behaviour.md`).
- Nothing assumes a host, a language, a store or an operating system. Hyphens, not em dashes. Both feature lanes
  green.

## Done when

Landing order: 1, 2, 3.

THE FIRST AND THE SECOND SPLIT AT what exists for a writer. Until the second lands, a writer is given, and its
answers are recorded over, what lies beneath a correction.

- [ ] The owner corrects what a part is for, or accepts the account beside his correction, and a read of the part
  says so (`accounts::refuse_emit`, `check_emit`, `Accounts`, `FileAccount`, `PartAccounts`, `what_for`,
  `SUBCOMMANDS`). This criterion OWNS the record's shape and what rigger records with it, its refusals, the
  command and the rule of what stands. What a writer is given and owes is the second's, and the peer lists and the
  launches given rulings are the third's. The command and the read land as one piece, because neither can be
  observed without the other. `the_owners_correction_stands_until_he_accepts_the_account_beside_it` in
  `tests/part_accounts_periphery.rs` holds, through the built binary: a file with an account on the main line
  reads the correction, the owner's, with the corrected account beside it; an account recorded before the
  correction and landed after it stands beside it, and after an acceptance is the account; a second correction
  replaces the first, and its acceptance does not bring the first back; `--show` lists the one accepted away and
  the one corrected again, each with the owner's words, its date and how it ended; a file with no account is given
  one; all this is the same after `rigger reset --runs`, in another clone of the record, and under the file's new
  path once the main line renamed it; a group by its id, a concept and `.` are corrected and accepted so, and the
  group keeps the correction once it has another number. It holds that these record nothing: an acceptance where
  no correction stands, a part that is none, blank words, a correction and an acceptance made in a run, and an
  agent's emit of a correction or of a decision that supersedes one. Tables beside the domain's functions hold the
  shape, two corrections neither of which is over the other, and git that cannot tell. `docs/architecture.md` and
  `docs/handbook/tools-and-context.md` say what the act does, which is read in review.
- [ ] A writer is shown the correction of a part before anything it says of that part is taken, unless its own run
  wrote over it, and the account it then writes replaces the correction once it is on the main line (`existing`,
  `answered`, `say_what_existed`, `say_of_parts`, `Existed`, `Changed::is_silent`, `Accounts::exists`,
  `PartAccounts::exists`, `run_single_stage`, `files_ask`, `silent_block`, `answers_block`, `run_plan_block`,
  `FILES_ASK`, `PARTS_ASK`, `AUTHOR_ACCOUNT`, `CLOSING_ACCOUNT`). This criterion OWNS what exists for a writer,
  the refusal of an emit that does not name the correction or names one that is gone, which of those refusals
  charge an attempt and the rerun after one that does not, how an account recorded over one ends it, and what the
  run's check-in is given of that. The record, the command and the rest of the read are the first's.
  `a_writer_answers_for_a_corrected_file_with_the_owners_words_in_front_of_it` in
  `tests/piece_account_periphery.rs` holds, through a real run: a writer that starts from a corrected file is
  given the owner's words at its launch; one that starts elsewhere and changes the file has its emit refused with
  those words and the id, and lands once it names it, with no attempt charged; on a host that reads records once
  the session has ended, the same writer is run again with those words and the id in its prompt, with no attempt
  charged; on that host a writer started with the correction that omits the id is charged, one that names a
  correction it was started with and that ended since is run again uncharged with what now exists, and one that
  names an id that was never a correction of that part is charged; the account written over the correction is the
  one a later piece of that run is given, while `--show` still gives the correction; once the run is on the main
  line `--show` gives that account and lists the correction as replaced; a reviewer is given the owner's words
  beside an account written over them; and the run's check-in and its reviewers are given that the piece replaced
  the correction, with both wordings, those of piece two where it rewrote piece one's account over the correction,
  and nothing of a correction that a piece confirmed or that the owner has since replaced or accepted away. Rows
  in `tests/part_accounts_periphery.rs` hold: `holds` leaves the owner's words, his and dated, and says which run
  confirmed them; `no_longer` disputes them; an account over the correction whose piece is rejected leaves it
  standing; where piece one of a run landed an account and the owner then corrects, piece two is given the
  correction and refused without its id, and so where piece one wrote over a first correction and he then records
  a second; an emit that names a correction is refused with what now exists for its writer where the owner
  accepted after that writer's launch, where another piece of the run wrote over it after, and where nothing is
  recorded any more; and a group and the system are held to the same as a file.
- [ ] A correction reaches later agents as a ruling does: `rigger peers` and `rigger_peers` list it for the files
  of its part and mark it HISTORICAL once it no longer stands, and a launch given the decisions governing its
  files is given the corrections of them and of the parts they are in that exist for its run (`Sidecar`,
  `about_labels`, `Label`, `read_beside_live_runs`, `tool_peers`, `cmd_peers`, `dash_read_memory`,
  `graph_context`, `assemble_prompt`, `existing`, `PartAccounts::known`). This criterion OWNS the lists and those
  launches. Which correction stands, and which exists for a run, is the first's rule and the second's, read and
  not worked out again. `a_correction_is_listed_as_a_ruling_until_it_is_replaced` in `tests/sidecar_periphery.rs`
  holds, on both surfaces of the list: a correction of a file reads LIVE for that file, with the owner's words,
  and is not listed for another; one of a group is listed for each file the group had; one of the system where no
  file is asked for; it stays LIVE while an account over it is pending, and reads HISTORICAL, naming the piece and
  the run, once that is on the main line; it reads HISTORICAL once accepted or corrected again; and a list that
  holds no correction asks git nothing. It holds too that a planner started from a corrected file, from a file in
  a corrected group, and where the system is corrected has the owner's words in its launch prompt, that they are
  gone once the correction no longer stands, that a reviewer of piece one is given them before that piece lands,
  that once its account over the correction has landed in the run a reviewer of piece two is not, while
  `rigger peers` still lists the correction LIVE and a planner of another run is given it, that where the owner then
  corrects again the next launch in that run is given his new words, and that with no correction on record the
  prompt is as today and git is asked nothing for it.

## Out

- An agent saying that an account was wrong all along, the recorded answer that it stands, and questions left on a
  part. That is a spec of its own, and a correction already answers a dispute by replacing the account.
- The record of which agents were given a correction, as of any account.
- How many changes reached a file since its correction. A correction brings no change that lands, and who
  confirmed it is told.
- Telling an agent already at work when a correction is recorded. It meets it at its next emit about that part.
- The console's pages: correcting there, and how a correction is drawn.
- Correcting a piece's account of its own change or a run's closing account. Later work never writes such an
  account again, so there is no later account to replace the correction and none beside it to accept. It is an
  item of its own, 221i on the work list.
- Withdrawing a lesson and marking a finding wrong.
