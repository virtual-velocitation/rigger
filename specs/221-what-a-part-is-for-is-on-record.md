# 221: What a part is for is on record

## Goal

A person who asks what a file, a group of code, a concept or the whole system is for finds the
code's own comments and the records that name it. Nothing says in plain words what the part is for,
whether that is still true, or who checked it. Spec 218 put what each piece of work changed on
record, and nothing of the parts it changed.

Each part's account is written as part of the work that changes it, reviewed with it, and read with
one call. The console's Knowledge views need it. The wording follows
`docs/design/console-intent.md`, "Plain-words accounts, written as part of the work" and "What is my
system?".

This delivers that request in part. It builds the accounts, their asking, their review and their
reading at a terminal and by an agent. It does not build what a person or a later agent says back to
an account, one account made out of two at a merge, the record of which agent was given which
account, the owner's own words at a run's start and the closing account checked against them, the
notice before a project's first run, a lookup by an account's words, or the console's pages. Out
names each.

## What exists today

- A piece's account and a run's closing account are each a `DecisionMade` with an `account` key,
  recorded by the session that hands the work back (`PieceAccount`, `RunAccount`, `refuse_emit`,
  `crates/rigger-domain/src/run/accounts.rs:251`). Keys beside those it knows are admitted and
  ignored. A record whose `of` is neither `piece` nor `run` is no account to any reader, so it is
  listed to agents as a decision (`is_listed`, `crates/rigger-domain/src/telling.rs:171`).
- A hand-back counts the newest account its own session recorded and no other session's, those its
  builder records in the piece's meeting included (`newest_of`, `accounts.rs:284`). One with none is
  refused, and its writer runs again uncharged (`handover_miss`,
  `crates/rigger-conductor/src/conductor.rs:4293`); a speculation lane is not run again, it loses
  (`conductor.rs:6619`). That check knows no changed files, and a resumed run makes it again on
  hand-backs taken long before.
- A panel may be a meeting (spec 234). Its builder changes code in a turn that owes no hand-over
  line, so `handover_miss` never sees it, and is told to record its account again only where a
  change makes that untrue (`ROOM_ANSWERS`, `crates/rigger-domain/src/prompt_surface.rs:228`). What
  the turn leaves is committed and gated before anybody is asked, and a red gate goes back to the
  builder alone (`take_in`, `Unmended`, `crates/rigger-conductor/src/conductor/review.rs:102`).
- The writer is asked by `AUTHOR_ACCOUNT` or `CLOSING_ACCOUNT`, and reviewers are given
  `REVIEW_ACCOUNT` or `REVIEW_CLOSING_ACCOUNT` (`crates/rigger-conductor/src/prompt_surface.rs:152`,
  `:170`, `:499`, `:511`). One function renders that for a panel and for every seat and the decider
  of a meeting (`account_told`, `review.rs:679`), and a meeting gives it again once it reads
  otherwise (`changed_since_asked`, `review.rs:164`).
- Who checked an account is worked out for a closing account and a one-piece run alone: the
  adjudicator, or the reviewers of a meeting that settled (`checked`, `accounts.rs:477`). It tells
  one the adjudicator sent back (`RefusedBy`) by that agent's request, which `rigger reset --runs`
  seals; the agent's result stays on the log.
- A landing names its run, its base and the commit the base was at when the work was found, not the
  commit that brought it (`Landed`, `crates/rigger-domain/src/run/landing.rs:54`). `landed_since`
  (`crates/rigger-worktree-git/src/worktree.rs:5456`) finds that commit for a squash and answers
  only that the work is there; for a merge or a fast-forward it looks for none. `rigger watch` alone
  records a landing, when it finds one and in the order the runs started. Where none is on record
  `landing::of` has git asked, and of a run that is done alone, so a run merged by hand with a piece
  handed back never reads as landed.
- A piece lands on its run's branch with every commit it made. Its `UnitIntegrated` names the last
  (`landed_commits`, `crates/rigger-conductor/src/conductor.rs:11177`), and the record of the
  landing names where the run's branch stood before it (`pre_merge`, `record_landed`,
  `conductor.rs:8784`). The reset leaves both on the log.
- The graph knows a file by its path and keeps nothing across a rename. It holds no node for a file
  it cannot read into. Groups and concepts are worked out anew from the tree at every advance and
  numbered in order (`crates/rigger-domain/src/community.rs:22`), and a group's name is the bare
  name of one of its members. One landed run apart, of this project's 857 groups 753 had a later
  group of exactly the same members, 803 one that shared at least four fifths both ways, and 17 were
  split with no part holding four fifths. Sixteen days apart, of 685, those were 365, 486 and 75.
- `rigger graph --show` and the `rigger_graph` tool's `show` answer one part, and read the log for a
  record the graph no longer holds (`Sidecar::logged_site`). `rigger reset --runs` drops an ended
  run's decisions from the graph and keeps them on the log. An id is no address of one account:
  every piece of one name records its own as `account-<piece>`, and a show reads the latest.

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
  part is for. An entry says which of the three it is of, and for the first two names one `member`,
  a file, definition or document in it, never its number or its name.

One record holds them all, so they stand or fall together, and the newest hand-back's are the
piece's, as its account is, or those its builder recorded since in the piece's meeting. An earlier
attempt's, a lost lane's and those of a session that died before handing back are none. An older
rigger reads the same record as the account it knows. The emit guard refuses a malformed answer and
two for one path, saying why. With each answer rigger records which account of the part existed for
its writer, by its run and piece, or that none did, so what was answered is never worked out from
times.

**An emit that carries `files` or `parts`** is handed what git and the graph show, as the command
that serves `rigger_graph` is, and every other emit reads nothing more than today. Where it cannot
tell which account exists, since git fails or two accounts have no order, the answer is recorded as
"could not be told", which is not "none": such a `holds` or `no_longer` neither confirms nor
disputes, and its run's change counts as "cannot tell". The emit takes it all the same; where the
read then gives two accounts, the hand-back refuses a `holds` or a `no_longer`, as below. Where the
members of a part cannot be read the entry is recorded so and not refused.

**What is asked.** The newest account of a piece answers for every file the piece leaves changed
from where its branch began, renamed ones under their new path, but a deleted file, a test and a
file already answered `generated`. That holds at a hand-back and after each turn of the builder's in
a meeting alike, whichever session or attempt changed the file. A check-in's branch began at its
run's branch, so it answers for its own fixes and not for the run. A test is what the graph reads as
test code in the piece's own tree, a test module that product code declares included
(`Resolver::is_test_file`). The account that exists for a writer is its own run's version: that of
the last piece of the run to have landed one on the run's branch, else the one that stands on the
main line; a renamed file has its old path's. It is the one rigger records with the answer, gives
with the ask and the refusal, and shows the reviewers. `holds` and `no_longer` answer only where one
exists, `only` and `not_recorded` only where none does and the file was there before the work. An
`only` counts as an account that exists. Where the read gives two accounts and cannot tell which
stands, none is there to confirm: a `holds` or a `no_longer` is refused, saying so, and the writer
writes the file's account with both in front of it. An answer that does not fit is silence.

**The words a writer confirms.** The ask at a piece's launch carries the account, with any dispute
standing on it, of each file the piece is grounded on that has one, and the accounts of the group and
of each concept these files are in and of the system. Only a file's account can be disputed here:
one of a group, a concept or the system is written again, or its want is a reviewer's finding. The
refusal carries a file's account and dispute for each silent file that has one.

**The refusal.** Only silence about a file refuses a hand-back, through the refusal a missing
account has, and it names each such file and whether an account exists. Where an earlier attempt of
the piece answered for the file, it says that a rejected attempt's answers do not count. A hand-back
taken is not judged again: a resumed run asks nothing of it. A speculation lane that hands back
without an answer loses, as one without an account does, and where every lane of a piece loses the
piece lands nothing and is handed to the operator. Where a lane of such a piece lost for a missing
answer, the reason on the escalation says so and names the files left unanswered, beside what the
other lanes lost for, and calls that loss neither a crash nor one to infrastructure. A session
launched before it was asked owes nothing, in its piece's meeting too, nor does a writer with no
tree of its own. A missing or stale account of a group, a concept or the system is a reviewer's
finding and refuses nothing.

**In a meeting** the same is judged after each turn of the builder's, once its work is committed and
before that commit is marked as taken in, so before its gates. Silence stands until it is answered:
a turn that records nothing meets the same ask, so does a driver started again between the ask and
the answer, and an account told again without an earlier answer is silent on that file. The builder
alone is asked, in its open session, as it is of a red gate: it is one of the builder's asks, no
reviewer is asked and no gate runs until it has answered, and where it has no ask left the attempt
fails as it does on a red gate. It answers by recording the account again, whole. Whether an answer
given is still true is for the builder to mend and its reviewers to raise. A turn that leaves only
tests or answered files changed is asked nothing. A file that only the test author or a gate changed
after the hand-back is asked for at the builder's next turn; where the builder takes none, the run's
change to it counts as one with no answer.

**Review** is given the answers with the change, and beside each `holds` and `no_longer` the words
of the account it answers, since neither can be judged without them. It is given the accounts of the
group, the concepts and the system too, of the files the piece changed. It is given so to a panel,
to every seat of a meeting and to its decider, and again in a meeting once the answers change. An
approve is reused only when the answers say what the approved ones said.

**What stands** follows the main line and not when rigger found a landing. An account stands once
its own piece has landed in its run and that work is on the main line, whether or not the run is
done, as git shows it or a landing recorded by hand says. A piece taken back in its run has not
landed. Nor has one handed back whose own branch a person merged: its account stays pending, and its
change is work landed by hand that nobody looked at.

- **Its place** is the commit of the main line that brought the piece's work. One squash of a whole
  run answers for all its pieces. Where git does not show an earlier piece because a later one of
  its run rewrote its lines, the commit that brought the later one answers for it.
- **A landing records** that commit for each piece when rigger records it. Where it names none,
  recorded by hand or by an older rigger, or none is on record, the read asks git, as it does for a
  landing.
- **Later** means later on the main line: one place holds the other in its history. Of two pieces
  one commit brought, the later is the one that landed later in their run, or, of two runs, the one
  whose work holds the other's.
- **The latest stands.** Where the order of two accounts of one part cannot be told, the read says
  that it cannot tell which is later and gives both, naming neither as standing.

Until an account stands it is pending, named with its run, and where its reviewers sent its piece
back it says that it was refused and by whom. A run that never lands leaves it so: nothing on record
says that a run was given up. An answer concerns the account recorded with it. Once another stands
it neither confirms nor disputes, and an account written over another than the one it replaced says
that it was written without sight of that one. A dispute stands from its own place on the main line
until a later account stands.

**Whose account it is.** With a `parts` entry of a group or concept rigger records the members of
that part as the writer's graph held them. The graph puts each of its nodes in one group and one
concept at most, and those are a part's members. A named member in no single part of that kind is
refused at emit, which says to name one that is. For that alone a file of code counts as in every
concept that cites it or a line of it; a document, a comment or a definition is in the one that
holds it, and a concept is built around the documents and comments it holds.

- The account is a part's own while at least four fifths of its recorded members that still exist
  are in that part, and they are at least four fifths of the part's members. So at most one part
  matches. A renamed file's members count under the new path.
- An entry whose members could not be read matches no part. It is listed as an earlier account for
  the part that holds its named member, saying that its members could not be read.
- A part that no account matches reads "not recorded", and lists each earlier account any of whose
  recorded members it holds, as that of a part that no longer exists. So do both halves of a split,
  and two groups that merged, unless one still meets the share. Each is read with the same call, by
  an address the list gives.
- The read says how many members the account was written for, how many of them are still in the
  part, and how many others are.

**One read** in the domain answers a part from the log: the account that stands, whether it is
whole, `only` or `generated`, who wrote it, in which run and when, who else reviewed it, the
reviewers of a meeting that settled included, the dispute standing on it, what is pending and the
accounts it replaced; or "not recorded". Of one nobody else reviewed it says "not reviewed" and why:
its workflow declared no review, or its run ended before the review. None is written outside a run,
since the guard refuses one. The terminal reads it there, and the console is to.

The log is the one home of an account, and nothing is attached to a part in the graph, though the
request asks for that. The graph drops an ended run's decisions, holds no node for a file it cannot
read into and keeps nothing across a rename, and a second home could disagree with the first. The
reader still has one call, whether or not the graph holds a node for the part. What git shows is the
caller's to ask, as for a landing, and the command that serves the `rigger_graph` tool hands it
over. Nothing reads the decisions of the whole log for this but a call that asks about a part, a
launch, an emit that carries `files` or `parts`, a hand-back, a builder's turn and the review that
is given the answers.

**The count** of changes to a file since its account landed is of runs, not of commits. One change
is one other run, however many of its commits reached the file, or one commit of no run on record. A
commit is a run's when one of its pieces brought it onto the run's branch, its last and every one
before it back to where that branch stood, or when a landing names it. A run's change counts as one
with an answer only where the answer counted for the account that stands; a `holds` given without
sight of that account counts with none. A later run that answered and whose place on the main line
cannot be told counts as "cannot tell" and never with none. It and the commits of no run that may be
its are together one change that cannot be told.

**From before.** In a project with no accounts every part reads "not recorded", and setting rigger
up describes nothing. A run from before this work has no answers, and its changes count as changes
nobody answered for. Work landed by hand is refused nothing and counts the same.

Nothing assumes a language, a host, a store or an operating system. Exact words and the mechanism
are the builder's.

## Done when

The first lands first. The second and third can be built side by side on it. The fourth lands after
the third, whose renames and places it reads, and after the second, whose asks it adds to. No test
reads the words of a prompt, and one that expects a message takes it from the product.

- [ ] One read tells what a file is for (`PieceAccount`, `RunAccount`, `refuse_emit`, `checked`,
  `Landed`, `record_landing`, `landed_since`, `landed_commits`, `cmd_graph_show`, `tool_graph`). It
  owns the `files` key's shape, its refusals at emit and what an emit that carries it records,
  finding the commit that brought each piece's work, putting those on the landing, and what stands
  by their order; who is asked is the second's.
  - `rigger graph --show <path>` and the `show` of `rigger_graph` say the same: the account with its
    writer, run, time and reviewer; one pending with its run; a dispute with the part it names; one
    that knows only part; `generated`; and "not recorded". So for a path the graph holds no node of.
  - A piece rejected and attempted again reads by its last hand-back alone, and one whose builder
    told its account again in its meeting by that. Two pieces of one run that both wrote read by the
    later to land, though the other told its account again after it. An account a run never landed
    stays pending beside the one that stands. After `rigger reset --runs` the answers are the same.
  - Two runs wrote one file's account and reached the main line in either order, whichever started
    first, and one look finds both: the later on the main line stands. So where no watch ran and git
    alone shows both. Two that neither git nor a landing can order are both given, and neither
    stands.
  - A landing that rigger records names the commit that brought each piece, for a squash of the run,
    a squash a piece, a merge and a fast-forward, and for a piece whose lines a later one rewrote.
  - Three pieces landed in a run, the fourth was handed back, and the branch was merged by hand: the
    three accounts stand, and the fourth's is pending, as it is where its own branch was merged too.
    One its reviewers sent back says that it was refused and by whom, after `rigger reset --runs` as
    before.
  - A piece landed in its run and was taken back there, and the run reached the main line: its
    account does not stand.
  - Two pieces of one run, a file with an account on the main line, and the first wrote it anew. The
    second's `holds` confirms the first's account, its `no_longer` disputes that one, and its own
    account replaces it and does not say that it was written without sight of it.
  - An answer emitted while git fails, or while two accounts have no order, is taken and recorded as
    "could not be told", and its `holds` neither confirms nor disputes. An emit that carries no
    answers reads no decision of another run for this.
  - A `holds` recorded after the account it is of reached the main line and before rigger found that
    landing counts for it. One given while another account stood does not, and an account written so
    says it. A meeting that settled names its reviewers. An account reads "not reviewed" with its
    reason where the workflow declares no review, and where the run ended before the review.
  - Proved by `tests/part_accounts_periphery.rs`, `run_landing_periphery` and tests beside the read
    in the domain and beside `landed_since`.
- [ ] A writer that hands back a changed file with no answer is refused, and its reviewers read the
  answers (`handover_miss`, `Missing`, `changed_since_base`, `take_in`, `Unmended`, `account_ask`,
  `account_told`, `AUTHOR_ACCOUNT`, `CLOSING_ACCOUNT`, `ROOM_ANSWERS`, `REVIEW_ACCOUNT`,
  `REVIEW_CLOSING_ACCOUNT`, `account_block`, `closing_block`). It owns the asking and the refusal,
  at a hand-back and in a meeting.
  - Through a real run: a piece that changed four files and answered three is not taken, is told
    which is missing, and is taken once it answers. So for a check-in, which answers for its own
    fixes and for no file of the pieces. A speculation lane that does so loses, and another lane
    lands.
  - A first attempt changed and answered two files and was rejected. The second changes and answers
    one: it is refused, naming the other and saying that the first's answers do not count, and is
    taken once it answers. Its `holds` for a file whose only account the first attempt wrote is
    refused.
  - Every lane of a piece loses, one for a missing answer (`LostLanes`, `META_ESCALATION_REASON`):
    the escalation the operator reads names the files it left unanswered, and does not say that
    every lane crashed or was lost to infrastructure. So where a relaunch meets that lane again.
  - In a meeting the builder changes a file its account does not answer and one it does: it is asked
    for the first alone, before any gate runs or any reviewer is asked, and once it answers the
    gates run, every reviewer is given the new answers and the piece lands with no attempt charged.
    Where it replies and records nothing it is asked the same again, and where it never answers the
    attempt fails naming the file. An account told again without an earlier answer is asked for that
    file. A turn that changes a test alone is asked nothing. So for a lane's own meeting.
  - Not asked: a test, a test module beside the code it tests, a deleted file and one that already
    reads `generated`. Refused: a `holds` with no account, an `only` over one, an `only` for a
    file the piece created, and a `holds` where two accounts are given and neither stands. A renamed
    file's `holds` answers its old path's account.
  - A run killed after the hand-back was taken, after a turn was taken in, and after the piece
    landed, resumes and asks nothing again. One killed after the answers and before the hand-back
    asks the new session for its own, and one killed between an ask in a meeting and its answer asks
    it again.
  - A piece grounded on a file with a disputed account is given the account and the dispute at its
    launch, and a refusal gives those of a silent file it was not grounded on.
  - A reviewer of a panel, each seat of a meeting and the decider are given each answer, and with a
    `holds` the account it confirms.
  - `docs/architecture.md` and `docs/handbook/authoring-agents.md` say what a writer owes, which is
    read in review.
  - Proved by `piece_account_periphery`, `closing_account_periphery`, `piece_meeting_periphery` and
    the conductor's own tests.
- [ ] A file's account follows it along the main line, and says how many changes reached the file
  since it landed with an answer, how many with none and how many it cannot tell (`landed_commits`,
  `Landed`, `diff_files`). It owns the count and the renames; the places on the main line are the
  first's.
  - After its account landed a file was changed by a run that answered `holds`, one piece of which
    made three commits to it, by one commit made by hand, and by a run from before this work. It
    reads one with an answer and two with none, for a fast-forward, a merge and a squash. So after
    `rigger reset --runs`. An account that lands again starts the count again.
  - A later run whose `holds` was given for an account that no longer stands counts with none. One
    that answered and whose place cannot be told, beside one commit of no run that may be its, reads
    one change that cannot be told and none with none. A run whose answer was recorded as "could not
    be told" counts there too.
  - A piece was handed back and its own branch merged by hand: its change to a file counts with
    none.
  - A file renamed by a run and one renamed by hand keep their account under the new path. A deleted
    file's is still read at its path, which says the file is gone.
  - Where the account's own place cannot be told, or this clone lacks that commit, the count reads
    "cannot tell" and the account is still given.
  - Proved by `tests/part_accounts_periphery.rs` and by tests beside the count.
- [ ] A group, a concept and the system have an account (`Part`, `community_label`, `ConceptRef`,
  `cmd_graph_show`, `tool_graph`, `AUTHOR_ACCOUNT`, `CLOSING_ACCOUNT`, `REVIEW_ACCOUNT`). It owns
  the `parts` key whole: its shape, what an emit that carries it records, its asking and its
  reading.
  - A piece that wrote one for the group of a file it changed is read by the group's id, by the same
    rules of landing, review and replacement as a file's. `show` of a file names the group and the
    concepts it is in, and `show .` reads the system's.
  - After code moves and every group has another number, the group that shares four fifths both ways
    has the account, a file renamed meanwhile included, and the read says how many members it was
    written for, how many are still there and how many others are. So for a concept.
  - A group that split with no part meeting the share, a small remnant that holds the named member,
    and two merged groups that each had an account read "not recorded", and each lists the earlier
    accounts, which are read by the address given. Where one of the merged still meets the share its
    account is the group's.
  - An entry that names a file several concepts cite is refused, saying to name a member of one. Of
    two concepts that cite mostly the same files, one written for the first, naming a document it
    holds, is read for the first, and the second reads "not recorded".
  - An entry emitted while the graph cannot give the members is taken. No part has the account, and
    the part that holds the named member lists it, saying that its members could not be read.
  - A piece grounded on a file whose group, one of whose concepts and the system have accounts is
    given the three at its launch, and its reviewers are given them.
  - It says how many of the files in the part have changed on the main line since it landed, of how
    many, those whose own accounts were confirmed included.
  - A piece that writes none is not refused, and its reviewers are told to look for one that is
    owed, which is read in review.
  - Proved by `tests/part_accounts_periphery.rs`.

## Out

Each of these is a spec of its own, over this read:

- The owner's corrections, and the owner's acceptance of an account.
- An agent saying that an account of a part was wrong all along, the recorded answer that it stands,
  and questions left unanswered on a part.
- The record of which agent was given which account.
- One account reconciled out of two at a merge, naming both runs. Here the later stands and says
  what it did not see.
- The owner's own words at a run's start, and the closing account checked against them.
- The notice before a project's first run that its reviewer will be asked to review accounts.
- Finding an account by its words with a lookup.
- The console's pages and routes, with how much of a project is described and marking a file as
  written by nobody.

Describing a project that has no accounts is a goal like any other and needs no spec.
