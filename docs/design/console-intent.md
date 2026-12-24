# Mission Control: what the console is for

This is an intent text. It says what a person must be able to find out and do, and why. It names no
functions, files, routes or mechanisms on purpose: whoever builds a part chooses those with the code
in front of them. Exact words on the page are the builder's, in the plain style of the drawing.

## Who it is for, and why

A person who owns a software project that agents build through rigger. They state goals; they do not
write the code. They may be able to read code, but the page never requires it: everything it tells
them is available in plain words, with the code one step further for those who want it. They are
responsible for the system: they answer for what it does, decide where it goes next, and must be
able to explain it. The console is where they come to understand it. (`docs/vision.md` gives
rigger's six pillars; the console serves all six.)

The console is one page for one machine and its owner. It is organised around the questions that
person has.

## What rigger must start recording, because the page depends on it

The page shows only what is on record and never invents. Some understanding is not on record today,
so this work includes recording it.

**Plain-words accounts, written as part of the work.**
- When an agent finishes a piece of work it records, in sentences a person who does not read code
  can follow, what it changed in what the system does, and why.
- When work creates or changes a file, the file's account is either rewritten or confirmed as
  still true by the agent, and says which. The account of a group of code or a concept is rewritten
  only when the work changes what that part is for. Functions and types are described by the
  comment the code itself carries; the page shows that comment as such.
- An account follows a file that is renamed. When a group or a concept splits, merges or
  disappears because the code moved, its account stays readable as the account of something that
  no longer exists, reachable from the parts that took over its members; those parts say "not
  recorded" until work writes theirs.
- When a run starts, two things are recorded: the owner's own words, when whoever starts the run
  has them, and the goal text the run starts from, with who wrote it. A run starts without the
  owner's words; the page then says they were not given and never presents another's text as the
  owner's. When it ends, a closing account says what of the goal was planned, what was delivered, and what
  was dropped or changed on the way.
- The project holds one short account of what the whole system is and what its main parts are, kept
  current by the runs that change it.
- An account is part of the work it describes. Review reads it with the change, a reviewer's
  disagreement is a finding like any other, and work with no account or a rejected one does not
  land. This holds in every project. So an account the page shows as "reviewed with the work" has
  been checked by someone other than its author. One written outside review (by the owner, by a run
  that died, or in a project whose workflow declares no review) says "not reviewed".
- Each account says who wrote it and when. The owner can correct any of them. When a later run
  changes the part, it writes the new account from the one that stands; the newest stands, every
  earlier version stays readable, and a run that revised the owner's words says so in its closing
  account.
- Accounts are part of the project's memory. Agents are given them and can look them up as they
  are decisions and lessons, the page shows which agents received which account, and an owner's
  correction reaches later agents as a ruling does.
- Nothing is described by setting rigger up. In an existing project the accounts say "not recorded"
  until work reaches a part, or until the owner gives rigger the goal of describing the system or a
  part of it, which is work like any other.

**The facts of a run that today leave only traces.** That a run ended, and how. That the driver
stopped and started again. The workflow the run was started with. What each agent was given from
the project's memory and what it looked up. Every search of the code's text an agent runs, with what
it typed. Which records an agent says it acted on. Who acted: the owner at the page, the
orchestrator (which says who it is), or someone at the terminal.

**A question about the goal.** An agent or the orchestrator can ask the owner a question, with the
choices, what each leads to and a recommendation. Only the piece of work that asked waits for the
answer. The owner answers with a choice or in their own words.

For anything done before these were recorded, the page says "not recorded at that time". It never
shows a zero, a blank or a guess in their place, and "none" always means none.

**Two kinds of decision.** A decision about the system (what it is, how it must behave, what was
ruled) is the project's memory. An agent's working note about the process of a run belongs to that
run and is read there. From now on the writer says which kind it is. Decisions recorded before that
are shown as a third group, "kind not recorded"; they still appear on the parts they name, under
that heading, are still given to agents as today, and are kept like the memory. The owner can move
any record between the groups.

**The memory outlives the run.** Decisions about the system, lessons, findings and the owner's own
rulings stay in the project's memory when the run they came from is archived or cleared, and agents
go on being given them. So do the accounts of parts, the owner's answers, and the record of which
agents received which record. They keep the run's name and say its record was cleared. Agents are
never given something the owner cannot read. Clearing a run removes its detail: its story, its working
notes, its agents' sessions, and its checks and reviews. What stays readable when the run is opened
is its goal, its closing account, its ending, its pieces' accounts and its cost, with each removed
part saying it was cleared. Sessions are kept for every run until then. Figures over a span of runs
leave a cleared run out and say how many they left out.

## The questions a person can answer on it

### 1. What is my system?

- I can read, in a few sentences, what the whole system is and what its main parts are, and read
  earlier versions of that account to see how it has changed.
- I can see the codebase as a map I can read, grouped by what the code is for, by file, and by
  concept. It describes the main line as it is on this machine, names that state, and says when the
  files on disk differ from it. It exists whether or not a run has ever happened. A run's work that
  is not yet merged is marked on the parts it changes until it is merged or the run is cleared.
  Files the map cannot read into are still on it as files, and counted.
- For any part I can read what it is for: its account, with author and date, whether it was
  reviewed with the work, and how the part has changed since: how many changes came with the
  account confirmed as still true, and how many were made with nobody looking at it again (by
  hand, or before this was recorded), each with its run where it had one. The
  account of a group, a concept or the whole system says instead how many of the parts beneath it
  have changed since it was written, out of how many. Where nothing is recorded the page says so,
  and I can see what share of my files and groups are undescribed.
- For any part I can see everything in it, what it uses and what uses it (the two directions told
  apart), and which tests exercise it. "Exercise" means the test refers to it through the code; the
  page does not claim a test passed unless a recorded check says so. I can see which parts no test
  exercises. A list cut short says how many of how many, and I can reach the rest.
- I can see how strongly two parts depend on each other, in each direction, and the actual uses
  that make it up.
- I can find a part by asking in my own words ("where are failed payments handled?"). I get the
  parts that fit best, each with its account, and "nothing fits well" when that is the case. The
  page does not write an answer of its own.
- For any part I can see its history: which runs changed it, what each set out to do, and when it
  was changed outside any run.
- I always know how much I am not seeing: tests are hidden unless I show them, with a count; what
  the map does not draw is counted.

### 2. Why is it the way it is, and what has the project learned?

- For any part I can read the decisions about the system, the lessons and the findings that name it
  or anything inside it, each with its run and date. A record made outside a run says so. A record
  whose run was never stamped says "run not recorded".
- I can read all of the project's memory in one place and narrow it by part of the code, by run and
  by kind. What an agent starting now would be given comes first; what is historical is marked and
  one step further. A record that names no part of the code is found here, under "about no
  particular part".
- A decision that a later one replaced is shown as replaced wherever it appears and leads to its
  latest replacement, with the steps between. A finding that review refuted or that was later fixed
  still appears, marked so.
- I can see knowledge passing. For an agent: what it was given before it started, what it looked up
  while working, and which of those it says it acted on. For a record: which later agents received
  it. The page shows these beside the work. It does not itself claim that a record changed what an
  agent did. "Given to nobody yet" is said in words.
- I can correct the memory from the page: replace a decision with my own ruling, withdraw a lesson,
  or mark a finding wrong. Mine are shown as mine. Marking a finding wrong corrects the memory; a
  ruling already made on a piece of work stands, and the next review of that work does not count
  the finding. A withdrawn or replaced record stays visible,
  marked so, and I can reverse my own act the same way. Agents that start afterwards work under my
  ruling. The page names the agents still working that started before it; they are not interrupted,
  and their work is reviewed under the new ruling. It also lists the work that landed under the
  decision I replaced. It does not judge whether that work now breaks my ruling.

### 3. What happened?

- I can open any run of the project, not only the latest, from a list that says for each what it
  set out to do, when, and how it ended. Endings a person can tell apart: its work is on the main
  line; landed, not merged; landed, merge not known; stopped with work unfinished; handed to a
  person and never resumed; replaced by another run; held, by whom and since when; waiting for the owner since
  a given time; no sign of life since a given time. A run that ended in parts says the numbers
  ("3 of 5 pieces on the main line, 2 unfinished"). When more than one fits, the latest fact stands
  and the story holds the rest. The page recognises a run's
  work on the main line however it got there. It does not follow whether merged work was later taken
  out; a part's history shows that. An archived run opens like any other. A cleared run stays on
  the list and says cleared.
- For a run I first read a short account: what I asked for, what was planned from it, and what I
  got, with what was dropped or changed on the way. A run that died without one says "no closing
  account was written" over the recorded facts.
- Then, as far down as I want, the story in order, in words: what was planned; each piece of work
  starting and landing; where it struggled (a check that failed, a review that rejected, attempts
  used); what changed its course (a hold, a release, a resume, each with who did it and the reason
  given or "no reason given"; the driver stopping and starting; a limit raised; a rule or decision
  changed mid-run; a quota running out; a question to the owner and its answer); how it ended.
  Routine progress is not in the story; it is read inside each agent's session. A run resumed after
  an ending keeps both endings in its story.
- I can step through a run's time. A step is one line of the story. At each step everything about
  that run is as it was then, its cost so far and its doubts included, and what did not exist yet is
  absent. The map and the project's memory do not go back: they stay as of now and say so. If new
  things happen while I am stepped back, I stay where I am, see that there is more, and can return
  to now. What needs me now still reaches me there, as now's.
- For each piece of work I can read its account, then what it changed in the code (the landed
  change, and each rejected attempt's), the checks it went through, the reviews and their arguments,
  the ruling, and each agent's session: what it was asked, what it did, what it answered. Where a
  session was cut, masked or is no longer held, it says so at that place.
- A run is drawn with the workflow it was started with. For a run from before that was recorded,
  the page draws the steps the run's own records show and says the workflow itself was not recorded.
- After a good ending I can still see what is doubtful in that run: findings that were raised and
  overruled, things put off, a check the project declares that did not run for a landed piece, and
  anything an agent recorded as not checked. The page infers no other doubt. One place lists what is still owed across all
  runs: each thing someone recorded as owed, by whom and why, until a later record closes it. I can
  close one from the page with my own ruling.
- I can see where development struggles: for each check and review, how often it ran and how often
  it failed, over the span I choose, so I can see better or worse over time; and every search of
  the code's text agents ran, with what they typed and, where they said it, what the project's
  memory had failed to answer. Counts from before searches were recorded are labelled "as reported
  by the agent".

### 4. What is happening now, and does it need me?

- Opening the page with nothing chosen shows every project on the machine: which are live, which
  need me, and what finished recently, a finished run not yet merged among them. With one project,
  I land in that project.
- I can see a live run drawn as the workflow the project declared, with each piece of work in its
  place and its state in the words rigger uses everywhere, each explained where I meet it. Two live
  runs in one project are both shown as live.
- A slow or stuck piece says who is dealing with it and since when: rigger, the orchestrator, or
  nobody yet. "Nobody yet" says the time at which it becomes mine: a time the project sets, or
  rigger's own when the project sets none, which the page says. It becomes mine at once when the
  orchestrator hands it to me on record.
- "Needs me" means: a hold recorded as one for a person; a question about the goal; something handed to me
  by the orchestrator, or left by everyone past that time. It does not mean a hold I placed myself (shown as held by me), a retry in
  progress, a quota that will return (the page says when), or anything being handled without me; those I can
  see, marked so. What needs me reaches me on every view of every project and at every screen
  width. It says what the question is, the choices, what each leads to, what happens if I do
  nothing, and what is recommended; where none of that was recorded it says so and offers what
  rigger can do for that kind of need.
- I can act from the page on what rigger itself can do: answer, release a hold, grant more
  attempts, resume, and hold a live run even when nothing asks me. A hold starts nothing new, lets
  working agents finish, and can be released. The page does the act, starts the work again where
  that is what the act means, shows the result, and says so when it failed or was already done. An
  action outside rigger (pushing a branch, opening a pull request) is shown as the command to run.
- I can look back at what I was asked and what I decided, apart from what the agents decided.
- I can see what a run cost: tokens, and money where it was recorded, said as "at least" with how
  many of the run's agents reported it when some did not. I can compare the cost of a piece of work
  with the project's usual. For a live run I see roughly when it will finish and what that rests
  on, or that there is nothing yet to base it on.
- I can see what is waiting: goals written down in the project that no run has delivered in full,
  each saying which runs took it up and how far they got, and what is owed. A goal written before
  that was recorded says "not recorded whether a run took this up". I read these here; starting
  work is done where goals are given.
- I can tell two projects of one name apart everywhere they are named, by where they are on disk.
  A project is on the list once rigger has been set up in it. One whose folder is gone says so.

### 5. Can I keep it, hand it on, and come back to it?

- I can save any run on record as one file that opens with no server and no network, shows that run
  in the console, and can be stepped through. It holds the run's story, accounts, reviews, changes
  and sessions, and the parts of the map and memory the run touched, as they were on the day of
  saving, which it says. Something it points to that is not in it is named and says "not in this
  copy".
- I can save the project's understanding the same way: the account of the system, the map, the
  accounts of its parts and the project's memory, as one file to hand to someone taking over.
- Before either file is written I am told what kinds of content it will hold, that sessions and code
  may be among them, and its size; I accept or cancel. Saving is the owner's act. What is masked on the page is masked in the
  file. Every view of a saved copy says it is one, of which project, saved when; nothing in it
  appears live, ages are fixed at the time of saving, and it cannot act. A part that needs the live
  dashboard says so in a sentence.
- Any place on the page (a part of the code, a record, a moment in a run) has an address I can keep
  and return to; it opens exactly there, and the same holds inside a saved copy. When what it
  pointed to is gone, the page names what it was and says so.

## What is true of every part of the page

- **One record.** Everything shown comes from rigger's one record; the page works out no version of
  its own. A figure on the page and in the terminal may differ only by the moment each describes,
  and each says its moment.
- **The project, not the machinery.** rigger's machinery appears where it explains what happened to
  the work, or what the work cost, and nowhere else.
- **It says how current it is.** Now, a past moment, or stopped updating are always told apart, and
  a page that stopped updating keeps what it had and says since when.
- **Empty, unknown and broken never look alike.** Nothing to show, not recorded, and could not be
  read each say so in words, the last with its reason. One unreadable part does not take the rest of
  the page with it.
- **No assumption about the project.** The page draws whatever workflow, checks and languages the
  project declared. A step the project does not declare is said to be not declared.
- **Words are explained where they are met,** and a control says what it does and what it will
  start, spend or lose, without needing a mouse.
- **Acting is safe.** Only the owner, at this machine, can act. Another web page, another account on
  the machine and a saved copy cannot. Another account on the machine can read everything on the
  page, and the page says so.
- **Usable at any width.** At a phone's width a person can see and act on what needs them and read
  the accounts and the story. The map and the workflow must be legible there, not fully workable.
- **Times** are shown in the reader's own zone and say so.
- **Simple.** A person who has never seen the page, asked the five questions above about a project
  they know, can answer each from the page without a manual. Anything that does not help answer one
  of them does not belong.
- **One page.** The old dashboard page goes; its address opens the console; old links to a project
  open that project. Data addresses nothing reads any more go with it.

## Out

Projects on another machine, and reaching the page from another machine. More than one owner, or a
guest account. Telling the owner something needs them when they are not looking at the page.
Starting, reordering or dropping work from the page, ending a run for good, and clearing a run:
those are done at the terminal. Editing code or specs from the page. Changing
the project's workflow. Noticing that two decisions contradict each other, or that existing code
breaks a ruling. What is released to the project's users: the page says what is on the main line
and claims nothing beyond it. A digest across several runs: the list of runs with their short
accounts, and the versions of the system's account, serve that.

## What already exists

A drawing of the console (`dashboard-mock/index.html`, its "Planned" side) with its views: the
fleet, the theater that draws the workflow, the plan, the courtroom of reviews, the briefing, the
agents and the knowledge map. That drawing is the visual language. This text decides what the
console must let a person find out; where the drawing does not answer one of the questions above,
it grows in its own idiom.
