# 221: What a part is for is on record

## Goal

A person who asks what a file, a group of code, a concept or the whole system is for finds the
code's own comments and the records that name it. Nothing says in plain words what the part is for,
whether that is still true, or who checked it. Spec 218 put what each piece of work changed on
record, and nothing of the parts it changed.

Each part's account is written as part of the work that changes it, reviewed with it, and read with
one call. The console's Knowledge views need it. The wording follows `docs/design/console-intent.md`,
"Plain-words accounts, written as part of the work" and "What is my system?".

## What exists today

- A piece's account and a run's closing account are each a `DecisionMade` with an `account` key,
  recorded by the session that hands the work back (`PieceAccount`, `RunAccount`, `refuse_emit`,
  `crates/rigger-domain/src/run/accounts.rs:251`). Keys beside those it knows are admitted and ignored.
  A record whose `of` is neither `piece` nor `run` is no account to any reader, so it is listed to
  agents as a decision (`is_listed`, `crates/rigger-domain/src/telling.rs:171`).
- A hand-back counts the newest account its own session recorded and no other session's, those its
  builder records in the piece's meeting included (`newest_of`, `accounts.rs:284`). One with none is
  refused, and its writer runs again uncharged (`handover_miss`,
  `crates/rigger-conductor/src/conductor.rs:4293`); a speculation lane is not run again, it loses
  (`conductor.rs:6619`). That check knows no changed files, and a resumed run makes it again on
  hand-backs taken long before.
- A panel may be a meeting (spec 234). Its builder changes code in a turn that owes no hand-over line,
  so `handover_miss` never sees it, and is told to record its account again only where a change makes
  that untrue (`ROOM_ANSWERS`, `crates/rigger-domain/src/prompt_surface.rs:228`). What the turn leaves
  is committed and gated before anybody is asked, and a red gate goes back to the builder alone
  (`take_in`, `Unmended`, `crates/rigger-conductor/src/conductor/review.rs:102`).
- The writer is asked by `AUTHOR_ACCOUNT` or `CLOSING_ACCOUNT`, and reviewers are given
  `REVIEW_ACCOUNT` or `REVIEW_CLOSING_ACCOUNT` (`crates/rigger-conductor/src/prompt_surface.rs:152`,
  `:170`, `:499`, `:511`). One function renders that for a panel and for every seat and the decider
  of a meeting (`account_told`, `review.rs:679`), and a meeting gives it again once it reads
  otherwise (`changed_since_asked`, `review.rs:164`).
- Who checked an account is worked out for a closing account and a one-piece run alone: the
  adjudicator, or the reviewers of a meeting that settled (`checked`, `accounts.rs:477`).
- A landing names its run, its base and the commit the base was at when the work was found, not the
  commit that brought it (`Landed`, `crates/rigger-domain/src/run/landing.rs:54`). `landed_since`
  (`crates/rigger-worktree-git/src/worktree.rs:5456`) finds that commit for a squash and answers only
  that the work is there. `rigger watch` alone records a landing; `rigger status` asks git where none
  is on record (`landing::of`).
- The graph knows a file by its path and keeps nothing across a rename. It holds no node for a file
  it cannot read into. Groups and concepts are worked out anew from the tree at every advance and
  numbered in order (`crates/rigger-domain/src/community.rs:22`), and a group's name is the bare name
  of one of its members. Of this project's 685 groups, 15 days later 14 had kept their number, 479
  were still found by their name, and 72 had a name that several groups bore.
- `rigger graph --show` and the `rigger_graph` tool's `show` answer one part, and read the log for a
  record the graph no longer holds (`Sidecar::logged_site`). `rigger reset --runs` drops an ended
  run's decisions from the graph and keeps them on the log. It seals the run's mechanics in the
  archive beside a local log (spec 237), its plan among them, without which nothing tells that the
  run is done (`DONE_TYPES`, `landing.rs:38`). `joined_with_archive` (`src/cli/mod.rs:2898`) reads
  both.

## Constraints

**The record.** No event type is added, and no record of a new kind. What a writer says of the parts
rides the account it already owes, a piece's or the check-in's closing one, under two more keys:

- `files`: one answer for each file, its `path` with exactly one of
  - `account`: what the file is for, in plain words;
  - `holds`: the change does not make the account that exists untrue;
  - `no_longer`: which part of that account no longer holds, and why;
  - `only`: what the writer knows of a file that was there before the work and has no account;
  - `not_recorded`: that it leaves such a file without one;
  - `generated`: nobody writes this file, in the file's own words that say so.
- `parts`: an account of a group, of a concept or of the system, where the work changes what that
  part is for. A group or concept is named by a `member`, a file, definition or document that the
  graph holds in it, never by its number or its name.

One record holds them all, so they stand or fall together, and the newest hand-back's are the
piece's, as its account is, or those its builder recorded since in the piece's meeting. An earlier
attempt's, a lost lane's and those of a session that died before handing back are none. An older
rigger reads the same record as the account it knows. The emit guard refuses a malformed answer and
two for one path, saying why.

**What is asked.** A writer answers for every file its work leaves changed against what it was given,
renamed ones under their new path, but a deleted file, a test and a file already answered
`generated`. A test is what the graph reads as test code in the piece's own tree, a test module that
product code declares included (`Resolver::is_test_file`). An account exists for a file when one
stands on the main line, or a piece of the same run that has landed on the run's branch wrote one; a
renamed file has its old path's. `holds` and `no_longer` answer only where one exists, `only` and
`not_recorded` only where none does and the file was there before the work. An `only` counts as an
account that exists. An answer that does not fit is silence.

**The refusal.** Only silence about a file refuses a hand-back, through the refusal a missing
account has, and it names each such file and whether an account exists. It is judged once, when the
writer hands its work back: a resumed run never asks it again of a hand-back already taken. A
speculation lane that hands back without an answer loses, as one without an account does, and where
every lane of a piece loses the piece lands nothing and is handed to the operator. Where a lane of
such a piece lost for a missing answer, the reason on the escalation says so and names the files left
unanswered, beside what the other lanes lost for, and calls that loss neither a crash nor one to
infrastructure. A session
launched before it was asked owes nothing, in its piece's meeting too, nor does a writer with no
tree of its own. A missing or stale account of a group, a concept or the system is a reviewer's
finding and refuses nothing.

**In a meeting** silence is judged at the end of each turn of the builder's that changed the tree,
once its work is committed and before its gates run. The turn owes an answer for each file it changed
that would owe one at a hand-back and that the newest account of its piece, or of its own lane, does
not answer. The builder alone is then asked, in its open session, as it is of a red gate: the files
are named, it is one of the builder's asks, no reviewer is asked and no gate runs until it has
answered, and where it has no ask left the attempt fails as it does on a red gate. It answers by
recording the account again, whole. A file already answered owes nothing more: whether that answer is
still true is for the builder to mend and its reviewers to raise. So a turn that changes only tests
or files already answered is asked nothing. A turn taken in is not judged again.

**Review** is given the answers with the change, and beside each `holds` and `no_longer` the words
of the account it answers, since neither can be judged without them. It is given so to a panel, to
every seat of a meeting and to its decider, and again in a meeting once the answers change. An
approve is reused only when the answers say what the approved ones said.

**What stands.** An account stands once its piece has landed in its run and the run's work is on the
main line, as `landing::of` tells it, whether rigger found it or it was recorded by hand. The last to
land stands, and within a run that of the last piece to land, since an account told again in a
meeting repeats older answers. Until then it is pending, named with its run, and a
run that never lands leaves it so: nothing on record says that a run was given up. An answer concerns
the account that stood, in its run or on the main line, when it was recorded. One given before
the present account had landed neither confirms nor disputes it, and an account written before the
one it replaced had landed says that it was written without sight of it. A dispute stands from its
landing until a later account lands.

**One read** in the domain answers a part from the log, whether or not the graph holds a node for it
and whether or not its run was archived: the account that stands, whether it is whole, `only` or
`generated`, who wrote it, in which run and when, who else reviewed it, the reviewers of a meeting
that settled included, or that nobody did, the dispute standing on it, what is pending and the
accounts it replaced; or "not recorded". The terminal reads it there, and the console is to.
Accounts are decisions, which are never sealed, so the log alone holds them. Only for an ended run
with no landing on record is the archive read too, for whether the run is done, and no block of
agents' starts is opened for it. Where the archive cannot be read, that run's accounts are pending
and the answer says why. What git and the archive show is the caller's to ask, as for a landing, and
the command that serves the `rigger_graph` tool hands it both. Nothing reads the decisions of the
whole log for this but a call that asks about a part, a hand-back, a builder's turn that changed the
tree, and the review that is given the answers.

**From before.** In a project with no accounts every part reads "not recorded", and setting rigger up
describes nothing. A run from before this work has no answers, and its changes count as changes
nobody answered for. Work landed by hand is refused nothing and counts the same.

Nothing assumes a language, a host, a store or an operating system. Exact words and the mechanism are
the builder's.

## Done when

The first lands first. The second and third can be built side by side on it. The last lands after the
second. No test reads the words of a prompt, and one that expects a message takes it from the
product.

- [ ] One read tells what a file is for (`PieceAccount`, `RunAccount`, `refuse_emit`, `checked`,
  `landing::of`, `joined_with_archive`, `cmd_graph_show`, `tool_graph`). It owns the `files` key's
  shape, its refusals at emit and what stands; who is asked for it is the second's.
  - `rigger graph --show <path>` and the `show` of `rigger_graph` say the same: the account with its
    writer, run, time and reviewer; one pending with its run; a dispute with the part it names; one
    that knows only part; `generated`; and "not recorded". So for a path the graph holds no node of.
  - A piece rejected and attempted again reads by its last hand-back alone, and one whose builder told
    its account again in its meeting by that. Two pieces of one run that both wrote read by the later
    to land, though the other told its account again after it. An account a run never landed stays
    pending beside the one that stands.
  - After `rigger reset --runs` has sealed the run the answers are the same, those of a run whose
    landing git alone shows included. With the archive damaged, that run's accounts are pending, with
    the reason, and every other answer is as it was.
  - A `holds` recorded before another run's account had landed does not count for that account, and an
    account written so says it. A workflow with no review reads "not reviewed", and a meeting that
    settled names its reviewers.
  - Proved by `tests/part_accounts_periphery.rs` and by tests beside the read in the domain.
- [ ] A writer that hands back a changed file with no answer is refused, and its reviewers read the
  answers (`handover_miss`, `Missing`, `take_in`, `Unmended`, `account_told`, `AUTHOR_ACCOUNT`,
  `CLOSING_ACCOUNT`, `ROOM_ANSWERS`, `REVIEW_ACCOUNT`, `REVIEW_CLOSING_ACCOUNT`, `account_block`,
  `closing_block`). It owns the asking and the refusal, at a hand-back and in a meeting.
  - Through a real run: a piece that changed four files and answered three is not taken, is told which
    is missing, and is taken once it answers. So for a check-in's fixes. A speculation lane that
    does so loses, and another lane lands.
  - Every lane of a piece loses, one for a missing answer (`LostLanes`, `META_ESCALATION_REASON`): the
    escalation the operator reads names the files it left unanswered, and does not say that every lane
    crashed or was lost to infrastructure. So where a relaunch meets that lane again.
  - In a meeting the builder changes a file its account does not answer and one it does: it is asked
    for the first alone, before any gate runs or any reviewer is asked, and once it answers the gates
    run, every reviewer is given the new answers and the piece lands with no attempt charged. Where it
    never answers, the attempt fails naming the file. A turn that changes a test alone is asked
    nothing. So for a lane's own meeting.
  - Not asked: a test, a test module beside the code it tests, a deleted file and one that
    already reads `generated`. Refused: a `holds` with no account, an `only` over one, and an `only`
    for a file the piece created. A renamed file's `holds` answers its old path's account.
  - A run killed after the hand-back was taken, after a turn was taken in, and after the piece
    landed, resumes and asks nothing again. One killed after the answers and before the hand-back
    asks the new session for its own.
  - A reviewer of a panel, each seat of a meeting and the decider are given each answer, and with a
    `holds` the account it confirms.
  - `docs/architecture.md` and `docs/handbook/authoring-agents.md` say what a writer owes, which is
    read in review.
  - Proved by `piece_account_periphery`, `closing_account_periphery`, `piece_meeting_periphery` and the
    conductor's own tests.
- [ ] A file's account follows it along the main line, and says how many changes reached the file
  since it landed with an answer and how many with none (`landed_since`, `Landed`, `record_landing`,
  `landing::entry`). It owns what git is asked; the first's read shows it.
  - A landing also names the commit of the base that brought the work, for a squash, a merge and a
    fast-forward, and the last of them where a run's pieces came by several. One recorded by hand or
    by an older rigger names none.
  - Three commits change a file after its account landed: a run that answered `holds`, one made by
    hand, and a run from before this work. It reads one with an answer and two with none. An account
    that lands again starts the count again.
  - A file renamed by a run and one renamed by hand keep their account under the new path. A deleted
    file's is still read at its path, which says the file is gone.
  - Where the landing names no commit, or this clone lacks it, the count reads "cannot tell" and the
    account is still given.
  - Proved by `run_landing_periphery` and by tests beside `landed_since`.
- [ ] A group, a concept and the system have an account (`Part`, `community_label`, `ConceptRef`,
  `cmd_graph_show`, `tool_graph`, `AUTHOR_ACCOUNT`, `CLOSING_ACCOUNT`, `REVIEW_ACCOUNT`). It owns the
  `parts` key whole: its shape, its asking and its reading.
  - A piece that wrote one for the group of a file it changed is read by the group's id, by the same
    rules of landing, review and replacement as a file's. `show` of a file names the group and
    the concepts it is in, and `show .` reads the system's.
  - After code moves and every group has another number, the group that holds the member has the
    account. The rest of a group that split reads "not recorded". Once the member is gone no group
    has the account, which is still read by its record's id.
  - It says how many of the files in the part have changed on the main line since it landed, of how
    many, those whose own accounts were confirmed included.
  - A piece that writes none is not refused, and its reviewers are told to look for one that is owed,
    which is read in review.
  - Proved by `tests/part_accounts_periphery.rs`.

## Out

- The owner's corrections, and the owner's acceptance of an account.
- An agent saying that an account of a part its work does not change was wrong all along, a recorded
  answer that a disputed account stands, and questions left unanswered on a part.
- Handing an agent the accounts of the parts it will change at its launch, and the record of which
  agent was given which. Until then a writer looks an account up with `show`.
- Writing one account out of two that two runs wrote. The later stands and says what it did not see.
- Where the account of a group or concept that split, merged or went leads from its successors.
- Describing a project that has no accounts, which is a goal like any other.
- How much of a project is described, marking a file as written by nobody, and any page or route of
  the console: its own specs, over this read.
