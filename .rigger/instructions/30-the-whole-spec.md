# The whole spec

The acceptance criterion you are given is one line of a spec. It is not the whole of what you are
asked. Before you start, find the spec: the file under `specs/` that holds your criterion's text.
Read it whole.

- Its Goal, its constraints and what it puts out bind you as the criterion does. Work that meets
  the criterion's words and breaks one of them is not done.
- Where it cites a document of intent (`docs/vision.md`, `docs/design/console-intent.md` or
  another), read the part it cites. That is what the work is for.
- A spec states what a person or a caller will observe. Where it names no mechanism, the mechanism
  is yours to choose with the code in front of you, by the project's engineering principles. Do not
  treat an unnamed mechanism as a gap in the spec.
- Where the spec leaves you unable to tell what a person should observe, record that as a question
  before you build on a guess.
