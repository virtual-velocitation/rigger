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
  can follow, what it changed in what the system does, why, and what it was asked for and did not
  do. For work that changes nothing a person would notice, "the system behaves as before; this makes
  X easier to change" is a proper account. This account is always required.
- For each file the work changed, tests excepted, the agent gives one of these answers, and the page
  uses these words. It writes the file's account. It confirms "my change does not make this untrue".
  It says "this part of the account no longer holds", naming the part; that disputes the account
  once the work is merged. Where the file was there before the work and has no account yet, it says
  "I only know this part" and describes that part, or leaves it "not recorded" and says so; neither
  may replace an account that exists. Or, where the file itself says so, it answers "generated,
  nobody writes this". A file marked as written by nobody is not asked about again. Only silence
  about a file stops a landing.
- The account of a group of code or a concept is rewritten only when the work changes what that part
  is for; one that should have been rewritten and was not is a reviewer's finding, not a refusal.
  Functions and types are described by the comment the code itself carries; the page shows that
  comment as such.
- An account follows a file that is renamed. When a group or a concept splits, merges or
  disappears because the code moved, its account stays readable as the account of something that
  no longer exists, reachable from the parts that took over its members; those parts say "not
  recorded" until work writes theirs.
- When a run starts, two things are recorded: the owner's own words, when whoever starts the run has
  them, and the goal text the run starts from, with who wrote it. A run starts without the owner's
  words; the page then says they were not given and never presents another's text as the owner's.
- When a run ends, a closing account says what of the goal was planned, what was delivered, and what
  was dropped or changed on the way. It is written by someone who has the whole run in front of
  them: the orchestrator, or an agent given the goal, the plan and every piece's account. Someone
  other than its writer checks it against the owner's own words or, where none were given, against
  the goal text, and the page says which. Unchecked, it says "not reviewed". For a run of one piece,
  the piece's reviewed account serves, if it says what was asked and not done. An account written
  late says so. One written before the merge says "built and reviewed", never "on the main line".
- The project holds one short account of what the whole system is and what its main parts are, kept
  current by the runs that change it.
- An account is part of the work it describes. Review reads it with the change, a reviewer's
  disagreement is a finding like any other, and rigger does not land work whose account is missing
  or rejected. This holds in every project, and before a project's first run rigger says that
  reviewing accounts is part of what its reviewer will be asked. "Reviewed" always means checked by
  someone other than the author. One written outside review (by the owner, by a run that died, or in
  a project whose workflow declares no review) says "not reviewed", and why. Work landed by hand is
  not refused for want of an account; it shows as changes nobody looked at.
- An account travels with the change that wrote it. A part shows the account that reached the main
  line with its code, however it got there, a hand merge included. The account of a run that is not
  merged is shown as pending, marked with its run, and agents in a run are given their own run's
  version. When two runs rewrote one account, whoever merges the second reconciles them, as they do
  the code; an account combined at a merge says "not reviewed" and names both runs.
- Each account says who wrote it and when, and every earlier version stays readable. The owner can
  correct any of them. A correction comes with no code change, so it is the one exception: it stands
  until a later account is written with sight of it, or until the owner accepts the one shown beside
  it, which says "written before your correction". An account waiting beside a correction waits on
  that part and is not something that needs the owner. A run that revised the owner's words says so
  in its closing account. An account the owner wrote and a later reviewed run confirmed keeps the
  owner's name and date and adds which run confirmed it.
- Accounts are part of the project's memory. An agent is given the accounts of the parts it is
  changing and can look up the rest, as it can decisions and lessons; the page shows which agents
  received which account, and an owner's correction reaches later agents as a ruling does.
- An agent can say that an account it was given was wrong all along, with what it saw, whether or
  not its own change touches that part. It can record a question it asked of the memory and could
  not answer ("why does this retry only twice?"); "nothing was missing" is a respectable entry. An
  agent given an account is given the disputes and questions standing on that part too.
- Nothing is described by setting rigger up. In an existing project the accounts say "not recorded"
  until work writes one, or until the owner gives rigger the goal of describing the system or a part
  of it, which is work like any other.

**One home for what is understood.** Every plain-words account and every memory record is held in
the project's knowledge graph, attached to the part, run or goal it describes. The page, a lookup at
the terminal and what an agent is given all read the same thing there, and the page keeps no copy of
its own. A saved file is a copy taken out of the graph for someone who cannot reach it, never a
second home.

**The facts of a run that today leave only traces.** That a run ended, and how. That the driver
stopped and started again. The workflow the run was started with. What each agent was given from the
project's memory and what it looked up. Every search of the code's text an agent runs, with what it
typed: each is a place where the memory did not tell the agent what it needed. The orchestrator
reads that list at the terminal, and the page counts it. Which records an agent says it acted on,
meaning those that changed a choice it made. That one run replaces another. That the orchestrator
has taken a matter, what it is waiting for and by when. Who acted: the owner at the page, the
orchestrator, which acts at the terminal under its own name and never through the page, or someone
at the terminal.

**A question about the goal.** An agent or the orchestrator can ask a question about the goal, with
the choices, what each leads to and a recommendation. A doubt that a spec asks for the wrong thing
is a question of this kind. Like any dispute or question, an agent's goes to the orchestrator first.
The orchestrator answers it, or hands it to the owner at once when only the owner can know. If work
waits on it and nobody has taken it up, it becomes the owner's when its allowed time is up, like any
other matter. The orchestrator's own question about the goal goes to the owner. Only the piece of
work that asked waits for the answer. The owner answers with a choice, with "I don't know", or in
their own words; "leave that out" is an answer, and the piece goes on without it.

**A meeting on a spec.** When a spec is refined, the people who will build, test, use and work under
it are seated and talk it through with its author. They talk to each other through rigger: a
participant speaks by sending what it says through rigger, the others hear it through rigger, and it
is on record the moment it is said. Nothing is copied in from somewhere else afterwards, and a
conversation held outside rigger is not a meeting the page can show. An agent at work hears the same
way what its peers have decided when it touches that agent's parts. rigger records who was seated
and in which seat, each remark in order with who made it, each settlement the author gave, and which
points changed the text and where. A meeting held in a run belongs to that run. One held before any
run concerns a goal, so it belongs to the goal.

For anything done before these were recorded, the page says "not recorded at that time". It never
shows a zero, a blank or a guess in their place, and "none" always means none.

**Two kinds of decision.** A decision about the system (what it is, how it must behave, what was
ruled) is the project's memory. Like a lesson or a finding, it is written in plain words, with the
reason and what was turned down, or says "no reason recorded" or "no alternative considered". An
agent's working note about the process of a run is not asked for that. It belongs to its run, is
read there, and is given to later agents of the same run only; that is a change from today. From now
on the writer says which kind it is. Decisions recorded before that are a third group, "kind not
recorded": they still appear under that heading on the parts they name, are given to agents as
today, and are kept like the memory. The owner can move any record between the groups.

**The memory outlives the run.** Decisions about the system, lessons, findings and the owner's own
rulings stay in the project's memory when the run they came from is archived, and agents go on being
given them. So do the accounts of parts, the owner's answers, and the record of which agents
received which record. They keep the run's name. Agents are never given something the owner cannot
read. Archiving earlier runs is the one act there is for putting them away, and an archived run
opens like any other. If the archive is missing or unreadable, the page says it could not be read.

**An agent's session and the record are two things.** A session is the agent's own working history.
It is kept, through archiving and after a run is torn down, which is new behaviour, and is not
removed automatically. Compaction keeps it small and current, the way a long session already is, and
rigger says how much space sessions take. The page, stepping through a run and following a meeting
never read a session. They read the record. What an agent said or did can be submitted to the
record. Once there it is a record, no longer the agent's history, and it never changes: not when the
session is compacted, continued or removed. So what the owner can replay of a run or a meeting is
what was put on record at the time, and where nothing was, the page says so.

Agents are told before they start that what they print is kept, and may be put on record and shared.
An agent that notices it printed a secret can say so, without repeating it, where the owner will see
it. The one thing that ever leaves the record is text the owner strikes.

## The questions a person can answer on it

Each question opens with what is seen first, before the owner asks for anything. Apart from what
needs the owner or is shown to them when it arrives, every other thing in this text is reached by
asking.

### 1. What is my system?

- First I see a short account, in a few sentences, of what the whole system is and what its main
  parts are, or "nobody has described this yet; you can ask for that" with how many files there are
  in which languages. Then the map. I can read earlier versions of that account to see how it has
  changed.
- I can see the codebase as a map I can read, grouped by what the code is for, by concept, or by
  file. Grouped by file, it shows the files and which of them call or refer to each other. There is
  no view by folders. It describes the main line as it is on this machine, names that state, and
  says when the files on disk differ from it. It exists whether or not a run has ever happened. An
  unmerged run's work is marked on the parts it changes, and a new file from it is drawn as a
  pending part, marked with the run. These stay on the map until the work is found on the main line,
  the run is replaced, I answer "I don't want this", or the orchestrator or I say "this is already
  merged"; after that they are read in the run only. Files the map cannot read into are still on it
  as files, and counted. The map marks the hubs: the few parts that very many others depend on.
- For any part I can read what it is for: its account. The account's first line answers "can I
  believe this?": "reviewed with the work", "reviewed, changed since", or "not reviewed, and why",
  always with the date it was last reviewed if it ever was. That line also says when the account is
  disputed, naming the part of it that no longer holds where the agent said so, or was written
  knowing only part. When several are true, disputed comes first, then knowing only part, then
  changed since. "Changed since" counts only changes made with nobody looking at the account. For a
  group, a concept or the whole system the first line says how many of the parts beneath it have
  changed since it was written ("40 of 50 parts changed since"), those whose own accounts were
  confirmed included; the count starts again only when its own account is written again.
- After "this is already merged", the part shows that run's new account, reading "reviewed; the
  owner says it was merged, perhaps in altered form", or the orchestrator where it was the one who
  said so.
- Everything else about an account is a step further in: its author and date, any pending account
  with its run, and how many changes came with "my change does not make this untrue" and how many
  with nobody looking at the account (by hand, or before this was recorded), each with its run where
  it had one. Where an agent left a file "not recorded", I can go from there to the piece of work
  that changed it and read what it did and why.
- Work rigger builds always has its purpose on record, so only code that was there before rigger
  described it can lack one. Such code reads "nobody has said what this is for", never a borrowed
  name that sounds like a purpose, and the map says how much of it there is. I can ask for it to be
  described; that is a goal like any other, and starts no work from the page. I can also see what
  share of my files and groups are undescribed. That share leaves out tests, and files written by
  nobody (lock files, generated files), and says how many of those. I can mark such files myself;
  the page never asks me to. A file whose account is not reviewed, or that has changed since, counts
  as described. Beside the share is one tally of the accounts that are disputed, not reviewed, or
  written knowing only part.
- An account that an agent says was wrong all along is shown as disputed at once, with what the
  agent saw. When a change not yet merged makes part of an account untrue, the doubt stays with that
  work and reaches the part when the work is merged. A dispute ends with a new reviewed account or a
  recorded answer that the old one stands, and the ending says whether it was wrong all along, or
  true until the code changed.
- A question stays on the part it concerns with its date ("asked in March, nobody has answered"). I
  can ask for any part to be looked at again: that is recorded as such a question, starts no work
  from the page, and I am told if nobody has taken it up. Disputes and questions go to the
  orchestrator first. One becomes mine at once when the orchestrator says only I can know, or when
  its allowed time is up if work waits on it and nobody has taken it up. One that no work waits on
  never becomes mine by time. My answer goes into the memory. "I don't know" is an answer I can
  give, and the part then says so.
- For any part I can see everything in it, what it uses and what uses it (the two directions told
  apart), and which tests exercise it. "Exercise" means the test refers to it through the code; the
  page does not claim a test passed unless a recorded check says so. I can see which parts no test
  exercises. A list cut short says how many of how many, and I can reach the rest. A member shared
  by several concepts shows under each, marked as shared.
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

- First I see the rulings in force, newest first, or "nothing learned yet; this fills as work is
  done".
- For any part I can read the decisions about the system, the lessons and the findings that name it
  or anything inside it, each with its run and date. A record made outside a run says so. A record
  whose run was never stamped says "run not recorded".
- I can read all of the project's memory in one place and narrow it by part of the code, by run and
  by kind. It holds everything still in force; what is historical is marked and one step further. A
  record that names no part of the code is found here, under "about no particular part".
- A decision that a later one replaced is shown as replaced wherever it appears and leads to its
  latest replacement, with the steps between. A finding that review refuted or that was later fixed
  still appears, marked so.
- I can see knowledge passing. For an agent, on that agent's own page: what it was actually given
  before it started, what it looked up while working, and which of those it says it acted on,
  meaning those that changed a choice it made. A record cut from its list to fit a budget was not
  given. For a record: which later agents received it. The page shows these beside the work. It does
  not itself claim that a record changed what an agent did. "Given to nobody yet" is said in words.
- I can correct the memory from the page: replace a decision with my own ruling, withdraw a lesson,
  or mark a finding wrong. These are shown as "recorded as yours". Marking a finding wrong corrects
  the memory; a ruling already made on a piece of work stands, and the next review of that work does
  not count the finding. A withdrawn or replaced record stays visible, marked so, and I can reverse
  an act recorded as mine the same way. Agents that start afterwards work under my ruling. The page
  names the agents still working that started before it; they are not interrupted, and their work is
  reviewed under the new ruling. It also lists the work that landed under the decision I replaced or
  the ruling I reversed: on top, work whose agent "says it acted on this"; then, as a count I can
  open, work whose agent "was given this; nothing says it was used". The page says that neither
  means the work is now wrong. For work from before this was recorded, it says that it cannot be
  told.
- I can strike text from the record, such as a password an agent printed, giving a reason. It goes
  from everywhere rigger holds it: what agents put on record, their sessions, the feed, what was
  typed in a search, a record that quoted it, earlier versions, archived runs, and what agents are
  given. What remains says text was removed, by whom, when and why.
- Before and after a strike the page says, first of all, to change the password. Then it says that a
  strike cannot be undone; how many places the text is removed from, and that other forms of it may
  remain; that files already saved, the project's own code history and other copies outside rigger
  are not reached; and that agents may already have been given it and may write it again.
- Struck text reads "text removed" wherever the page, or a file saved afterwards, shows the
  project's code: every change, today's code and its comments. The page says that the project's own
  history still has it and, where it is still in today's code, that agents working there will go on
  reading it.

### 3. What happened?

- First I see the latest run, what I asked for and what came of it, or "no runs yet".
- I can open any run of the project, not only the latest, from a list that says for each what it set
  out to do, when, and how it ended or stands: found on the main line, and when; not found on the
  main line; cannot tell yet; stopped with work unfinished; replaced, and by which run; held, by
  whom and since when; waiting for the owner since a given time, with who handed it over and why; no
  sign of life since a given time. A run in parts says the numbers ("3 of 5 pieces found on the main
  line, 2 unfinished").
- A run is replaced only when someone says so, when starting the later run or afterwards; never
  because another run is newer or shares its goal.
- A run is live while it shows signs of life, is held, or is waiting for an answer. One with no sign
  of life is not called live. It reads "no sign of life since 02:10" and never drops out of sight by
  age.
- The page looks for a run's work on the main line and says what it knows: "found on the main line
  on 3 March", and that nobody has looked since whether it is still there. Work once found stays
  found: the page does not track removals, and a part's history shows them. Otherwise it says "not
  found on the main line; it may have been merged in altered form", with when this machine's main
  line was last brought up to date, and promises nothing more. Where the main line is also kept
  somewhere else, and this machine's has not been brought up to date since the run ended, the run
  reads "cannot tell yet, last updated" and when. A project whose only main line is on this machine
  always knows.
- A hold and a silent driver are both shown ("held for quota until 15:00" and "no sign of the driver
  since 13:20"). Otherwise, when more than one of these fits, the latest fact stands and the story
  holds the rest. A run with one piece waiting for me while others work says a piece is waiting. For
  a run from before landings were recorded, the page says "not recorded".
- For a run I first read a short account: what I asked for, what was planned from it, and what I
  got, with what was dropped or changed on the way. A run that died without one says "no closing
  account was written" over the recorded facts.
- I can see that several runs came from one sentence of mine, what came of it altogether, and what
  the orchestrator added.
- Then, as far down as I want, the story in order, in words: what was planned; each piece of work
  starting and landing; where it struggled (a check that failed, a review that rejected, attempts
  used); what changed its course (a hold, a release, a resume, each with who did it and the reason
  given or "no reason given"; the driver stopping and starting; a limit raised; a rule or decision
  changed mid-run; a quota running out; a question about the goal, its answer and who gave it); how
  it ended. Routine progress is not in the story; it is read in the feed. A run resumed after an
  ending keeps both endings in its story.
- I can read a run's feed: everything recorded in the run, in order, as one list that I can read
  down and narrow to what I am looking for. The story is the short account, the feed is the whole
  list, and stepping through the run shows how things stood at each moment of it.
- I can step through a run's time. At the moment I choose, every view of that run shows as it stood
  then: the plan, the work in progress, the reviews, each piece's account, the cost so far and the
  doubts. What had not happened yet is absent. What I see is what was put on record then; where
  nothing was, the page says so. Stepping is there so that I can see how decisions were reached and
  how the work evolved, which the story is too short to show and the feed only lists. The map, the
  accounts and the memory that are not part of a run show today, and say so. If new things happen
  while I am stepped back, I stay where I am, see that there is more, and can return to now. What
  needs me now still reaches me there.
- I can follow a meeting on a spec as it happens, and read it afterwards. The page is a window on
  the conversation the participants are having through rigger, so what one says shows as it is said,
  or as near to that as can be, with no reload. When the page cannot keep up, it says how far behind
  it is. Following a meeting lets me see how a decision was reached and who it was weighed against.
  Each settled point opens the place in the spec that it changed. A meeting that belongs to a run is
  in that run's feed and can be stepped through like any other part of it; one held before any run
  is read on its goal.
- The Conference room is the view where I do that. It lists every meeting held on a spec of the
  project and every one in which a run's piece was reviewed, as one list, the open ones first and then
  the last spoken in, and says of each how it stands: open, settled or closed by its author, and a
  piece's also approved or sent back by the decider, failed and why, or left because its run has ended.
  A run is one entry, and each of its pieces one line in it, with how its last meeting stands and a link
  to each attempt before it. A run with an open meeting, and the one I am reading in, stand unfolded;
  any other is one line that I open, and what I opened or closed stays as I left it while I read on.
  Beside the list I read one meeting whole: every message in order,
  with who said it and when, what was asked of me and what I decided, where the text changed, the
  error an agent was lost to where it is on record, and where the meeting ended. The decisions made in it
  stand beside it, and each leads to the message that made it, which names the agents whose last word was
  still open then and leads to what they said. A message an orchestrator sent the others while the meeting
  was in progress stands in it too where it is labelled with that spec or answers one that stands there,
  marked as not given to the agents. What is recorded while I read appears by itself: at the last message
  I am kept there, and further up I am not moved and am told that there is more. When the record cannot be
  read, what I was reading stays, with since when and why. Stepped back to a moment, the room shows the
  meetings as they stood then and nothing later. Each meeting and each
  message has an address I can keep. Where it is not on record who made a message, the room says so, and
  it says that a meeting from before turns were recorded is not listed, nor a piece whose reviewers held
  no meeting.
- A piece's meeting reads as a spec's does. Among what its reviewers and its builder said I see each
  change the builder made, by its commit, with every check that ran on it and what a failed one said, and
  the decider's ruling, whole, which stands among the decisions. What an agent decided or asked leads to
  the turn it did so in. Each attempt is a meeting of its own, under the number `rigger status` gives it.
- The Messages view is where I read what agents and orchestrators say to each other outside a meeting, and
  in one. Every message on the record is there in the order it was sent, whole, with who sent it, what it
  is about and when. I can tell an orchestrator's, an agent's, rigger's own and my own word that was passed
  on apart without reading what they say, and what rigger said several times over takes one row until I
  open it. From an ask I get to its answer and back, and one that nobody answered, that was withdrawn or
  that a decision closed says so. One that was said in a spec's meeting leads to its place there. Every
  question that was asked stands among them where it was first asked, an agent's with its role, its piece and
  its run, in the words and with the choices it was last stated in, and so does each answer to it, with who gave
  it. A question leads to its answers, names the one that stands or says that it is open, and leads to its place
  in each meeting it stands in; an answer leads to its question. Each has an address I can keep. Where there are more than are shown, I am told how many lie on either side and can
  go on to them. What is said while I read the newest appears by itself: at the last message I am kept there,
  and further up I am not moved and am told that there is more. At an older message I opened by its address I
  am left alone, and only the count of newer ones grows. An ask I can see changes as it is answered, withdrawn
  or closed, and a question as it is stated again or answered and as a meeting on its spec begins. When the
  record cannot be read, what I was reading stays, with since when and why. Stepped back to a moment, the view shows what had been said by then and nothing later.
- For each piece of work I can read its account, then what it changed in the code (the landed
  change, and each rejected attempt's), the checks it went through, the reviews and their arguments,
  the ruling, what the piece cost, and what each agent put on record: what it was asked, what it
  did, what it answered. Each argument, the ruling, and what each attempt ran into is given in a
  plain sentence, with the detail a step further in. A review or ruling shows what was known when it
  was made.
- Where what an agent put on record was cut, masked or struck, it says so at that place, and where
  nothing was put on record, the page says that. rigger masks its own credentials there (the agent's
  token and the store's connection string) and nothing else; it does not find or remove other
  secrets an agent printed.
- A run is drawn with the workflow it was started with. For a run from before that was recorded,
  the page draws the steps the run's own records show and says the workflow itself was not recorded.
- After a good ending I can still see what is doubtful in that run: findings that were raised and
  overruled, things put off, a check the project declares that did not run for a landed piece, and
  anything an agent recorded as not checked. The page infers no other doubt. One place lists what is
  still owed across all runs: each thing someone recorded as owed, by whom and why, until a later
  record closes it. I can close one from the page with my own ruling.
- I can see where development struggles, for one run or across the runs in a span I choose, so I can
  see better or worse over time. For each check and review: how often it ran and how often it
  failed. How much of the work passed review at its first attempt, which tells me how often work
  comes out right without being done again. How much of it was handed to a person, which tells me
  how often the agents could not finish by themselves. And how many times agents fell back from the
  memory to searching the code's text, which tells me how often the memory did not give them what
  they needed. Each share says how many of how many. Counts from before searches were recorded are
  labelled "as reported by the agent".

### 4. What is happening now, and does it need me?

- First I see "nothing needs you", or what does. Beside "nothing needs you" is one count, "from
  before this was recorded".
- Opening the page with nothing chosen shows every project on the machine: which are live, which
  need me, and what finished in the last seven days, finished work not found on the main line among
  it. With one project, I land in that project. Inside a project I land on the live run; when two
  are live, on the list of runs, live ones on top; when none is, on the system's account. Above any
  of these is each run with no sign of life, with who has it ("the orchestrator has it until 17:00",
  or "nobody yet; yours at 14:40"), until someone settles it. "Nothing needs you" stands until it is
  mine.
- I can see a live run drawn as the workflow the project declared, with each piece of work in its
  place and its state in the words rigger uses everywhere, each explained where I meet it.
- Work that has stopped or gone quiet, anything waiting, and finished work not merged is a matter.
  It says who has it (rigger, the orchestrator, or nobody yet), when they last acted, and when it
  becomes mine. A replaced run is not a matter. The page does not claim that work is stuck. It says
  what is known, against a number that is the project's or rigger's own, and says which: "nothing
  recorded since 13:20; the agent still shows signs of life".
- There are two allowed times: a long one for finished work waiting to be merged, and a short one
  for every other matter. Each is a number the project sets, or rigger's own, and the page says
  which. A quiet agent that still shows signs of life is the orchestrator's to look at, and becomes
  mine only at the long time, if nobody has taken it. When nobody has taken a matter, the time runs
  from when the trouble began; for work gone quiet that is the last recorded sign of it, for a
  quota, when the quota came back and nothing resumed, and for work not found on the main line, when
  that could first be told. When the time is up the matter is mine. rigger's own retries restart
  nothing: they are bounded by the attempt limit, and a piece that runs out of attempts is "nobody
  yet" with its time, not mine at once. A gate failed at a run's end is a matter of its run, as a
  piece out of attempts is.
- The orchestrator takes a matter by saying what it is waiting for and by when, and I read that:
  "the orchestrator, waiting on checks, expects it by 17:00". If it gives no time, the allowed time
  applies. Only an act about that matter renews the claim, and a renewal says what is different this
  time. When the claim lapses the matter is mine at that moment, with no second period, and it is
  mine at once when the orchestrator hands it to me on record. If the orchestrator takes a matter
  back after its time, I see that it has.
- If the orchestrator names a time beyond the allowed one, or keeps a matter past it by renewing, I
  am told at once, with its reason, what it tried and what changed. It keeps the matter, which stays
  in my sight until it is settled.
- A hold typed at the terminal with no name reads "held at the terminal, no name given" and goes the
  same way: nobody yet, then mine.
- What reaches me is told by cause first, then by run. Several runs stopped for one recorded reason
  are one line with the runs under it, and one stopped run is one matter, not one for each of its
  pieces. Where no cause is recorded the runs are listed and nothing is guessed. The orchestrator
  can take a whole stop at once.
- Bringing this machine's main line up to date is the orchestrator's job, and doing it never touches
  files I am changing. Finished work that reads "cannot tell yet" is not a matter run by run. If
  nobody brings the machine up to date, that is one matter for the whole project, mine after the
  long time: "this machine's main line was last updated Tuesday; four finished runs can't be told
  until it is".
- The orchestrator has the same list at the terminal, and hears whatever I answer or correct.
- "Needs me" means a matter that is mine, and only that breaks "nothing needs you". Some are mine
  from the start: a hold recorded as one for a person, the orchestrator's own question about the
  goal, and anything the orchestrator handed to me, a dispute or question included. The rest are
  mine because their time ran out. Among those are a question that work waits on and nobody took up,
  and finished work not found on the main line, which reads "ready to merge" with the command to run
  and the caution that it may have been merged in altered form. "Needs me" does not mean a hold I
  placed myself (shown as held by me), a retry in progress, a quota that will return (the page says
  when), or anything being handled without me; those I can see, marked so.
- Some things are shown to me without needing me. A strike or a newly allowed browser recorded as
  mine stays until I answer "it was mine" or "that wasn't me". Rulings and answers recorded as mine,
  and an agent's word that it printed a secret, are shown once when they arrive and then go quiet.
- Those two answers sit beside anything recorded as mine. "That wasn't me" tells me plainly that
  someone may be acting as me, and tells the orchestrator. A denied ruling is reversed, and agents
  working under it are told. A denied browser is shut out; I see what was recorded from it, and that
  what it read is not undone. A denied strike brings nothing back: the page says where it was, when,
  how much and the reason given.
- Some things are counted and never press me: goals for me to close, open questions on a part, and
  what is "from before this was recorded".
- What needs me reaches me on every view of every project and at every screen width. It says what
  the question is, the choices, what each leads to, what happens if I do nothing, and what is
  recommended; where none of that was recorded it says so and offers what rigger can do for that
  kind of need.
- A piece that is mine only because its time ran out says that nobody has looked into it and that
  there is no recommendation. It says what was asked, what each attempt ran into, whether they
  failed the same way, and what more attempts would spend. For a piece out of attempts the page also
  shows how to drop it at the terminal.
- To any matter that is mine I can answer "not now", with a note. That silences it on every view
  until something new happens to the matter itself (a new failure, a new question, new work
  landing), not because time passed, and it touches nothing else. The page then reads "nothing new
  needs you; one you put off". If I say it to a question, the page says the piece that asked is
  still waiting.
- To unmerged work nobody is still doing, whether finished or left by a run that died, I can answer
  "I don't want this". That stays no until I reverse it and takes the work's marks off the map, and
  the page asks me there whether I still want the goal. It is never an answer to a question or a
  hold.
- To finished work I can also answer "this is already merged". It shows as my word, takes the marks
  off the map and stops the asking. The page asks me there whether the goal is delivered; it never
  assumes so. The orchestrator can say "this is already merged" too, when it knows. That shows as
  its word, I am not asked, I can reverse it, and the goal leaves the list only as the goal rules
  below say.
- In a project with history, anything these rules would make waiting or mine, but that belongs to a
  run already over, or a goal written, before this was recorded, is in one counted group, "from
  before this was recorded". Each leaves the count when I open it. I can close it, and it never
  needs me. A run still live on that day keeps its holds as they were recorded, and those for a
  person reach me.
- I can act from the page on what rigger can do: answer, release a hold, grant more attempts,
  resume, push a branch, open a pull request, and hold a live run even when nothing asks me. A hold
  starts nothing new, lets working agents finish, and can be released. The page does the act, shows
  the result, and says so when it failed or was already done. Answering, releasing a hold and
  granting attempts start the work again when the driver is gone, as resume does. While any hold is
  open, whoever placed it, these acts are recorded and the page says the run stays held and whose
  hold keeps it so.
- I can look back at what I was asked and what is recorded as my decision, apart from what the
  agents decided.
- I can see what a run cost: tokens, and money where it was recorded, said as "at least" with how
  many of the run's agents reported it when some did not. Beside it, each piece of work shows its
  own cost: the tokens spent on that piece. For a live run I see roughly when it will finish and
  what that rests on, or that there is nothing yet to base it on.
- I can see what is waiting: goals not yet delivered in full, each saying which runs took it up and
  how far they got, and what is owed. A goal is a spec file in the project or the goal text a run
  was started from. It waits until all of it is found on the main line, or said to be already
  merged, and a closing account that someone checked says so, or until I say it is delivered or
  close it. Nothing an agent drops removes it: the run reads "delivered, with X not done" and the
  goal stays waiting for the rest.
- A goal delivered across several runs leaves the list naming them, and I can put it back. A goal
  whose work was finished by hand, or by runs with a closing account missing or not checked, stays
  in the counted list with what is known and that question to me beside it, until I close it. It
  never breaks "nothing needs you". For a spec from before this was recorded, the page says which
  run took it up and that delivery in full was not recorded.
- I can close a goal, with my reason. That takes it off the waiting list, can be reversed, and stops
  no run. It does not silence finished work that exists. Starting work is done where goals are
  given.
- I can tell two projects of one name apart everywhere they are named, by where they are on disk,
  and the page says which store each is read from. A project is on the list once rigger has been set
  up in it. One whose folder is gone says so.

### 5. Can I keep it, hand it on, and come back to it?

- Nothing about keeping or handing on is shown until I ask for it.
- I can save any run on record as one file that opens with no server and no network, shows that run
  in the console, and can be stepped through. It holds the run's story, feed, accounts, reviews and
  changes, the short account of the whole system, the parts it changed, the records it made, the
  records its agents were given, and any meeting that belongs to it. It tells apart what the agents
  were given then from what is true on the day of saving, and says that day. What its agents only
  looked up, and anything else it points to that is not in it, is named and says "not in this copy".
- I can save a run with or without the record of what its agents said and did. Where that was left
  out by choice, the file says so at each place it is referred to.
- I can save the project's understanding the same way: the account of the system, the map, the
  accounts of its parts and the project's memory, with what I last asked for and what came of it,
  the list of runs with their short accounts and doubts, what is owed, the goals waiting with the
  meetings held on them, which show how what is waiting was decided, the unmerged work in flight,
  and what I put off, refused or never answered, as one file to hand to someone taking over.
- Before either file is written I am told its size and what kinds of content it will hold, naming
  the list of runs, the meetings and what I put off, refused or never answered where it carries
  them; that nobody has checked it for secrets; and that rigger masks only its own credentials. I
  accept or cancel. The file itself also says what kinds of content it holds and that nobody checked
  it for secrets, with or without the record of what agents said and did. What is masked on the page
  is masked in the file.
- Every view of a saved copy says it is one, of which project, saved when; nothing in it appears to
  be happening now, ages are fixed at the time of saving, and it cannot act. A run that was live
  then says it had not ended. It names the owner and never says "you" or "me". Whatever was waiting,
  expected or ready to merge reads as the owner's position on that date. An account's first line
  reads "as of the day of saving". An act recorded as the owner's names them and carries the same
  caution as on the page; one the owner denied says so. A part that needs the dashboard itself says
  so in a sentence.
- Any place on the page (a part of the code, a record, a line of a run's story, a moment in a run)
  has an address I can keep, share and return to; it opens exactly there, and the same holds inside
  a saved copy. When what it pointed to is gone, the page names what it was and says so.

## What is true of every part of the page

- **One record.** Everything shown comes from rigger's one record; the page works out no version of
  its own. A figure on the page and in the terminal may differ only by the moment each describes,
  and each says its moment.
- **The project, not the machinery.** rigger's machinery appears where it explains what happened to
  the work, or what the work cost, and nowhere else.
- **It says how current it is.** Now, a past moment of a run, or stopped updating are always told
  apart, and a page that stopped updating keeps what it had and says since when.
- **Empty, unknown and broken never look alike.** Nothing to show, not recorded, and could not be
  read each say so in words, the last with its reason. One unreadable part does not take the rest of
  the page with it.
- **No assumption about the project.** The page draws whatever workflow, checks and languages the
  project declared. A step the project does not declare is said to be not declared.
- **Words are explained where they are met,** and a control says what it does and what it will
  start, spend or lose, without needing a mouse.
- **Acting is safe, and the page does not overstate it.** Acting is done in a browser the owner has
  allowed, at this machine. The page says that other accounts and other web pages are kept out, and
  that the owner's own agents, which run under the owner's account, are discouraged and not
  prevented. So an act shown as the owner's reads "recorded as yours". A saved copy cannot act.
- **Who can read.** Nothing about a project is shown except in a browser the owner has allowed. A
  browser not yet allowed says only that a dashboard is here, that it shows nothing on purpose, and
  how the owner allows it.
- **Usable at any width.** At a phone's width a person can see and act on what needs them and read
  the accounts and the story. The map and the workflow must be legible there, not fully workable.
- **Times** are shown in the reader's own zone and say so.
- **Simple.** After half an hour with the page, without opening code and without a manual, an owner
  can say what the system does and its main parts; for one part someone else picks, what it is for,
  what depends on it, and one decision that shaped it and why; what they last asked for, what they
  got and what was left out; whether anything needs them; and what is not known or not checked.
  After half an hour with only the saved file of the project's understanding, a stranger to the
  project can say the same as of the day of saving, and also what is owed, waiting and unmerged.
  Saying something wrong with confidence is a worse failure than saying "it told me that is not
  recorded". Anything that does not help answer one of the five questions does not belong.
- **One page.** The old dashboard page goes; its address opens the console; old links to a project
  open that project. Data addresses nothing reads any more go with it.

## Out

Projects on another machine, and reaching the page from another machine. More than one owner, or a
guest account. Telling the owner something needs them when they are not looking at the page.
Starting, reordering or dropping work from the page: those are done at the terminal. (Closing a goal
only takes it off the waiting list, and "I don't want this" only stops the asking and takes its
marks off the map.) Removing agents' sessions automatically, and showing a session itself on the
page. Editing code or specs from the page. Changing the project's workflow. Noticing that two
decisions contradict each other, or that existing code breaks a ruling. What is released to the
project's users: the page says what was found on the main line and claims nothing beyond it. A
digest across several runs: the list of runs with their short accounts, and the versions of the
system's account, serve that.

## What already exists

A drawing of the console (`dashboard-mock/index.html`, its "Planned" side) with its views: the
fleet, the theater that draws the workflow, the plan, the reviews of each piece, the briefing, the
agents and the knowledge map. That drawing is the visual language. This text decides what the
console must let a person find out; where the drawing does not answer one of the questions above,
it grows in its own idiom.
