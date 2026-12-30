# 305: A run saves as one file

## Goal

A run can be read only where its dashboard is running. The owner saves a run on record as one
file, hands it to someone or keeps it, and it opens in a browser with no server and no network,
showing that run in the console as a saved copy.

It serves "Can I keep it, hand it on, and come back to it?" in `docs/design/console-intent.md`:
"I can save any run on record as one file that opens with no server and no network", "Before
either file is written I am told its size and what kinds of content it will hold", and "Every
view of a saved copy says it is one, of which project, saved when".

## What exists today

- The console is one page with no run in it (`console_page`,
  `crates/rigger-dash/src/dash.rs:3650`). Its scripts and styles are inside it. It fetches its
  core (`/console/core.wasm`, `dash.rs:4095`) and its fonts (`/console/fonts/`, `dash.rs:4103`)
  from the dashboard, and nothing from the network.
- An opened run is five answers of the server, each for the run the address names (`about_run`,
  `dash.rs:4397`): the run, its account, its story, its feed, and the whole words of one feed
  line (`/api/console/run` and the four under it, `dash.rs:4877`). The feed comes at most 100
  lines to an answer, each line cut at 160 characters (`LINES`, `SAID`,
  `crates/rigger-domain/src/run/opened/feed.rs:34`).
- Every view asks the server through one function of the frame (`askJson`,
  `crates/rigger-dash/src/console.html:1030`). The frame itself also loads the core (`loadCore`,
  `console.html:315`) and opens a stream of the current run (`connectStream`,
  `console.html:1059`).
- `rigger dash --export <path>` writes the current run as one file of the old page
  (`render_export`, `dash.rs:3667`; `src/cli/dashboard.rs:41`). It takes no run's id, and the
  console has nothing like it.
- The page's palette lists commands (`openPalette`, `console.html:1294`).
- rigger masks the credentials of its own record's address before they are shown (`redact_conn`,
  `crates/rigger-store-sqlite/src/eventstore/mod.rs:99`). Nothing masks the words of a record.
- An address names a view, a selection and a moment (`parseHash`, `console.html:943`). One that
  names no view the page has leaves the shown view standing and says nothing (`openView`,
  `console.html:993`). One that names a moment past the last goes to the last and says nothing
  (`goToAddress`, `console.html:1013`). One that names a run the record does not hold says "No
  run of this project has the id" and the id (`crates/rigger-dash/src/console/brief.html:106`).
- Nothing records who the owner is, what an agent was given, or a meeting.

## Constraints

- The file holds what the server answers for that run on the day of saving, exactly as answered,
  and nothing else. The words of a record are in it as the page shows them: nothing in them is
  masked, in the page or in the file.
- The file is whole in itself: opened from a folder, it asks no server and no network for
  anything, its core and its fonts included.
- A saved copy cannot act: nothing in it writes, asks a server, or reads as happening now.
- It is drawn in the idiom the page already has. Exact words are the builder's, but for the
  sentences this spec quotes.
- Text from a record is shown as text, in the page and in the file.
- What the page already asks for is not made slower, and saving a run does not stop the
  dashboard answering while the file is made.
- No command, flag or config key is added. `rigger dash --export` stays as it is. The mechanism
  is the builder's.

## Done when

The first is built first: it makes the file and says how large it is. The second is the asking,
and it hands over what the first makes. The third is drawn in the frame alone and needs neither.

- [ ] A run on record is made into one file, and the making says how large the file is. Opened
  from a folder with no server and no network, the file shows that run as its page showed it on
  the day of saving: its account, its story and its feed, every line of the feed with its whole
  words. Every view says it is a saved copy, of which project, saved when. Where the copy names
  its project it gives the name of its folder alone, not where it is on disk; a record's words
  that hold a path keep it, as the first constraint says. Ages are fixed at the time of saving,
  and the file says what kinds of content it holds and that nobody checked it for secrets. A
  view that needs the dashboard says so in a sentence, and so does every command that would
  act. An address inside the file opens there, as on the page. One that names what
  the file does not hold (another run, a part of the code, a record) names it and says "not in
  this copy".
- [ ] Nothing about saving is drawn until the owner asks: with a run open, the palette offers
  to save that run. Asking tells the owner, before any file is handed over, how large the file
  is and what kinds of content it holds (the run's account, its story and its feed with the
  whole words of every line), "nobody has checked this for secrets", and "the words of every
  record are saved as recorded, with nothing masked", and that those words can hold paths on
  this machine. The owner accepts or cancels. Accepting
  gives the one file the first criterion makes, named for the run and the day; cancelling gives
  nothing. With no run open, choosing to save says a run must be open.
- [ ] On the page, an address that names no view the page has says so with the name it gave,
  and one that names a moment past the last says so and shows the last. Every other address
  stays as it is, the sentence for a run the record does not hold among them.

## Out

- Saving the project's understanding: the map, the memory, the list of runs and what is owed.
- A run's reviews and changes, the parts it changed and the records it made: the page does not
  show them of a run yet.
- What a run's agents were given, what they said and did, and any meeting: nothing records it in
  a form the page shows.
- The owner's name in a saved copy: nothing records who the owner is.
- Checking a file for secrets, and masking anything in the words of a record, rigger's own
  credentials included.
- Stepping through a saved run moment by moment: an opened run is shown as of the day of saving.
- Saying whether a saved run had ended: the page of an opened run does not say it.
- A sentence for the other addresses that lead nowhere: a moment before a run's first, and what
  an address names in the Courtroom or of an agent.
- The old page and its export.
