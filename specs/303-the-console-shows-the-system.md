# 303: The console shows the system

## Goal

The console's Knowledge view holds one placeholder sentence. The owner opens it and reads what
the codebase is made of: its groups, a part with what it uses and what uses it, and the part that
fits the words they type.

It serves "What is my system?" in `docs/design/console-intent.md`: "I can see the codebase as a
map I can read", "what it uses and what uses it (the two directions told apart)", and "I can
find a part by asking in my own words".

## What exists today

- The Knowledge view is one file with one sentence (`crates/rigger-dash/src/console/map.html`).
- What a view may use of the rest of the page is one list in the frame
  (`crates/rigger-dash/src/console.html:472`). A view reads the selection from the address
  (`selection`, `console.html:494`).
- The server already answers the map's questions from the project's graph (`graph_route`,
  `crates/rigger-dash/src/dash.rs:3855`): the groups with the links between them and how many
  tests are left out, read by files, by code or by concept (`Lens::from_query`,
  `crates/rigger-domain/src/contextgraph/query.rs:539`); one group's parts; the parts around one
  part, hubs marked (`NeighborhoodNode`, `query.rs:1829`); and one part's card (`Card`,
  `query.rs:1623`) with where it is defined, its group, its concepts, how many decisions and
  findings concern it, and the tests that refer to it. A link between two groups carries how many
  uses make it up (`ClusterEdge`, `query.rs:2018`). Each answer says which state of the code it
  describes, why it is behind where it is, and how many parts it withheld (`Label`,
  `crates/rigger-domain/src/composed.rs:42`).
- The console page asks for none of it. The old page draws a map from it.
- The page's palette lists commands, not parts of the code (`openPalette`, `console.html:957`).
- `rigger graph --lookup` finds parts by words (`cmd_graph_lookup`, `src/cli/graph.rs:291`): it
  takes each word as a term of its own and answers the terms in turn, each with its matches in
  the command's own order. The server has no way to ask it.
- The graph reads the comment a definition carries in the code (`doc`,
  `crates/rigger-domain/src/contextgraph.rs:1185`), and the lookup prints it under the part.
- Nothing records a written account of what a file, a group or a concept is for, or of what the
  whole system is. `console-intent.md` lists both among what rigger must start recording.

## Constraints

- Everything shown is read from the graph or from what rigger already works out. Where the record
  never held a thing, the page says "not recorded" and never guesses. A name is never shown as
  if it were a purpose.
- It builds no recording and writes no account.
- Each of the four asks for its own data and uses only what the frame's list gives it. One that
  fails says so in its own place while the rest works.
- What the page already asks for is not made slower. A list is bounded, and one cut short says how
  many of how many.
- It is drawn in the idiom the page already has. Exact words are the builder's.
- Text from the graph is shown as text.
- The four show the code as the graph describes it today. While the slider is stepped back they
  still show today, and say so.
- No command, flag or config key is added. The mechanism is the builder's.

## Done when

The four are built side by side: each is drawn in a file of its own (the Knowledge view's, a
part's, the frame's palette, and the system line's), and none needs another's result.

- [ ] The Knowledge view draws the open project's code as groups: each with its name and how many
  parts it holds, and between two groups how many uses link them. The owner chooses to read it by
  files, by code or by concept, opens a group to see its parts, and opens a part from there. It
  says how many tests are left out and shows them when asked. With no graph built it says so.
- [ ] A part opens at the address `#/map/<the part's id>`, in the Knowledge view in place of the
  groups, with a way back to them: its name, its kind, where it is defined, its group and its
  concepts, what it uses and what uses it told apart, the tests that refer to it with where each
  does, and how many decisions and findings concern it. A hub is marked. A use the graph cannot
  tie to one definition is listed apart from the sure uses, under the name the code gives it and
  marked as unsure; it opens no page and is not counted as a use of any part. Where the code carries
  a comment on the part, the page shows it, named as the code's own comment; where it carries
  none, the page says "nobody has said what this is for: not recorded". An address that names no
  part says so.
- [ ] Typing words into the palette lists the parts `rigger graph --lookup` names when given
  those words as its terms: under each word its parts in the command's order, each with its kind
  and where it is defined. Choosing one goes to its address. A word that nothing fits says so,
  with the nearest names where there are any.
- [ ] The Knowledge view opens with one line about the whole system: "nobody has described this
  yet: not recorded", with how many files the graph holds in which languages, and what the
  graph's answer says of itself: the state of the code it describes, why it is behind where it
  is, and how many parts it withheld.

## Out

- What a part or the system is for, who reviewed that and whether it is disputed: nothing records
  it yet.
- Asking for a part to be described or looked at again, and answering a question on a part.
- An unmerged run's work marked on the map, and a part's history across runs.
- What is inside a part, such as a type's fields, listed apart from what it uses.
- The decisions, findings and lessons themselves: the next view spec shows them.
- Files the graph cannot read into, and the share of the code nobody has described.
- The Courtroom and the Plan views, and the old dashboard page.
