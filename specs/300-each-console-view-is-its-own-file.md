# 300: Each console view is its own file

## Goal

The console's seven views live in one file and share one script, so two views cannot be built at
the same time without colliding, and one view's fault can stop the others. Each view becomes a file
of its own that asks for its own data, and the person at the page sees the same page.

It serves "What is true of every part of the page" in `docs/design/console-intent.md`: "One
unreadable part does not take the rest of the page with it." It adds nothing a person can read:
it is what lets the views that follow be built side by side.

## What exists today

- `/console` serves one file, embedded when rigger is built (`CONSOLE_PAGE`,
  `crates/rigger-dash/src/dash.rs:104`, served at `dash.rs:3513`):
  `crates/rigger-dash/src/console.html`. It holds one style block, the markup of all seven views
  (`console.html:176`) and one script.
- Six views hold one placeholder sentence. The Briefing holds two lists, the project's runs and
  what is owed. Each is asked for by itself (`/api/console/runs`, `console.html:479`;
  `/api/console/owed`, `console.html:483`), but their code sits inside the script that runs the
  time slider and is called from that script's stream handler (`console.html:814`) and its start
  (`console.html:1088`).
- The same script holds what every view will need: the loaded core and the one function that calls
  it (`callOp`, `console.html:358`), the position the slider shows (`STATE`, `console.html:372`),
  the stream of events (`connectStream`, `console.html:797`) and the address kept in the URL
  (`parseHash`, `console.html:761`).
- The tests read the page as it is served (`console_page`, `dash.rs:3136`), not the file.

## Constraints

- A person sees the same page: the same address, tabs, order, words, keys and kept addresses.
- The page at `/console` still arrives as one document, with nothing fetched from outside the
  dash. The tests read it as served, and a saved copy of it will have to be one file.
- No build tool, package or dependency is added, and no command, flag or config key.
- What a view may use from the rest of the page is one short list, written once in the file that
  holds the frame, where a view's builder will read it: the function that calls the core, the
  position shown and whether it is live, being told when the view is shown, when the position
  moves and when an event of a type the view names is recorded, and the helper that puts text from
  the record in as text. A view reaches nothing else of the frame and nothing of another view.
- A view's data request is its own: no view waits on another view's request, and the frame asks
  for no view's data.
- Everything else about how the files become the page is the builder's.

## Done when

This is one criterion because its parts cannot be built side by side: they change the same file.

- [ ] Each of the seven views is one file of its own under `crates/rigger-dash/src/console/`,
  holding that view's markup, style and script, and the page at `/console` reads and behaves as
  before. A view asks for its own data when it is shown, and a view whose script or request fails
  says so in its own place with the reason while the other views, the time slider and the palette
  go on working.

## Out

- Anything new to read in a view, and the dock.
- The old dashboard page at `/`.
- The core's operations and the server's data addresses.
