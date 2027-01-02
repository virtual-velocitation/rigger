---
name: rigger-read-the-whole-tree
description: Read the whole tree against the project's written principles - after a batch of work lands, at least weekly while work is landing, and whenever one structural defect is found, because one instance means the class. Read this before calling landed work clean because each piece passed its own review.
---

# rigger-read-the-whole-tree

## Procedure

Give the read to a fresh reader: hand it the tree and the project's written principles, and nothing about recent work. It judges the whole tree against the principles, not a diff against a criterion, and it is read-only.

Read for each of these:

- names against what the thing holds: packages, modules, files, public types;
- which part depends on which, against the declared direction, and every exception list in a test or a config;
- what is specific to one host, OS, backend or tool outside its adapter;
- logic that exists twice;
- a file or module that holds several things;
- each built operator-facing view against its approved design;
- the count of suppressions (each annotation or setting that silences a check) against the last read.

One finding means the class: audit the whole tree for every instance of it before reporting, and report the class with each place it occurs.

Decide every finding. Fix it now when the fix is mechanical; otherwise record it as an obligation with an owner - `rigger emit DecisionMade` carrying `owed` with its `owner`, `reason` and `closes` - which `rigger owed` lists until it is closed. Never leave one as a note. Record the count of suppressions, so the next read has one to compare with.

## Anti-move

Do not record a finding as a lesson and move on: nobody owes a lesson a fix. And do not add an entry to an exception list to make a check pass: that hides the violation the check exists to show.

## See also

planning-a-spec for a finding whose fix is too large to make now; rigger-diagnose-churn for the DIFFERENT case of one unit that keeps failing review.


## Operator binary boundary

An agent never installs, replaces, or modifies the operator's installed `rigger` binary - that binary is operator-only. A tree checkout's own `rigger` build is invoked only by explicit path, and only to render (spec/docs output) - never to overwrite what is on PATH.
