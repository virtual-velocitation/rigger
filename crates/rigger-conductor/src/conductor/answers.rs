//! THE ANSWERS A WRITER OWES ABOUT THE FILES ITS WORK CHANGED, AND WHAT IT SAYS PARTS OF THE PROJECT ARE FOR
//! (spec 221): what it is asked and given at its launch ([`RunCtx::files_ask`]), which of those files its
//! account leaves with no answer that fits ([`RunCtx::silent_files`]), as it hands back and after each turn
//! of a meeting, what it is told of each ([`RunCtx::silent_block`]) or of the account it was refused
//! ([`RunCtx::missed_block`]), and what its reviewers are given of
//! those it answered ([`RunCtx::answers_block`]) and of the parts ([`RunCtx::parts_block`]), for want of an
//! account of which no hand-back is refused. And what an agent that owes none, a planner or a reviewer, is given
//! of the owner's corrections, beside the other decisions that govern its files
//! ([`RunCtx::corrections_known`]). Which account of a file or a part exists for the writer, or
//! whether the owner's correction does (spec 249), and whether an answer fits it, is the domain's to say
//! ([`part_accounts`]), over what git shows of the writer's tree and the graph has in it. Whether the emit
//! guard's refusal of an account told its writer anything new is judged here ([`is_news`]), by what that was
//! started with.

use rigger_domain::code_view::Head;
use rigger_domain::resolve::Resolver;
use rigger_domain::run::part_accounts::count::FileLine;
use rigger_domain::run::part_accounts::parts::{corrected_for, PartAccounts, Tree};
use rigger_domain::run::part_accounts::{self, Refusal, Standing, Unseen, Writer};

use super::{
    accounts, debug_escaped, fill, git_step, infra_fault, normalize_ws, was_asked, AccountOf,
    Error, Event, HashSet, Missed, Path, RunCtx, Stage, UnitTree, ACCOUNT_FILES, CORRECTIONS_KNOWN,
    FILES_ASK, FILES_KNOWN, FILES_SHAPE, FILES_SILENT, FILE_ANSWERED_BEFORE, FILE_ON_RECORD,
    PARTS_ASK, PARTS_KNOWN, REVIEW_ANSWER, REVIEW_ANSWERS, REVIEW_ANSWER_UNTOLD, REVIEW_PART,
    REVIEW_PARTS, REVIEW_PARTS_NONE, STREAM, UNTOLD_REFUSALS,
};

/// The answers as the data of a writer's ask shows them, where it `has_tree`, one of its own: a writer
/// with none owes none.
pub(super) fn account_files(has_tree: bool) -> String {
    match has_tree {
        true => fill(ACCOUNT_FILES, &[("shape", FILES_SHAPE)]),
        false => String::new(),
    }
}

/// What is on record of the file or the part `path`, as `told` says it line by line.
pub(super) fn on_record(path: &str, told: &[String]) -> String {
    on_record_of_one_called(&debug_escaped(path), told)
}

/// [`on_record`] of the file or the part that a text calls `called`, as a refusal of the emit guard does.
fn on_record_of_one_called(called: &str, told: &[String]) -> String {
    fill(
        FILE_ON_RECORD,
        &[("path", called), ("told", &indented(told))],
    )
}

/// Each of `lines` on a line of its own, set in under the file or the part it is of.
fn indented(lines: &[String]) -> String {
    lines.iter().map(|line| format!("  {line}\n")).collect()
}

/// WHETHER THE EMIT GUARD'S `refusal` OF AN ACCOUNT TELLS ITS WRITER WHAT IT COULD NOT HAVE KNOWN (spec 249), for which
/// no attempt is charged: it is for want of what exists; no entry names an id that was never a correction of
/// its file or part, which is the writer's own mistake; and not all it says was told by what the session was
/// `started` with, its prompt or its resumed task. That alone is what a writer was shown: what it read besides
/// is never guessed.
pub(super) fn is_news(refusal: &Refusal, started: &str) -> bool {
    let unseen = &refusal.unseen;
    let was_told = |one: &Unseen| was_told(one, started);
    !unseen.iter().any(|one| one.is_made_up) && !unseen.iter().all(was_told)
}

/// Whether `started` told what exists of `one`: by the lines that account or correction alone has, whoever
/// confirmed or reviewed it since, or, of a file or a part that has none, by saying so of it, in the words of the
/// refusal or as a launch does.
fn was_told(one: &Unseen, started: &str) -> bool {
    let known_by = one.exists.known_by();
    if known_by.is_empty() {
        let on_record = on_record_of_one_called(&one.part, &one.exists.lines());
        return started.contains(&one.told) || started.contains(&on_record);
    }
    let started: HashSet<&str> = started.lines().map(str::trim).collect();
    known_by.iter().all(|line| started.contains(line.trim()))
}

impl RunCtx<'_> {
    /// What git shows of the run's repository and of the writer's tree at `dir`.
    pub(super) fn line_in<'d>(&'d self, dir: &'d str) -> Box<dyn FileLine + 'd> {
        self.deps.trees.main_line(&self.deps.repo, dir)
    }

    /// What is on record of each of `paths` for the writer at `dir`, a writer of the run whose records are
    /// `run` ([`part_accounts::existing`]).
    fn on_record_of(
        &self,
        run: &[Event],
        dir: &str,
        paths: &[&str],
    ) -> Result<Vec<Standing>, Error> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let line = self.line_in(dir);
        let writer = Writer::of(&*line, run);
        part_accounts::existing(self.deps.store, STREAM, &*line, &writer, paths)
            .map_err(infra_fault)
    }

    /// What is on record of the parts of the project, `line` answering what git shows; none where no record
    /// tells of any.
    fn parts_told<'l>(&self, line: &'l dyn FileLine) -> Result<Option<PartAccounts<'l>>, Error> {
        PartAccounts::read(self.deps.store, STREAM, line).map_err(infra_fault)
    }

    /// What is on record in `accounts` of the system, and of each group and concept that one of `paths` is in or,
    /// deleted, was, for the writer at `dir`, whose tree `line` shows, a writer of the run whose records are
    /// `run`, those with an account or a correction alone ([`PartAccounts::known`]). Git is asked and the graph
    /// opened only where some record tells of a part, and where the graph cannot be read what the system is for
    /// is all there is.
    fn parts_on_record(
        &self,
        accounts: Option<&PartAccounts>,
        line: &dyn FileLine,
        run: &[Event],
        dir: &str,
        paths: &[&str],
    ) -> String {
        let Some(accounts) = accounts else {
            return String::new();
        };
        let writer = Writer::of(line, run);
        let head = self.head_in(dir).ok();
        let tree = head.as_ref().and_then(Tree::of);
        let known = accounts.known(tree.as_ref(), &writer, paths);
        let known = known.iter().map(|(part, told)| on_record(part, told));
        known.collect()
    }

    /// The code view of the head as the tree at `dir` reads it, the run's checkout where that is empty, or why
    /// there is none.
    pub(super) fn head_in(&self, dir: &str) -> Result<Head, String> {
        let context = self.deps.context.ok_or("no context graph is wired")?;
        match dir {
            "" => context.head(),
            dir => context.head_in(Path::new(dir)),
        }
    }

    /// What the owner says the files `seed`, the system and the groups and concepts those files are in are for, as an
    /// agent of this run working at `dir` is given it beside the other decisions that govern those files: each of
    /// his corrections that exists for the run ([`corrected_for`]), so none an account landed in this run was written
    /// over. Empty for none, and git is asked nothing where he corrected nothing.
    pub(super) fn corrections_known(&self, dir: &str, seed: &[String]) -> Result<String, Error> {
        let (line, run) = (self.line_in(dir), self.read_current_run()?);
        let paths: Vec<&str> = seed.iter().map(String::as_str).collect();
        let head = || self.head_in(dir).ok();
        let known = corrected_for(self.deps.store, STREAM, &*line, &run, head, &paths)
            .map_err(infra_fault)?;
        if known.is_empty() {
            return Ok(String::new());
        }
        let known = known.iter().map(|(of, told)| on_record(of, told));
        let known: String = known.collect();
        Ok(fill(CORRECTIONS_KNOWN, &[("corrections", &known)]))
    }

    /// What the writer of `st` at `dir` is asked about the files its work changes and the parts of the
    /// project it changes the purpose of; and what is on record of each file it is grounded on that has an
    /// account, or may, or that the owner corrected: the one that exists for it, with any dispute on it, his
    /// correction with its id, or that it could not be told; and so of the parts those files are in
    /// ([`Self::parts_on_record`]).
    pub(super) fn files_ask(&self, st: &Stage, run: &[Event], dir: &str) -> Result<String, Error> {
        let seed = self.grounded_seed(st);
        let paths: Vec<&str> = seed.iter().map(String::as_str).collect();
        let told = paths.iter().zip(self.on_record_of(run, dir, &paths)?);
        let known: String = told
            .filter(|(_, standing)| *standing != Standing::NotRecorded)
            .map(|(path, standing)| on_record(path, &standing.lines()))
            .collect();
        let line = self.line_in(dir);
        let accounts = self.parts_told(&*line)?;
        let parts = self.parts_on_record(accounts.as_ref(), &*line, run, dir, &paths);
        let of_any = |text: &str, slot: &str, known: &str| match known.is_empty() {
            true => String::new(),
            false => fill(text, &[(slot, known)]),
        };
        let files = of_any(FILES_KNOWN, "files", &known);
        let parts = of_any(PARTS_KNOWN, "parts", &parts);
        Ok([FILES_ASK, PARTS_ASK, &files, &parts].concat())
    }

    /// WHICH FILES THE WRITER THAT RAN AS `spawn` LEFT CHANGED IN ITS TREE `wt` WITH NO ANSWER THAT FITS, by
    /// path, as the newest account it recorded says, its piece's or the run's (`of`): the one judgement of
    /// its hand-back and of what its turns in a meeting leave. Of none it is asked about a test, which the
    /// graph reads as one in that tree, nor about anything when its prompt asked for no answers. `run` is
    /// its run's records: its requests, results, decisions, starts and landings at the least.
    pub(super) fn silent_files(
        &self,
        run: &[Event],
        spawn: &str,
        of: AccountOf,
        wt: &dyn UnitTree,
    ) -> Result<Vec<String>, Error> {
        if !was_asked(run, spawn, FILES_SHAPE) {
            return Ok(Vec::new());
        }
        let mut changed = git_step(wt.left_changed())?;
        self.drop_tests(wt.dir(), &mut changed);
        let paths: Vec<&str> = changed.iter().map(|file| &*file.path).collect();
        let exists = self.on_record_of(run, wt.dir(), &paths)?;
        let answers = of.answers(run, spawn);
        let silent = changed.iter().zip(&exists);
        let silent = silent.filter(|(file, exists)| file.is_silent(&answers, exists));
        Ok(silent.map(|(file, _)| file.path.clone()).collect())
    }

    /// Take out of `changed` each file the graph reads as test code in the tree at `dir`, a test module that
    /// product code declares included. Where there is no graph to read, none is known to be a test.
    fn drop_tests(&self, dir: &str, changed: &mut Vec<part_accounts::Changed>) {
        if let Ok(head) = self.head_in(dir) {
            let graph = Resolver::new(&*head.view);
            changed.retain(|file| !graph.is_test_file(&file.path));
        }
    }

    /// What the writer that runs as `spawn` in the tree at `dir` is told of what the sessions before it at its
    /// attempt `missed`: each refusal of an account one ended on, and the files the last hand-back left silent
    /// ([`Self::silent_block`]).
    pub(super) fn missed_block(
        &self,
        run: &[Event],
        spawn: &str,
        dir: &str,
        missed: &Missed,
    ) -> Result<String, Error> {
        let refused = match &missed.refusals[..] {
            [] => String::new(),
            each => fill(UNTOLD_REFUSALS, &[("refusals", &each.join("\n\n"))]),
        };
        let silent = self.silent_block(run, spawn, dir, &missed.missing.files)?;
        Ok(refused + &silent)
    }

    /// What the writer that ran as `spawn` in the tree at `dir` is told of the `files` it left with no answer
    /// that fits: each with what is on record of it, and whether an earlier attempt answered for it.
    pub(super) fn silent_block(
        &self,
        run: &[Event],
        spawn: &str,
        dir: &str,
        files: &[String],
    ) -> Result<String, Error> {
        if files.is_empty() {
            return Ok(String::new());
        }
        let paths: Vec<&str> = files.iter().map(String::as_str).collect();
        let before = accounts::answered_before(run, spawn);
        let told = files.iter().zip(self.on_record_of(run, dir, &paths)?);
        let told = told.map(|(path, standing)| {
            let before = before.contains(path).then_some(FILE_ANSWERED_BEFORE);
            on_record(path, &standing.lines()) + before.unwrap_or_default()
        });
        Ok(fill(FILES_SILENT, &[("files", &told.collect::<String>())]))
    }

    /// What a reviewer of `unit`'s change in the tree at `dir` is given of the `answers` its writer gave
    /// about the files it changed: each, and beneath one that its account holds or holds no longer, that
    /// account, and beneath any given over the owner's correction, that correction, by the path the piece left the
    /// file at where it has landed. Empty for none.
    pub(super) fn answers_block(
        &self,
        run: &[Event],
        dir: &str,
        unit: &str,
        answers: &[accounts::Answer],
    ) -> Result<String, Error> {
        if answers.is_empty() {
            return Ok(String::new());
        }
        let line = self.line_in(dir);
        let writer = Writer::of(&*line, run).once_landed(unit);
        let of = part_accounts::answered(self.deps.store, STREAM, &*line, &writer, answers)
            .map_err(infra_fault)?;
        let told = answers.iter().zip(of).map(|(answer, of)| {
            let (key, words) = answer.says.told();
            let words = match words {
                "" => String::new(),
                words => format!(": {}", normalize_ws(words)),
            };
            let of = match (&answer.says, of) {
                (accounts::Says::Holds | accounts::Says::NoLonger(_), None) => {
                    REVIEW_ANSWER_UNTOLD.to_string()
                }
                (_, of) => of
                    .as_ref()
                    .map(Standing::lines)
                    .map_or(String::new(), |of| indented(&of)),
            };
            let slots = [
                ("path", &*debug_escaped(&answer.path)),
                ("key", key),
                ("words", &words),
                ("account", &of),
            ];
            fill(REVIEW_ANSWER, &slots)
        });
        let slots = [("unit", unit), ("answers", &told.collect::<String>())];
        Ok(fill(REVIEW_ANSWERS, &slots))
    }

    /// What a reviewer of work in the tree at `dir` is given of the parts of the project: to look for an
    /// account of one that is owed, each of those `told`, by the piece that wrote it, with the owner's correction
    /// beneath one written over that, and what is on record of the parts that `files`, every path at which the
    /// work changed the tree, are in or, deleted, were ([`Self::parts_on_record`]).
    pub(super) fn parts_block(
        &self,
        run: &[Event],
        dir: &str,
        told: &[(&str, &[accounts::PartAnswer])],
        files: &HashSet<String>,
    ) -> Result<String, Error> {
        let line = self.line_in(dir);
        let on_record = self.parts_told(&*line)?;
        let his_words = |over: &accounts::Existed| match (&on_record, over) {
            (Some(on_record), accounts::Existed::Correction(id)) => on_record.his_words(id),
            _ => None,
        };
        let of_piece = |(unit, parts): &(&str, &[accounts::PartAnswer])| -> String {
            let one = |part: &accounts::PartAnswer| {
                let (_, words) = part.says.told();
                let slots = [
                    ("unit", *unit),
                    ("part", &*debug_escaped(&part.named())),
                    ("words", &normalize_ws(words)),
                ];
                let over = his_words(&part.over).unwrap_or_default();
                fill(REVIEW_PART, &slots) + &indented(&over)
            };
            parts.iter().map(one).collect()
        };
        let written: String = told.iter().map(of_piece).collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let parts = self.parts_on_record(on_record.as_ref(), &*line, run, dir, &files);
        let or_none = |told: String| match told.is_empty() {
            true => REVIEW_PARTS_NONE.to_string(),
            false => told,
        };
        let slots = [("written", &*or_none(written)), ("parts", &or_none(parts))];
        Ok(fill(REVIEW_PARTS, &slots))
    }
}
