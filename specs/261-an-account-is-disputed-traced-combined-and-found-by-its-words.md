# 261: An account is disputed, traced to who was given it, combined at a merge and found by its words

## Goal

The accounts of spec 221 say what each part of the project is for. Four things the design asks of them have no
record and no read:

- An agent that is given an account and sees that it was never true can say so only where its own change reaches
  that file, as "no longer holds", which counts once its work is merged. Nothing is shown at once, nobody can answer
  that the account stands, and a question about a part is left nowhere: a question is about a spec.
- Which agent was given which account is told by no read. The prompt holds it as text.
- Where two runs rewrote one account, the later on the main line stands and says that it was written without sight
  of the other. Nobody makes one account of the two.
- An account is read by the path of its part. A lookup ranks the summaries of decisions, lessons and findings, and
  the words of an account of a file are in none of them. The read that has them costs too much for a lookup: on
  this project's record, `rigger graph --show` of a file with an account took 5.4, 6.7 and 7.6 seconds, of a file
  with none 1.5 to 1.6, and a lookup takes 0.4.

With this, each of the four is on the record and told by `rigger graph --show`, `rigger owed` and the lookup. The
request is `docs/design/console-intent.md`, "Plain-words accounts, written as part of the work": the sentences on
two runs that rewrote one account, on accounts as part of the project's memory, and on an account that was wrong
all along; "A question about the goal", which says that a dispute goes the way of any question; and in "What is my
system?", how a dispute ends and where a question stays. Spec 241 left questions and disputes about a part to a
spec after 221. This is it.

## What exists today

- A writer's answer `no_longer` disputes the account of a file, of a group never. It rides the piece's own account,
  so only a writer records one, and it counts once its piece is on the main line (`Says`,
  `crates/rigger-domain/src/run/accounts.rs:240`; `Said::answers_for`,
  `crates/rigger-domain/src/run/part_accounts.rs:1355`). It is told beneath the account that stands alone
  (`Stands`, `:549`; `answers_to`, `:1860`), and once another account stands nothing tells it. No record answers
  it.
- A question is a `DecisionMade` carrying `question`, about a spec, with a quote, choices and a recommendation, all
  owed (`Question`, `parse`, `crates/rigger-domain/src/questions.rs:110`, `:2057`). An agent of a run or anybody
  at a terminal raises one. An answer says one of the choices or its own words, says "I don't know" or hands the
  question to the owner (`Form`, `:178`; spec 241), and nothing compares what it says with the choices. An agent
  of a run records none (`refuse_an_answer`, `:1708`). An open question is the orchestrator's or the owner's
  (`the_owners_since`, `:361`), and his answer stands over any other (`standing`, `:342`).
- A question raised at a terminal is the owner's from the start, whoever raised it (`raised_to_the_owner`,
  `:1859`). Which answers are his is one rule: a line of his that an orchestrator passed on, and one given under
  his name (`read_answer`, `:1920`). `rigger say --owner --answers <question>` records the newest line he typed
  as the answer's `says`, word for word, and takes no other words (`sent`,
  `crates/rigger-domain/src/messages.rs:490`; `to_pass_on`, `src/cli/say.rs:75`).
- Every open question, whatever it is about, is listed by `rigger owed` and counted by `rigger prime`
  (`OwedRead::questions`, `src/cli/observe.rs:1006`). One that is the owner's is listed in what needs a person,
  whatever spec it is about (`open_for_a_person`, `questions.rs:1059`). Only one about a run's spec is given to
  that run's agents, holds a piece by a claim and raises a signal of `rigger watch` (`is_about`, `:1034`). A
  store finds the records of questions by the key they carry, with no read of the other decisions
  (`RECORD_KEYS`, `:101`).
- What is owed is a `DecisionMade` carrying `owed {owner, reason, closes}`, closed by a decision whose `supersedes`
  names it, and `supersedes` names one id (`Owed`, `Ledger::read`, `crates/rigger-domain/src/obligations.rs:31`,
  `:108`; `superseded`, `crates/rigger-domain/src/contextgraph.rs:730`). `rigger owed` lists each that is open.
- A run's matters (spec 322) are worked out from one run's records and have no record of their own
  (`crates/rigger-domain/src/matters.rs`). They carry nothing that is of no run.
- The emit guard reads an `account` that is `of` a piece, a run or a correction, and refuses any other (`read`,
  `accounts.rs:393`; `check_emit`, `crates/rigger-graph/src/contextgraph/mod.rs:226`). With each entry of `files`
  or `parts` it records which account existed for the recorder (`existing`, `part_accounts.rs:734`). What existed,
  and what an account was written without sight of, name an account by its run and piece and the owner's
  correction by its id (`Whose`, `Existed`, `accounts.rs:276`, `:284`; `Sight`, `part_accounts.rs:561`).
- An account reads as reviewed by an agent, as refused by one, or as not reviewed: its workflow declares no
  review, its run ended before one, or the review is to come (`Review`, `accounts.rs:1194`).
- One read answers a part, for the terminal and the tool alike (`parts::show`,
  `crates/rigger-domain/src/run/part_accounts/parts.rs:466`; `what_for`,
  `crates/rigger-servers/src/mcpserver.rs:1088`). What it tells of an account is rendered once, for a person and for
  a prompt (`Standing::lines`, `part_accounts.rs:2032`): its words, its writer, run and time, and of a correction
  its id (`Account::lines`, `:2124`; `Correction::lines`, `:1974`). An address names one account of a group or a
  concept where it is listed for another part (`parts.rs:1250`), and nothing names one account of a file.
- The conductor tells an agent what is on record of a part in five places, each through that renderer: a writer's
  launch, a refused hand-back, the answers and the parts a reviewer is given, and the owner's corrections beside the
  decisions that govern a launch's files (`files_ask`, `silent_block`, `answers_block`, `parts_block`,
  `corrections_known`, `crates/rigger-conductor/src/conductor/answers.rs:166`, `:240`, `:264`, `:309`, `:147`). A
  launch tells of a file only where it has an account.
- A session's request holds the prompt built when the session was first asked for, and is recorded once
  (`park_in_run`, `crates/rigger-domain/src/spawn_store.rs:37`, which `read_or_park`,
  `crates/rigger-agent-host/src/driver/replay.rs:71`, and a meeting's turn, `UnitMeeting::request`,
  `crates/rigger-conductor/src/conductor/review.rs:254`, both call). What a session is sent is settled later, at its
  launch: the prompt where it starts fresh, the resume task where it continues a session, and the prompt again
  where the session to continue is gone (`LaunchSession::task`, `crates/rigger-agent-host/src/driver/mod.rs:257`;
  `launch_as`, `crates/rigger-agent-host/src/driver/claude_code.rs:366`). A launch on a request already on record
  sends the prompt built on that pass, not the recorded one (`before_launch`, `:521`). A turn asked of a meeting's
  open session is given to it with no launch (`give`, `crates/rigger-conductor/src/room.rs:352`).
- What a session at work was told is an entry on the run's log that names the session and each record by id and
  place and holds none of its words (`entry`, `Told`, `crates/rigger-domain/src/telling.rs:475`, `:53`). No list
  reads it as a decision (`is_a_telling`, `:183`), and a reset leaves it on the log.
- Of two accounts of one part, the later on the main line stands (`is_later`, `part_accounts.rs:1806`). Where its
  writer was given another than the one it replaced, the read says so and names that one's piece and run
  (`sight_of`, `:1848`; `PART_UNSEEN`, `crates/rigger-domain/src/prompt_surface.rs:522`). Where neither git nor a
  landing orders two, both are given and neither stands (`Standing::CannotTell`, `part_accounts.rs:528`).
- rigger merges no run onto the main line. A person does, and `rigger watch` records the landing of each done run
  whose whole work it finds on its base (`record_found`, `src/cli/merged.rs:221`; `record_landing`,
  `crates/rigger-domain/src/run_store.rs:746`). Where a piece is on the main line is told by the landing on record
  where that names it, else by git (`on_line`, `part_accounts.rs:1176`).
- The lookup ranks the tree's prose and the graph's decisions, lessons and findings, each record by its `summary`,
  and reads no log (`records`, `record`, `crates/rigger-grounder/src/lookup/prose.rs:76`, `:363`). Every
  `DecisionMade` folds to one node, by its id, with its summary
  (`crates/rigger-graph/src/contextgraph/sqlite/event_fold.rs:24`), so a correction, whose summary holds its
  words, is found as a decision. What a piece's `files` and `parts` say is in no node.
- `rigger reset --runs` drops from the graph each decision and finding of a run that a later run of its clone
  followed, and each of no run recorded before every kept run started, and keeps every lesson
  (`superseded_graph_nodes`, `crates/rigger-domain/src/run.rs:664`). A correction is one of no run. A dropped
  decision is still read by its id and listed by `rigger peers`, both from the log (`logged_site`,
  `crates/rigger-domain/src/sidecar.rs:623`; `Sidecar::read`, `:550`). The lookup finds it no more.
- The graph's fold is handed every event of the log, in order
  (`crates/rigger-graph/src/contextgraph/sqlite/catch_up.rs:265`). Which record is a piece's account, or a
  check-in's, is worked out over one run's records: the newest a writer told at the attempt whose hand-back was
  taken (`handed_back`, `accounts.rs:1209`).
- `rigger status` and the Briefing tell a piece's and a run's account, and nothing of a part's.

## Design

Wherever this says a piece's account, a check-in's counts as one.

**What carries each fact.** No event type is added, and one kind of record:

- A question about a part, and a dispute of an account, are a question: the record spec 201 has, with a part
  where it has a spec. Its answers, its handing over to the owner and his answer are spec 241's, as they are.
- A recorded answer to a writer's `no_longer` is an `answer` that names the account in place of a question.
- What ends a dispute is a record: an answer, one that names the reviewed account which settles it among them, the
  owner's correction or acceptance, or an entry of an account that names the dispute. Nothing is worked out from which
  account came to stand.
- Which accounts, and which answers about a part, a session was sent is an entry of what a session was told, the
  record `telling::entry` makes.
- One account made of several at a merge is a `DecisionMade` whose `account` is `of: "combined"`, the one new
  kind. That accounts wait to be combined is an obligation, the record spec 138 has.
- The words by which an account is found are folded into the graph from the log.

**A question about a part.** A `question` carries exactly one of `spec` and `part`. `part` is one entry of the
shape an entry of `files` or `parts` has: a `path`, or `of` with its `member`. With `part`, the record's `summary`
is owed and holds the words, and `quote` and `recommends` are not owed and not read. rigger records with it the
members of a group or concept and the main line with the commit it was at, as it does with a correction. The guard
refuses a blank summary, `spec` beside `part`, and a `claim` beside or on such a question, since it holds no work.

The one fold of questions takes it as any other (`asked`). It is about no spec, so no launch on a spec is given it
among that spec's questions, no piece waits on it and `rigger watch` raises nothing for it. Any agent of a run
raises one, whatever its role and whether or not its work changes the part.

**Whose it is.** One that an agent of a run raises is the orchestrator's. One that an orchestrator raises at a
terminal is the owner's from the start, as any is. One raised in the owner's name, by the one rule that says which
answers are his, is his request that the part be looked at again: it is the orchestrator's to take up from the
start, `rigger owed` lists it, the read of the part says that he asked, and nothing hands it to him.

**A dispute names its account.** `disputes` beside `part` names the account that is said to have been wrong all
along, and the summary says what its recorder saw. The name is what the read and every prompt print beside each
account of a part they tell: for a piece's, the address of the account that holds it (`account:<run>/<piece>`,
`account:<run>`, spec 252); for the owner's correction and for a combined account, its id. rigger records with the
dispute the record that name stood for when it was raised, by id and place. The guard refuses one that names no
account of that part on record, saying which are.

A dispute is told beneath the account it names wherever that account is told: standing, pending in its run, one of
several that have no order, replaced, corrected by the owner, or his correction itself. It is told of no other
account, whatever exists for its recorder when it is raised. Where the piece has told its account again since, the
dispute is told beneath that piece's account with the earlier words it names, read from the record it names. It
counts from the moment it is recorded, whatever becomes of its recorder's work. rigger gives it two choices, as a
question has choices: that the account stands, and that it is wrong.

**What spec 241 gives it, unchanged.** While open, `rigger owed` lists it. The orchestrator answers one that is
its own, or hands it to the owner with the reason, and it is then listed in what needs a person. His "I don't
know" gives it back. An agent of a run answers none. `--show` of its id gives it whole. Its one line names the part
where a question about a spec names its spec (`line`). To a question about a part that is no dispute, his answer,
typed and passed on or given under his name, stands over any other.

**On the part.** The read of a part tells each question on it, and each dispute beneath its account, with who
raised it, when, whose it is while open, and each answer with who gave it and when, an "I don't know" and a handing
over among them. A question is of its part as a correction is (spec 249): a file under the names the main line
gave it since the recorded commit, a group or a concept by its recorded members, and it is told on a part that has
no account too.

**An answer to a dispute says which of the two it is.** Its `says` is one of the dispute's two choices, and its
`summary` says why. The guard refuses any other words under `says`, naming the two. `unknown` and `for_the_owner`
are as for any question. No answer reads as "the account stands" unless it says that.

- That the account stands ends the dispute. The account reads as not disputed by it.
- That it is wrong leaves the dispute open: the read says that the account was confirmed wrong, by whom and when.
- The owner's "I don't know" leaves it open, and the read of the part says so.

**The owner's typed answer is taken as he typed it, and his word stands over any other.** The line he types, passed on
by `rigger say --owner --answers`, is recorded word for word whatever it says: the rule of the two choices is not
applied to it, and nothing rewords it. It is told beneath the dispute in his words, with the date. It ends nothing,
and where an orchestrator's answer had ended the dispute it opens it again: the dispute is then the orchestrator's and
open, told with his words. From when a word of his is on a dispute, typed or given under his name, an answer of
another that ends it is taken only where its `summary` gives the id of his latest word, whichever ending it records,
and any other is refused. His own answer under his name, his correction and his acceptance need none.

**How a dispute ends.** By a record, in one of four ways, and the read says which:

- A recorded answer that the account stands.
- The owner's own word on the account it names: his correction of that account, and his acceptance of it, the
  account shown beside his correction (spec 249). Each dispute of that account is then told as answered by him,
  with the date. A dispute raised of an account he already corrected is told as ended so. An acceptance leaves a
  dispute of another account than the one accepted as it was. A dispute of his correction ends where he ends that
  correction himself, by correcting again and by accepting the writer's account.
- An account of that part that names the dispute as what it settles, once that account is on the main line and
  reads as reviewed. An entry that tells an account carries `settles`: each dispute it settles, by its id, and
  what the account was, `wrong` for wrong all along and `changed` for true until the code changed, which the read
  tells with the ending. The guard refuses one that names no open dispute of that part, and `settles` in a
  combined account.
- A recorded answer that a reviewed account settles it. Where an account that stands on the part has put the matter
  right without naming the dispute, the orchestrator or the owner records so at a terminal: an `answer` to the dispute
  whose form is `settled_by`, the name of that account as the read prints it, with `was`, `wrong` or `changed`. It is
  the fourth form of an answer and no new kind of record. The account it names reads as reviewed, or is the owner's
  correction of the part, which is his own word and needs no review: so a dispute of an account that was replaced
  before he corrected the part is ended by naming his correction. The guard refuses one by an agent of a run, one
  where the named account does not stand on that part, and one where that account is neither. So in a project whose
  workflow declares no review no writer's account ends a dispute, and the endings are the owner's word and an answer
  that the account stands.

An account that comes to stand in place of the disputed one without naming the dispute ends nothing: written without
sight of it, combined at a merge or silent on it, it leaves the dispute told beneath the account it names and on the
part as open. An account that names it and reads as not reviewed, where no review is declared, its run ended or it was
landed by hand, ends nothing too: the read says that an account nobody reviewed answered the dispute, and it stays
open. So it is where its reviewer refused it: the read says that an account its reviewer refused answered the dispute.
A piece that tells its account again after its pending words were disputed names the dispute in the account it tells
again, and the dispute ends once that is on the main line and reviewed. So a dispute of one of two accounts is open
before they are combined, when they are and after, until one of the four is on record, and it is then told beneath the
combined account as a dispute of the one it names.

Whether a dispute is open is one function of the domain over the record, which every reader calls.

Each dispute says its kind wherever it is told, ended or not: the account was said to be wrong all along, or, for
a writer's `no_longer`, it was true until that writer's change. A replaced account lists the disputes that stood on
it, which today it does not.

**A writer's `no_longer` is answered too.** An `answer` carries, in place of `question`, `account`, the address of the
piece's or the run's account that holds the `no_longer` (spec 252), and `path`, the file. It takes the form `says`
alone and has one meaning: that the account stands, with `says` the reason. Whoever finds the `no_longer` right
records none. The guard refuses one where that account holds no `no_longer` of that file, one with `unknown` or
`for_the_owner`, and one by an agent of a run. Whose answer it is goes by the rule of every answer. The `no_longer` is
then told as answered, with who answered, when and the words, still as true until that writer's change, and the
account reads as not disputed by it. A `no_longer` ends as a dispute does, by the same function: by such an answer, by
one whose form is `settled_by`, by the owner's correction or acceptance of the account, and by an account whose
`settles` names it, by the address of the account that holds it. The guard takes `settles` that names a `no_longer`
which the read tells that writer: one on the main line, and one of a piece landed in its own run. It ends once both
are on the main line and the account reads as reviewed. One of another run that is still pending is not told to the
writer and is refused. Another account that comes to stand ends none. Until its run is on the main line a `no_longer`
is part of that run's pending work: `--show` of the part tells it among the part's pending lines, marked with its run,
whether or not that run wrote an account of the part, never as a dispute of the part, and `rigger owed` does not list
it. So it is for a `no_longer` of a run whose start carries a mark that says its `no_longer` ends by a record, a key
beside the one that says it records accounts (`META_ACCOUNTS`). One of an older run was recorded under the rule by
which another account ended it, and no account of that time names it: it is told on its part as spec 221 tells it, and
`rigger owed` does not list it.

A `no_longer` is never raised again as a dispute. An orchestrator that cannot settle one asks a question about the
part, which is the owner's from the start. Where he answers that the account stands, the orchestrator records the
answer above, whose words give the id of his. rigger links the two by nothing else.

**A settled question stays until an account is written with sight of its answer.** A question with the answer
that stands is told with its part, answer and all, until an account of that part stands whose writer was told that
answer. Sight is shown as spec 252 shows it, by the order of the record: the answer, then an entry of what a
session of the writer's seat in that attempt was sent that names the answer, then the account. An account told
before such an entry has no sight, whenever it was recorded, and the question stays. Once such an account stands,
no read of the part and no prompt tells the question, and `--show` of its id gives it whole.

**Told with the part.** Whatever tells what is on record of a part tells these, through the one renderer, so `--show`,
a launch, a refusal and a review say the same. A launch tells of a file it starts from where that has an account, a
correction, a question or a dispute. A writer and a reviewer are given every open dispute and every open `no_longer`
of the part, each with the id or the address an account names it by, those of a replaced account among them. The ask a
writer is given says how a question about a part and a dispute are raised and how an account names a dispute it
settles, and the words a reviewer is given with the answers say how the first two are raised.

**Who was given an account.** The list tells what a session was sent. The conductor hands over, beside each text
it builds for a session (`prompt` and `resume_task`), which accounts that text tells: each by the id and the place
on the log of the record that holds it and by its part, a writer's account, the owner's correction and a combined
account alike; and each answered question about a part that the text tells, by the id and the place of the answer
that stands. The host that launches the session records, as an entry of what that session was told, the list of
the text it sent, and learns nothing of what an account or an answer is. A turn asked of an open session has its
entry made where the turn is given to it. The entry holds none of the words. What the request holds, a list kept
in the driver's memory and a search of a prompt's text for an account's words are not it: the first is not what a
later launch sends, the second dies with the driver, and the third breaks when wording changes and cannot tell two
accounts of the same words apart. What the guard's refusal shows a session that emits again is not entered: the
answer that follows records it under `over`.

A session is listed once its entry is on the log. A driver that dies between a launch's record and its entry
leaves that session out, and the account reads as it did.

A run's start says that its sessions' entries are made, by a mark of its own beside the one that says it records
accounts (`META_ACCOUNTS`). It is another than the mark for how a `no_longer` ends, so no run carries a mark for
entries that its build does not make.

`--show` of a part lists, beneath the account that stands and beneath each pending one, each session that was sent
it: its role, piece, attempt, run and when, oldest first, a session sent it in several texts once. With none, it
says "given to nobody yet" only where every run that started since the account was told says that it makes
entries. Otherwise it says that no session is on record and that runs from before entries were made did not
record what they gave. The list is whole. It is part of the read of a part and of no prompt.

**Combined at a merge.** An account on the main line waits while no account on the main line was written with sight of
it or combined it. Being taken in is lasting: once any account on the main line saw it or combined it, it waits no
more, whatever became of that account since. The owner's correction passes sight on: an account written over his
correction of an account has taken that account in, as the read has it today. An account for which rigger could not
tell what existed is told as sight not known, and neither it nor the one it replaced waits. An account of only what
its writer knew replaces no whole account, does not wait and makes none wait. The accounts of a part wait to be
combined where two or more wait, the one that stands among them, and where several have no order and none stands. That
one rule serves the read, the obligation, the guard and what a combined record names, and it answers the same whatever
order the landings were recorded in. So of three runs none of which saw another all three wait; of a pair with sight
followed by one without, the later two; and where two wait and a third written with sight of the later alone lands,
the earlier still waits with the third. The read of the part names each account that waits. Whoever merged the later
records, at a terminal by `rigger emit`, one account in their place: an `account` that is `of: "combined"`, with
exactly one entry, in `files` or in `parts`, that says `account`. With it rigger records each account that waits,
which it combines, by what identifies it, a run and piece, or the id of a combined account; the members of a group or
concept; and the main line with the commit it was at. Its `summary` names the part and holds the words. The guard
refuses one that an agent of a run records, blank words, a part where nothing waits to be combined, a second account
that is still pending among them, saying what stands there, and one recorded where git cannot tell what is on the main
line.

It stands over each account it names and over any other that reached the main line by the commit recorded with it.
Of two recorded at the same commit, the later in the log stands and lists the earlier as replaced. The read tells
it as the part's account: its words, that it was combined at a merge, by whom and when, "not reviewed", and each
account it combines, which are listed as replaced. It rules nothing, settles no dispute, and no list of decisions
holds it.

To a later writer it is the account that exists, recorded under `over` by its id: what existed for a writer, and
what an account was written without sight of, name a combined account by id as they name a correction. `holds`
confirms it, `no_longer` and a dispute dispute it, and an account written over it replaces it. Beside a correction
of the owner's it lies as any account does.

An account that comes onto the main line after that commit replaces it, by the order spec 221 has. Where that
account's writer was not given it, a run started before the merge among them, the read says that it was written
without sight of the combined account, by its id, and the part waits to be combined again. The record that
combines those two names the earlier combined account by its id.

**That accounts wait is an obligation, opened when the landing is recorded.** Where `rigger watch` records a run's
landing, rigger asks once, for all the parts that run's accounts are of, which of them now wait: the decisions are
read once for all of them, and git is asked through one line, as spec 263 leaves it. A read of the decisions for each
part is NOT an implementation of this. For each part that waits it records an obligation, in the one append that
records the landing, so a watch that dies leaves both or neither: owner the orchestrator, naming the part and each
account that waits, a run and piece or the id of a combined one, closed by the combined account. Its id is made of the
part and those accounts, so it is opened once for them, whatever is recorded again. Since `supersedes` names one id, a
part has one such obligation open: one opened while an earlier one of that part is open supersedes it and names every
account that waits. rigger records with a combined account, under `supersedes`, the open one of its part. Where the
part stops waiting another way, the obligation is closed as any is, by a decision that says why. Where no
`rigger watch` runs, no landing is recorded and none is opened until one is: `--show` of the part says that its
accounts wait meanwhile. A pending account recorded over one of those that wait changes nothing: nothing is worked
out when the list is read.

**Owed.** `rigger owed` has no rule of its own. It lists an open question as it does today, and an obligation for
accounts that wait as it lists any obligation. Its read, which the console's list and the first line of
`rigger prime` share, asks the one function of the domain whether each dispute and each `no_longer` is open, as
the read of a part does, so the two never disagree:

- A dispute that has ended is left out, there and in what needs a person.
- An open dispute is listed whatever answers it has: one confirmed wrong with who confirmed it and when, and one
  the owner answered in his own words as the orchestrator's.
- Each writer's `no_longer` of a run that carries its mark, whose run is on the main line and that is open, is listed,
  with the file, who said it, when and the words.

A dispute and a `no_longer` are not marked overdue. Git is asked one thing only, through the part's own read:
whether the run of an account that names a dispute, and the run of a `no_longer`, is on the main line, and only
where no landing on record says so. Once `rigger watch` has recorded that run's landing it is asked no more. With
no such run on record git is asked nothing.

**Found by its words.** The graph holds the words of every account of a file, a group, a concept or the system,
of all three kinds: a piece's by its last hand-back, in any run; a combined account; and the owner's correction of
a part. It holds them standing, pending, replaced or ended. The lookup ranks them from the graph, in its prose
section and as kind `account`, as it ranks a decision. It reads no log and asks git nothing for them, so a lookup
costs what it costs today.

- Which record is a piece's account is one rule of the domain, a fold over a run's records in order. `handed_back`
  answers by it, and the graph's fold applies it to each event it is handed, keeping each run's records apart by
  the run they name, with the fold's state in the graph file. The rule written a second time, in SQL or beside the
  fold, is not it, and neither is a read of the log in each lookup. A combined account and a correction are
  accounts from the moment they are recorded.
- The words are held by what identifies the account, apart from the nodes of decisions. `rigger reset --runs`
  leaves them, as it leaves a lesson. An account a later hand-back of its piece replaced leaves the graph with
  that hand-back, and an earlier attempt's, a lost lane's and those of a session that died before handing back
  never enter it.
- The log stays the one home of an account (spec 221). What the graph holds is the fold of it that every node is,
  made again from the log at a rebuild. The fold's version moves, so a graph built before this is rebuilt.
- A hit names what `--show` takes: the file's path, `.` for the system, the address of an account of a group or a
  concept. Hits of one part are one line, its best match, with how many accounts of that part matched, whoever
  wrote them. Whether the account found stands is what `--show` of the hit says.
- A correction of a part and a combined account are ranked as accounts alone. The lookup leaves their decision
  nodes out, so its reply for them is the same before a reset and after. The owner's correction of a piece's
  account of its change, and of a run's closing account (spec 252), is of no part: it is found as a decision, as
  today.

A question about a part is found as a decision is, by its summary, while the graph holds its node.

## Constraints

- No event type, command, flag or config key is added.
- With no question about a part, no combined account and no accounts waiting to be combined on record, every read,
  prompt, emit and list answers as today and asks git nothing more, but for the entries of what sessions were sent,
  the lines `--show` gives of them and the name it prints beside each account.
- A `no_longer` of a run whose start carries no mark for it is told as spec 221 tells it, and `rigger owed` does not
  list it.
- Accounts that already wait when this lands, whose landings are on record, are told by `--show` alone and get no
  obligation. The orchestrator records one by hand for any it wants on the list.
- A lookup reads no log and starts no git. The piece that builds it hands back the time of `rigger graph --lookup`
  on this project's record before and after, three runs each, which its reviewers ask for.
- An older rigger on the same record lists a question about a part and a combined account as decisions, passes
  over what an entry names beside id and place, and goes by the order of spec 221.
- A test holds what is recorded, sent and told, and takes a message's words from the product
  (`.rigger/instructions/tests-prove-behaviour.md`).
- Nothing assumes a host, a language, a store or an operating system. Hyphens, not em dashes. Both feature lanes
  green.

## Out

- A dispute or a question about a part becoming the owner's when its allowed time is up, where work waits on it,
  and a claim by which one holds a piece. Plan row F2b.
- The owner being told that nobody took up his request that a part be looked at again. Plan row G1b, an item of
  the plan the owner reads, by which the orchestrator takes a matter on record and the owner is told when it runs
  past its time.
- An entry that says nothing was missing from the memory, what an agent looked up itself, the list for one agent
  of all it was given, and which sessions were given a piece's or a closing account. Plan row G29b, on what an
  agent was given, looked up and acted on.
- The console's lines: the first line of an account that says it is disputed, the tally of disputed accounts,
  asking there for a part to be looked at again, answering there, and the agents an account was given to. Plan
  row G41.
- Disputing a piece's account of its change or a run's closing account. Its reviewers find fault in review, and
  the owner corrects it (spec 252).
- Ranking as `account` what a piece's account says of its change and what a run's closing account says of the
  run. They are found as decisions are.
- A warning, before the merge, that two accounts will meet. The design asks for none. `--show` of the part says it
  of the pending one, and `rigger owed` once the landing is recorded.
- A mark beside a lookup's hit that says whether the account stands, and a signal of `rigger watch` for a
  question about a part. The design asks for neither.

## Landing order

261 is built after specs 252 and 253, whose addresses, readers and prompts it stands beside, and after spec 263, which
changes how the read of a part asks git.

Its criteria land in order, 1 to 7. The second needs the kinds the first tells and the first's function, and adds the
mark by which a run's `no_longer` ends by a record, which the sixth reads. The fourth adds its own for the entries it
makes. The third needs the first's read. The fourth takes `answers.rs` as the third leaves it. The fifth asserts what
the first and the fourth give a combined account, so it lands after both. The sixth lists what the first, the second
and the fifth record. The seventh holds the fifth's kind of account, so it lands after the fifth.

THE FIRST AND THE THIRD SPLIT AT the read. Once the first has landed, a prompt that tells an account tells the
disputes on it and the name beside it, through the renderer the read shares. Until the third lands, no launch
tells of a file that has a question and no account, and no prompt says how one is raised or named as settled.

THE FIRST AND THE FOURTH SPLIT AT sight. Once the first has landed, a settled question is told with its part.
Until the fourth lands, no entry names an answer, so no account has sight of one and a settled question stays with
its part.

THE FIRST AND THE SIXTH SPLIT AT the lists. Once the first has landed, `rigger owed` lists an open question about a
part, since it lists every open question. Until the sixth lands, it goes by the fold of questions alone: a dispute
ended by the owner's correction, his acceptance or an account stays on the lists, and one confirmed wrong or
answered by the owner in his own words is on none.

## Done when

- [ ] An agent of a run, or anybody at a terminal, raises a question about a part, or a dispute that names an account
  and says it was wrong all along, and the part says so until a record ends it (`questions::refuse_emit`,
  `refuse_a_question`, `refuse_a_claim`, `refuse_an_answer`, `parse`, `parse_answer`, `Form`, `Question`, `asked`,
  `line`, `is_about`, `raised_to_the_owner`, `read_answer`, `sent`, `check_emit`, `accounts::refuse_emit`,
  `accounts::read`, `endings`, `Accounts`, `FileAccount`, `Stands`, `Account::lines`, `answers_to`, `PartAccounts`,
  `parts::show`, `what_for`). This criterion OWNS the question's second form, what rigger records with it, its
  refusals, whose it is, the name the read prints beside each account, `settles` in an account's entry, what the read
  of a part tells of questions and disputes, what an answer to a dispute says, the answer that names the account which
  settles one, whose word stands, and the one function that says whether a dispute is open. An answer to a writer's
  `no_longer` is the second's, which prompts tell them the third's, when a settled question leaves its part the
  fourth's, and what `rigger owed` lists of disputes the sixth's. The record and the read land as one piece, because
  neither can be observed without the other. `a_question_and_a_dispute_stand_on_a_part_until_they_are_answered` in
  `tests/part_accounts_periphery.rs` holds, through the built binary: `--show` of a file prints beside each account
  the name a dispute takes, and a reviewer of a run whose piece does not change the file disputes its account by that
  name, which `--show` gives beneath the account at once, with what it saw, who raised it and when, before that run
  lands and where its attempt is rejected, while `rigger owed` lists it as the orchestrator's; beside a landed
  writer's `no_longer`, each is told by its kind; an answer that says the account stands leaves the account not
  disputed by it and tells the dispute as ended so, with who answered, when and why; one that says it is wrong leaves
  the dispute open and says who confirmed it and when; the owner's "I don't know" leaves it open, and the part says
  so; the line the owner types to `rigger say --owner --answers`, in words that are neither choice, is recorded as
  typed and told beneath the dispute in his words, the dispute is then open and the orchestrator's, and an
  orchestrator's answer that the account stands, whose summary gives his line's id, ends it, while one that does not
  is refused; an orchestrator answers that the account stands and the owner then types otherwise, and the dispute is
  open again, told with his words; the owner's answer under his name that it is wrong is followed by an orchestrator's
  answer that the account stands, which is taken where it gives his answer's id and refused where it does not; a
  reviewed account of the file that names the dispute in `settles` ends it once its run is on the main line, and the
  read says which the account was, wrong all along or true until the code changed; an account that names it and reads
  as not reviewed leaves it open, and the read says that an account nobody reviewed answered it; one that names it and
  that its reviewer refused leaves it open, and the read says that an account its reviewer refused answered it; where
  a reviewed account that names no dispute stands in place of the disputed one, an orchestrator's answer that names
  the dispute and that account, and says which the old one was, ends it, told so with who recorded it and when; an
  account is disputed, another replaces it, the owner then corrects the file, and an answer that names the dispute and
  his correction ends it; an account that comes to stand in place of the disputed one and names no dispute, written
  without sight of it and written over it alike, leaves it open beneath the account it names, which is listed as
  replaced with each dispute on it and its kind; a reviewer disputes a piece's pending account, the piece tells its
  account again naming the dispute, and the dispute is told beneath that account with the earlier words and ends once
  the piece lands reviewed; a check-in's account of the system is disputed and ended the same ways; the owner's
  correction of a disputed account ends each dispute of it, told as answered by him with the date, and so does his
  acceptance of an account, which opens none again and leaves a dispute of another account of the file as it was; the
  owner corrects a file while an agent that was given its account works, and the agent's dispute, naming the account
  it was given, is told beneath that account, as ended by his correction, and not beneath his words; another piece of
  the agent's run lands an account of the file, and the agent's dispute is told beneath the account it named and is
  open; of two accounts that have no order, a dispute is told beneath the one it names; one that names the owner's
  correction is told beneath it, and ends where he corrects again and where he accepts the writer's account; a
  question about a file with an account and about a file with none is told with who asked and when, and, once it has
  one, with its answer, who gave it and when; raised by an orchestrator, and handed to the owner by one, it reads as
  his, with the reason, on the part, in `rigger owed` and in `rigger status`, and his answer given under his name
  stands over an earlier one; his "I don't know" is told on the part and gives it back; raised in the owner's name it
  is the orchestrator's, `rigger owed` lists it, what `rigger status` lists for a person does not, and the part says
  that he asked; a group by its id and the system are asked about and disputed so; a question follows its file under
  the name the main line gave it since; and what `--show` prints of each part is the same after `rigger reset --runs`
  and in another clone of the record. It holds that these record nothing: a blank summary, `spec` beside `part`, a
  dispute that names no account of that part, a claim on a question about a part, an answer to a dispute that is not
  the owner's typed line and says neither choice, an answer by an agent of a run, `settles` that names no open dispute
  of that part, `settles` in a combined account, and an answer with `settled_by` by an agent of a run, one that names
  an account which does not stand on that part, and one that names a writer's account which does not read as reviewed,
  that of a run whose workflow declares no review among them. The tool's `show` answers what the command prints.
  Tables beside the domain's functions hold the shape, whether a dispute is open for each ending and each record that
  ends nothing, with the owner's word before and after an orchestrator's answer, that a question about a part is about
  no spec to `is_about`, and that a question about a spec reads as it did, whoever raised it. `docs/architecture.md`
  and `docs/handbook/tools-and-context.md` say how one is raised, answered and settled, which is read in review.
- [ ] A writer's `no_longer` is answered that the account stands, and ends as a dispute does (`parse_answer`,
  `refuse_an_answer`, `read_answer`, `answers_to`, `Stands`, `META_ACCOUNTS`, `parts::show`). This criterion OWNS the
  answer's second form, its refusals, `settles` naming a `no_longer`, the mark on a run's start that says its
  `no_longer` ends by a record, and what the read tells of one that is pending, answered or ended. The kinds of
  dispute, the function and the rest of the read are the first's.
  `a_writers_no_longer_is_answered_that_the_account_stands` in `tests/part_accounts_periphery.rs` holds, through the
  built binary: a landed piece said that a file's account no longer holds, and an answer that names that piece's
  account and the file leaves the account not disputed by it and tells the `no_longer` as answered, with who answered,
  when and the words, and as true until that writer's change; one given under the owner's name reads as his; a second
  `no_longer` of another piece on the same account still disputes it; a reviewed account whose `settles` names the
  `no_longer` ends it once on the main line, and an account that replaces the one it is of and names nothing leaves it
  open, until an orchestrator's answer with `settled_by` names that reviewed account; in one run a piece says
  `no_longer` of a file and lands in the run, and a later piece of that run, which is told it, names it in `settles`:
  the emit is taken, and once the run is on the main line and the account reads as reviewed the `no_longer` is ended
  and was at no point listed as open; `settles` that names a `no_longer` of another run that is still pending is
  refused; until its run is on the main line, `--show` of the file tells a `no_longer` among the file's pending lines,
  marked with its run, where that run wrote an account of the file and where it wrote none, and never as a dispute of
  the file; a `no_longer` of a run whose start carries no mark is told as before this, ended by the next account that
  stands; an orchestrator's question about the file, answered by the owner, leaves the `no_longer` unanswered until
  such an answer names it, and no dispute is on the part at any point; and the same after `rigger reset --runs`. It
  holds that these record nothing: an answer that names an account with no `no_longer` of that file, one with
  `unknown`, one with `for_the_owner`, and one by an agent of a run. A table beside `parse_answer` holds the two
  forms.
- [ ] Whatever tells an agent what is on record of a part tells it the questions and the disputes on it, and a writer
  and a reviewer are told how to raise one and a writer how to name one as settled (`files_ask`, `silent_block`,
  `answers_block`, `parts_block`, `on_record`, `FILES_KNOWN`, `FILES_ASK`, `PARTS_ASK`, `REVIEW_ANSWERS`). This
  criterion OWNS which prompts tell them and the words that say how. What stands, and its lines, are the first's, read
  and not worked out again. `an_agent_is_given_the_questions_and_disputes_on_a_part` in
  `tests/piece_account_periphery.rs` holds, through a real run: a writer that starts from a file whose account is
  disputed and that has a question is given both at its launch, with who raised each, the name a dispute of that
  account takes and the id by which its account names the dispute as settled; one that starts from a file with a
  question and no account is given the question; a writer refused for a file it left silent is given those on it; a
  reviewer given a `holds` is given the dispute on the account it confirms; a writer that starts from a file, and a
  reviewer of its piece, are given an open dispute of an account of that file that another has since replaced, with
  its id, and an open `no_longer` whose account was replaced, with the address an account names it by; a writer
  started after the owner answered a question is given the question and his answer with the part; a builder whose
  pending account a reviewer disputed is given the dispute in the next turn that tells it the account; and with none
  on record each prompt is as it was but for the name beside an account. `docs/handbook/authoring-agents.md` says when
  an agent raises one and names one as settled, which is read in review.
- [ ] Each text sent to a session that tells what is on record of a part leaves on the run's log which accounts and
  which answers it told, `--show` of the part lists the sessions that were sent each account, and a settled question
  leaves its part once an account written with sight of its answer stands (`telling::entry`, `Told`, `is_a_telling`,
  `SpawnOpts`, `LaunchSession::task`, `launch_as`, `Asked`, `give`, `UnitMeeting::request`, `on_record`, `files_ask`,
  `silent_block`, `answers_block`, `parts_block`, `corrections_known`, `run_plan_block`, `META_ACCOUNTS`,
  `FileAccount`, `parts::show`, `what_for`). This criterion OWNS the entry, what the conductor hands over beside each
  text, where the entry is made, its own mark on a run's start, the read and the telling of who was sent an account,
  and when a settled question leaves its part. They land as one piece, because the entry has no other reader.
  `the_sessions_given_an_account_are_on_record` in `tests/piece_account_periphery.rs` holds, through a real run and
  the built binary, each time comparing the list `--show` gives with the text the session received: a writer started
  fresh from a file is listed beneath the file's account, with its role, piece, attempt, run and when, and a writer
  that started from another file is not; a reviewer given that account beneath a `holds` is listed, and beneath the
  owner's correction a planner given it beside the decisions that govern its files; a session that continues an
  earlier one is listed for the accounts its resume task tells and for no account that only its prompt tells; one
  whose session to continue was gone, and which was started on the prompt, is listed for the prompt's; a reviewer
  given an account as a piece's meeting starts is listed, and so is a builder given one in a later turn of its open
  session; the owner corrects the file while the driver is down, and a session then started fresh is listed beneath
  his correction, which the prompt of its request did not tell, while one that continues its interrupted session is
  listed for what that session was sent and not beneath the correction; a writer refused for a silent file and run
  again with the account is listed once; where every run since the account was told makes entries and no text told it,
  the read says "given to nobody yet"; where one of those runs makes none, it says that no session is on record and
  that runs from before entries were made did not record what they gave, and not "given to nobody yet"; a writer
  launched before the owner answered a question about a file hands back after the answer, its account stands, and the
  question with its answer is still told by `--show` of the file and to the writer started next; a writer that was
  told the answer lands an account, and from then neither `--show` of the file nor a launch from it tells the
  question, which `--show` of its id still gives whole; and the list, and what is told of the question, are the same
  after `rigger reset --runs` and in another clone. A test beside the host's launch holds that the entry follows the
  launch's record and holds the list of the text that launch sent. A table beside the read holds that a launch with no
  entry on the log lists no session. A row in `tests/telling_periphery.rs` holds that such an entry is no decision to
  `rigger peers` and is not told to a session at work. A table beside `entry` holds its shape. `docs/architecture.md`
  says where it is recorded, which is read in review.
- [ ] Whoever merged the later of the runs that rewrote one account is owed one account in their place from when the
  landing is recorded, records it, and the part reads it as combined at a merge, not reviewed, naming each
  (`accounts::refuse_emit`, `read`, `Existed`, `check_emit`, `Accounts`, `told_of`, `is_later`, `sight_of`, `Sight`,
  `existing`, `PartAccounts`, `parts::show`, `what_for`, `is_listed`, `record_found`, `record_landing`, `Owed`,
  `Accounts::read`, `PartAccounts::read`, `FileLine`). This criterion OWNS the record, what rigger records with it,
  its refusals, where it stands in the order of accounts, what exists for a writer after it, the one rule of which
  accounts wait, and the obligation: when it is opened, what it names and what closes it. The record and the read land
  as one piece, because neither can be observed without the other.
  `two_runs_accounts_of_one_part_are_combined_at_the_merge` in `tests/part_accounts_periphery.rs` holds, through the
  built binary: two runs wrote one file's account, both are on the main line, and `--show` says that the later was
  written without sight of the other; once `rigger watch` records the later run's landing, `rigger owed` lists one
  obligation, the orchestrator's, that names the file and both runs, and still one after the watch looks again; until
  a landing is recorded it lists none, and `--show` says that the accounts wait; a combined account recorded at a
  terminal is then the file's account, told as combined at a merge, by whom and when, not reviewed, with the run and
  piece of each of the two, which are listed as replaced, and the obligation is closed by it; so where neither git nor
  a landing orders the two, for the system and for a group; three runs none of which saw another all wait, `--show`
  names all three, one obligation is open that names all three, the later superseding the earlier, and one record
  combines them, and so where each landing is recorded before the next run is merged and where all three are recorded
  after all three are merged; of a pair written with sight followed by one written without, the later two wait and the
  first does not; two wait, a third written with sight of the later alone lands, and the earlier still waits with the
  third, which `--show` and the obligation name and a combined record combines; of three accounts each written with
  sight of the one before, of an account written with sight of a combined one, once landed, and of an account written
  over the owner's correction, `--show` names nothing waiting, a recorded landing opens no obligation and a combined
  account is refused; a writer of a later run is given the combined account, its `holds` leaves it the account and
  adds which run confirmed it, and its own account replaces it once on the main line and does not say that it was
  written without sight; a run started before the combination lands after it, its account replaces the combined one
  and says that it was written without sight of it, by its id, the part waits again, a new obligation names the
  combined account by its id and that run, and a second combined record that names the same two closes it and is then
  the account; a dispute of the earlier of the two accounts and one of the later, each raised before they are
  combined, are open before, when and after, and are then told beneath the combined account, each as a dispute of the
  one it names; a dispute that names the combined account is told beneath it; a session sent it is listed beneath it;
  of two recorded at one commit the later in the log stands; beside the owner's correction it is told as the account
  he corrected is; and what `--show` prints is the same after `rigger reset --runs` and in another clone. A table
  beside the rule of which accounts wait holds each of these, and that an account for which rigger could not tell what
  existed is told as sight not known, with neither it nor the one it replaced waiting, and that an account of only
  what its writer knew replaces no whole account, does not wait and makes none wait. A test beside the check at a
  landing, over a store that counts its reads, holds that for a run whose accounts are of twelve files the decisions
  are read once and not twelve times. It holds that these record nothing: one by an agent of a run, blank words, a
  part whose account was written with sight of the one it replaced, a part whose second account is still pending, and
  one recorded where git fails. `docs/architecture.md` and `docs/handbook/tools-and-context.md` say who records one
  and when, which is read in review.
- [ ] `rigger owed` and `--show` of a part never disagree on whether a dispute or a writer's `no_longer` is open
  (`read_owed`, `OwedRead`, `cmd_owed`, `dash_read_owed`, `owed_line`, `open_for_a_person`, `dock`). This criterion
  OWNS what `rigger owed` and the list of what needs a person hold of disputes and of `no_longer`, that both ask the
  first's function, and every caller of the two reads. Whether one is open is the first's and the second's, and the
  obligation for accounts that wait the fifth's. `rigger_owed_lists_what_stands_on_a_part` in
  `tests/part_accounts_periphery.rs` holds, through the built binary, each time reading `rigger owed` and `--show` of
  the part after the same step: an open dispute, the orchestrator's and one handed to the owner, is listed, and is
  gone from `rigger owed` and from what `rigger status` lists for a person once answered that the account stands, once
  the owner corrected that account, once he accepted it, once a reviewed account that names it is on the main line,
  and once an answer names the reviewed account that settles it; one answered that the account is wrong is listed with
  the part, who confirmed it and when, and is in nothing listed for a person; one the owner answered in his own words
  is listed as the orchestrator's; one whose account another replaced without sight of it is still listed, and so is
  one whose account was replaced through a chain of accounts each written with sight of the one before, none of which
  names it; a landed `no_longer` is listed with the file, who said it, when and the words, is gone once answered and
  once a reviewed account names it, and is still listed where an account that names nothing replaced the one it is of;
  a `no_longer` of a run that is not merged is not listed, and `--show` tells it among the part's pending lines,
  marked with its run, and not as a dispute of the part; one of a run merged by hand with no landing on record is
  listed, and once the watch has recorded that landing no git process is started for it; a pending account recorded
  over one of two accounts that wait leaves the obligation listed and `--show` saying that they wait; a `no_longer` of
  a run whose start carries no mark, its account since rewritten, is told by `--show` as before this and is not
  listed; none of these is marked overdue; and with no dispute and no `no_longer` on record the command prints what it
  prints today and starts no git. A row in `tests/console_owed_list_periphery.rs` holds the same at the console's
  list. `docs/handbook/using-rigger.md` says what the list holds, which is read in review.
- [ ] A lookup finds a part by the words of an account told of it, whoever wrote it, from the graph alone
  (`fold_event`, `handed_back`, `correction_of`, `PROJECTION_VERSION`, `ContextGraph`, `records`, `RECORD_KINDS`,
  `ProseIndex`, `prose_section`, `superseded_graph_nodes`). This criterion OWNS the one rule of which record is a
  piece's account as a fold, the graph's hold of the words of all three kinds of account, their kind in the
  lookup's reply and what a reset leaves of them. `a_lookup_finds_a_part_by_the_words_of_its_account` in
  `tests/combined_lookup_periphery.rs` holds, through the built binary: the account of a file holds words that no
  file of the tree and no record's summary does, and `rigger graph --lookup` of those words lists the file as
  `prose:account`, with the passage, by a place that `--show` answers; so for the system, told by a run's
  check-in, and for a group; a pending account and a replaced one are found, and three accounts of one file are
  one line that says three matched; a piece rejected and attempted again is found by the words of its first
  hand-back between the two and by those of its last alone after; a lost lane's is not found; a combined account
  is found by its words, and the owner's correction of a file by his, each hit naming the part, counted in the
  part's one line and listed as no decision, before `rigger reset --runs` and after it once a later run started;
  the owner's correction of a piece's account of its change is found as a decision and as no account; the
  answers are the same after `rigger reset --runs`, once a later run of the clone followed, and after a rebuild
  of the graph from the log; and with no account on record the reply is as it was. A test beside `TreeLookup`
  holds that a lookup over a graph that holds accounts is handed no store and starts no git. A table beside the
  fold holds that `handed_back` and the graph's fold name the same record: for a piece, for a second attempt, for
  two lanes, for an account told again in the piece's meeting, for a check-in, and for two runs whose records
  interleave and whose pieces share a name, each keeping its own account; and that the fold holds a combined
  account and a correction of a part, before and after a reset that a later run preceded. A test beside
  `tool_graph` holds that the tool's lookup gives the reply the command prints. The passage on the lookup in
  `docs/handbook/using-rigger.md` (`:20`) names accounts among what is ranked, which is read in review.

## Notes

- Each line cited stands at `f03c53c95a` and is read again at the launch.
- Measured on this project's record, on a record server, with the installed `0.3.1+380.e51a8ec`, three runs each:
  `rigger graph --show` of a definition, which reads no account, 0.05 s; of a file with no account, 1.5 to 1.6 s,
  which is the read of every decision of the log (`read_decisions`, in `Accounts::read_for`,
  `part_accounts.rs:1385`); of a file with two runs' accounts, 5.4, 6.7 and 7.6 s, the rest being the runs'
  records (`Accounts::of_runs`, `:1528`) and about 600 calls to git (`MainLine`); `rigger graph --lookup`, 0.4 s;
  `rigger owed`, 2.3 to 2.6 s.
- Recording a landing asks once for all the parts the landed run's accounts are of. `Accounts::read` takes many paths
  in one read of the log and `Accounts::of` answers each (`part_accounts.rs:1367`, `:1573`).
- The graph holding the words of accounts takes back one sentence of spec 221's "One read", that nothing of an
  account is in the graph. Its reasons are met one by one under "Found by its words". What stands is still read
  from the log and git.
- The seventh moves the fold's version. On this project a rebuild of the graph needs the driver and every spawn
  stopped.
- Specs 252 and 253 are settled and not built. 252 changes `refuse_emit`, `refuse_ending`, `what_for` and the
  addresses `--show` takes, and 253 the prompts of a check-in. What this adds to each stands beside that.
- The first, the second and the fifth each add to the read of a part, and the first and the fifth a step to the
  guard. They land in order, each on the tree the one before left.
- A combined account is recorded with `rigger emit`, which the guard refuses with the shape it wants. No command
  is added: an orchestrator records decisions this way today.
- An answer carries no `governs` (`refuse_an_answer`, `questions.rs:1708`), and an answer is given to a run's
  agents only with a question about that run's spec (`is_about`, `:1034`). So an answer about a part reaches a
  writer only with the part, and it stays there until an account is written with sight of it.
