# What rigger needs to be

This is the standard every spec, view and rule in rigger is judged against. It says what rigger is
for and why. It names no mechanisms: those change, and this should not.

## The problem

Software used to be understood because it was written by hand. A person who conceived and typed
every line knew what existed, what each part did and why it was shaped that way, simply as a result
of doing the work. Agents remove that work. A person can now state a goal and receive working code,
and the understanding that writing used to produce is no longer produced by anything. The person is
still responsible for the system: they answer for what it does, they decide where it goes next, and
they have to be able to explain it.

rigger exists to close that gap. It stands on six pillars.

## The six pillars

**Understanding.** rigger makes it simple for a person to understand their system: what exists in
the codebase, what it does, how it came to be that way, and what happened while it was being built.
Not writing the code does not absolve a person of understanding it, so the understanding has to be
produced deliberately and be easy to reach.

**A shared mind.** An agent working alone starts from nothing every time, rediscovers what another
agent already learned and repeats mistakes that were already paid for. rigger records what is
decided, what is learned and what is found as the work happens, and every later agent reads it
before acting. That record is not a report written for people after the fact. It is the same
understanding the agents work from, so the person and the agents share one picture of the system.
When a person reads it they see what the agents actually knew, and when a person rules on
something, every agent afterwards works under that ruling.

**A goal becomes finished work.** The person says what they want. rigger carries it through the
process the project has declared until it is merged, without the person steering each step. When
something goes wrong, rigger and its orchestrator deal with it first, and a person is brought in
only for what truly needs one. A person who is not spending their attention on driving the work can
spend it on understanding the result.

**The declared process is enforced, whatever it is.** rigger has no opinion about what language a
project is written in, what its tests are or what its gates check. It provides the tools and holds
every agent to the workflow the project declared, on any operating system. A person can rely on work
they did not watch only if the rules they set were followed every time, with no agent able to skip
or soften one.

**One record.** Everything rigger shows comes from one record of what happened. A figure on a page,
a line in the terminal and an answer given to an agent cannot disagree, because none of them works
out its own version. A person cannot build understanding on sources that contradict each other. The
record models the project being built, not rigger's own machinery: the person needs to understand
their system, not the harness.

**Simple itself, and improving itself.** A tool whose purpose is to make systems easy to understand
has failed if it is hard to understand. Every part of rigger should be explainable in the terms on
this page, and anything that cannot be, whether a feature, a rule or a layer of ceremony, is a
candidate for removal. rigger builds rigger, so each lesson it learns about building software well
should end up in what it gives every project that uses it.

## How the pillars are used

The six are equal. Their order here means nothing, and none outranks another.

A decision is judged against all six. When a choice seems to serve one pillar at the cost of
another, the first move is to look for a design that serves both; many apparent conflicts disappear
on a second look. Sometimes none exists, and serving one pillar does cost another. Then the
trade is made deliberately and written down: which pillar gives, what is lost, and why no design
avoids it. Which pillar gives is judged case by case, never by rank.
