//! THE ANSWERS A WRITER OWES ABOUT THE FILES ITS WORK CHANGED (spec 221): what it is asked at its launch
//! ([`RunCtx::files_ask`]), which of those files its account leaves with no answer that fits
//! ([`RunCtx::silent_files`]), as it hands back and after each turn of a meeting, what it is told of each
//! ([`RunCtx::silent_block`]), and what its reviewers are given of those it answered
//! ([`RunCtx::answers_block`]). Which account of a file exists for the writer, and whether an answer fits
//! it, is the domain's to say ([`part_accounts`]), over what git shows of the writer's tree.

use rigger_domain::resolve::Resolver;
use rigger_domain::run::part_accounts::{self, Standing, Stands, Writer};

use super::*;

/// The answers as the data of a writer's ask shows them, where it `has_tree`, one of its own: a writer
/// with none owes none.
pub(super) fn account_files(has_tree: bool) -> String {
    match has_tree {
        true => fill(ACCOUNT_FILES, &[("shape", FILES_SHAPE)]),
        false => String::new(),
    }
}

/// What is on record of the file `path`, as `told` says it line by line.
fn on_record(path: &str, told: &[String]) -> String {
    let slots = [("path", &*debug_escaped(path)), ("told", &indented(told))];
    fill(FILE_ON_RECORD, &slots)
}

/// Each of `lines` on a line of its own, set in under the file it is of.
fn indented(lines: &[String]) -> String {
    lines.iter().map(|line| format!("  {line}\n")).collect()
}

impl RunCtx<'_> {
    /// What git shows of the run's repository and of the writer's tree at `dir`.
    pub(super) fn line_in<'d>(&'d self, dir: &'d str) -> worktree::InTree<'d> {
        worktree::InTree {
            repo: &self.deps.repo,
            tree: dir,
        }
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
        let writer = Writer::of(&line, run);
        part_accounts::existing(self.deps.store, STREAM, &line, &writer, paths).map_err(infra_fault)
    }

    /// What the writer of `st` at `dir` is asked about the files its work changes, and what is on record of
    /// each file it is grounded on that has an account, or may: the one that exists for it, with any dispute
    /// on it, or that it could not be told.
    pub(super) fn files_ask(&self, st: &Stage, run: &[Event], dir: &str) -> Result<String, Error> {
        let seed = self.grounded_seed(st);
        let paths: Vec<&str> = seed.iter().map(String::as_str).collect();
        let told = paths.iter().zip(self.on_record_of(run, dir, &paths)?);
        let known: String = told
            .filter(|(_, standing)| *standing != Standing::NotRecorded)
            .map(|(path, standing)| on_record(path, &standing.lines()))
            .collect();
        let known = match known.is_empty() {
            true => known,
            false => fill(FILES_KNOWN, &[("files", &known)]),
        };
        Ok(FILES_ASK.to_string() + &known)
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
        wt: &Worktree,
    ) -> Result<Vec<String>, Error> {
        if !was_asked(run, spawn, FILES_SHAPE) {
            return Ok(Vec::new());
        }
        let mut changed = git_step(wt.left_changed())?;
        self.drop_tests(&wt.dir, &mut changed);
        let paths: Vec<&str> = changed.iter().map(|file| &*file.path).collect();
        let exists = self.on_record_of(run, &wt.dir, &paths)?;
        let answers = of.answers(run, spawn);
        let silent = changed.iter().zip(&exists);
        let silent = silent.filter(|(file, exists)| file.is_silent(&answers, exists));
        Ok(silent.map(|(file, _)| file.path.clone()).collect())
    }

    /// Take out of `changed` each file the graph reads as test code in the tree at `dir`, a test module that
    /// product code declares included. Where there is no graph to read, none is known to be a test.
    fn drop_tests(&self, dir: &str, changed: &mut Vec<part_accounts::Changed>) {
        let head = |context: &dyn OpenGraph| context.head_in(Path::new(dir)).ok();
        if let Some(head) = self.deps.context.and_then(head) {
            let graph = Resolver::new(&*head.view);
            changed.retain(|file| !graph.is_test_file(&file.path));
        }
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
    /// account, by the path the piece left the file at where it has landed. Empty for none.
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
        let writer = Writer::of(&line, run).once_landed(unit);
        let of = part_accounts::answered(self.deps.store, STREAM, &line, &writer, answers)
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
                    .map(Stands::lines)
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
}
