# 309: The saved understanding holds each record once, compressed

## Goal

The owner saves a project's understanding as one file to hand on (spec 306). For this project
that file is 222 MB, too heavy to send or to open on a small machine. Nearly all of it is the
memory, written two or three times over and not compressed. The file holds each record once and
holds it compressed, so it is several times smaller and shows exactly what it shows today.

## What exists today

- Measured on this project on 30 Dec 2026, from `/api/console/understanding/file`: the file is
  222.0 MB, and 218.3 MB of it is the answers it holds for its views.
- Those answers hold the memory three ways. The list of records in force is 44.5 MB (18,365
  records). The list with the historical records is 78.1 MB (39,128 records, the 18,365 in force
  among them again). The 38,457 record pages are 92.9 MB together, and each repeats its record's
  words from the lists.
- The answers are gathered in `crates/rigger-dash/src/dash.rs:3846` to `dash.rs:3857`: the
  system's account, the groups, the runs, what is owed, and both lists whole
  (`["", "?historical=yes"]`, `dash.rs:3852`). `saved_copy` (`dash.rs:3907`) writes them into
  the page as plain text beside the console's core (`dash.rs:3917`, `dash.rs:3918`).
- The page reads them from `COPY` (`crates/rigger-dash/src/console.html:203`): where the live
  page asks the dashboard, a copy looks the address up in `COPY.answers` (`console.html:1252`).
- A saved run (spec 305) is made by the same `saved_copy` and read the same way
  (`console.html:1254`). The run of spec 308 saved as 4.8 MB.
- Nothing in the file is compressed, and the workspace has no compression library: `Cargo.lock`
  names none of `flate2`, `miniz_oxide` or `zstd`.
- Gzip brings this project's file from 222.0 MB to 52.2 MB as it is. The distinct rows and
  records in it are 168.7 MB, and 40.7 MB gzipped.
- Before the owner accepts, the page says how large the file is (spec 306).

## Constraints

- No record is dropped and no word of a record is changed. A copy shows the words as recorded,
  as spec 306 tells the owner it does.
- A copy shows what it shows today: the same views, lists, pages, counts and words, in the same
  order, and the same sentences for what needs the dashboard.
- A copy still opens from a folder with no server and no network.
- The page decompresses with what the browser itself provides. No script library is added to
  the page.
- At most one compression library is added to the workspace, written in Rust alone, for the
  dashboard to compress with.
- What the dashboard's own pages ask for and are answered is unchanged.

## Done when

- [ ] A saved understanding holds the words of each record of the memory once. Its list of
  records in force, its list with the historical records and each record's page show what they
  show today: the same records in the same order, with the same words, marks and counts.
- [ ] What a saved understanding holds and what a saved run holds are compressed in the file.
  Each still opens from a folder and shows what it shows today. In a browser that cannot
  decompress it, the page says so in place of its views.
- [ ] For a memory of 2,000 records of 1,000 characters of ordinary prose each, the saved
  understanding is smaller than the file of the same project with an empty memory plus the 2 MB
  of those records' words. The size the owner is told before accepting is the size of the file
  as it is now made.

## Out

- Making the records themselves shorter, or leaving any out. That is for where records are
  written; a copy saves them as recorded.
- How long the memory's list takes to draw in a copy.
- A command that saves a run or the understanding without a browser.
- What the live dashboard sends its own pages.
