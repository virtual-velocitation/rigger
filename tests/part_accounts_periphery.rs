//! Periphery for spec 221's account of a file: GIVEN runs whose writers recorded through `rigger emit`
//! what they say of the files their pieces changed, WHEN a person asks `rigger graph --show <path>` or an
//! agent the `show` of `rigger_graph`, THEN both are told the same: the account that stands on the main
//! line with who wrote, reviewed, confirmed and disputes it, those pending and those replaced, or that
//! none is recorded, whether or not the graph holds the file; and what an emit that carries such answers
//! is refused for, and what it records with each of them. A real run's writer is held to what is so read.
//! So for a group of the code, a concept and the system: GIVEN a writer who said what one is for, WHEN it is
//! asked for by its id, or `.` for the system, THEN it has that account while it is mostly the part that was
//! written of, whatever its number, and a part no account fits lists those of the parts that were.
//! And so for the owner's correction of any of these (spec 249): GIVEN what `rigger correct` recorded of it,
//! WHEN it is asked for, THEN it has his words, with the account that would stand without them beside them; and
//! WHEN a writer says something of it, THEN that is taken only where it names what now exists for that writer,
//! and the account it writes over his words replaces them once it is on the main line; and WHEN the run that wrote it
//! closes, THEN its check-in is told of it.

use crate::common;
use common::cli::{
    answer_given, append_whole_events, clone_beside, closers_ask, emit_answers,
    emit_answers_and_parts, handed, init_event_log, landed_as, plan_given, project_of_agents,
    project_on_main, read_run_events, rigger_command, run_on_arms, run_rigger, run_rigger_envs,
    run_rigger_envs_ok, run_rigger_ok, squash, two_clones, work_on, writers_ask, NO_SPEC_ITEM,
};
use common::fixtures::{
    closing_account, ev_value, git_answer, git_ok_with_identity, git_out, lacked, linked_worktree,
    piece_account, recorded_task, stamped, write_file,
};
use common::mcp::McpSession;

use rigger::config::{ReviewPanel, Stage};
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::eventstore::{utc, Event, META_REPLAY_KEY};
use rigger::ledger::{
    META_COMPENSATED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use rigger::run::{RunStarted, META_RUN_ID, TYPE_RUN_STARTED};
use rigger::spawn::{
    attempt_of, unit_of, SpawnRequest, META_SPAWN, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};
use rigger::wave::unit_slug;
use rigger_conductor::prompt_surface::{
    FILE_ON_RECORD, PARTS_KNOWN, REVIEW_ANSWER, REVIEW_ANSWERS, REVIEW_PART, REVIEW_PARTS,
    REVIEW_PARTS_NONE,
};
use rigger_domain::prompt_surface::{
    fill, ACCOUNT_NOT_IT, ACCOUNT_REFUSED_ACCEPTING, ACCOUNT_REFUSED_CORRECTION,
    ACCOUNT_REFUSED_FILES, ACCOUNT_REFUSED_IN_NONE, ACCOUNT_REFUSED_IN_SEVERAL,
    ACCOUNT_REFUSED_OWNERS, ACCOUNT_REFUSED_PART, ACCOUNT_REFUSED_PARTS, ACCOUNT_REFUSED_TWICE,
    ACCOUNT_REFUSED_UNSEEN, ACCOUNT_UNSEEN, CORRECTION_ACCEPTED, CORRECTION_SUMMARY, PART_ACCEPTED,
    PART_BEFORE, PART_BEFORE_UNREAD, PART_BENEATH, PART_BESIDE, PART_BY_THE_OWNER,
    PART_CANNOT_TELL, PART_CHANGES, PART_CHANGES_UNTOLD, PART_CONFIRMED, PART_CORRECTED,
    PART_CORRECTED_AGAIN, PART_DISPUTED, PART_EARLIER, PART_EARLIER_CORRECTION, PART_FILES,
    PART_FILES_UNTOLD, PART_GENERATED, PART_GONE, PART_IN, PART_MEMBERS, PART_NAMED,
    PART_NOT_RECORDED, PART_ONLY, PART_PENDING, PART_REFUSED, PART_REPLACED, PART_REPLACED_BY,
    PART_REVIEWED, PART_REVIEW_ENDED, PART_REVIEW_OWNER, PART_REVIEW_TO_COME,
    PART_REVIEW_UNDECLARED, PART_SIGHT_UNTOLD, PART_STANDS, PART_SYSTEM, PART_UNORDERED,
    PART_UNSEEN, PART_UNSEEN_CORRECTION, PART_WHOLE, PART_WITH, PART_WRITTEN, PART_WRITTEN_FOR,
    PART_WRITTEN_FOR_UNREAD,
};
use rigger_domain::run::accounts::META_ACCOUNTS;
use rigger_domain::run::workflow::RecordedStage;
use serde_json::{json, Value};
use std::iter;
use std::path::Path;

/// The file most runs here write of. No project here holds it, so the graph has no node of it.
const FILE: &str = "data/rates.dat";

/// A file the runs that change one write, which every project here that says so holds.
const RATES: &str = "rates.dat";

/// How a branch reaches the main line.
const WAYS: [&str; 3] = ["a squash", "a merge", "a fast-forward"];

/// What one commit writes, each file with what it holds, and the files it deletes.
type Work<'w> = (Vec<(String, String)>, &'w [&'w str]);

/// What an account says is recorded of which one existed for its writer, where that could not be told.
const UNTOLD: &str = "could not be told";

/// A run of a clone, whose records the test appends as its driver makes them, and whose writers record
/// their accounts through `rigger emit`.
pub(crate) struct Run<'p> {
    root: &'p Path,
    id: &'p str,
    clone: &'p str,
}

impl<'p> Run<'p> {
    /// The run `id` of the clone at `clone`, on the base `on`, whose pieces `panel` reviews.
    fn on(root: &'p Path, [id, clone]: [&'p str; 2], on: &str, panel: ReviewPanel) -> Self {
        let at = git_out(root, &["rev-parse", "main"]);
        Run::begun(root, [id, clone], [on, &at], panel)
    }

    /// The same, which began at the commit `at`.
    fn begun(
        root: &'p Path,
        [id, clone]: [&'p str; 2],
        [on, at]: [&str; 2],
        panel: ReviewPanel,
    ) -> Self {
        let stage = |unit: &str| RecordedStage {
            name: unit.to_string(),
            stage: Stage {
                agent: "worker".to_string(),
                review: panel.clone(),
                ..Stage::default()
            },
            test_author: String::new(),
        };
        let started = RunStarted {
            run: id.to_string(),
            base: on.to_string(),
            base_tip: at.to_string(),
            workflow: serde_json::to_string(&["u", "v", "w", "x"].map(stage)).unwrap(),
            ..RunStarted::default()
        };
        let run = Run { root, id, clone };
        run.records([started.to_event().unwrap()]);
        run
    }

    /// The run `id` of a clone of its own, on `main`, whose pieces a lens and a judge review.
    pub(crate) fn of(root: &'p Path, id: &'p str) -> Self {
        Run::on(root, [id, id], "main", judged())
    }

    /// The run `id` of the clone at `clone`, on `main`, whose driver was from before accounts.
    fn from_before(root: &'p Path, [id, clone]: [&'p str; 2]) -> Self {
        let started = RunStarted {
            run: id.to_string(),
            base: "main".to_string(),
            base_tip: git_out(root, &["rev-parse", "main"]),
            ..RunStarted::default()
        };
        let mut started = started.to_event().unwrap();
        started.meta.remove(META_ACCOUNTS);
        let run = Run { root, id, clone };
        run.records([started]);
        run
    }

    /// Whose the records of this run are.
    fn whose(&self) -> [&'p str; 4] {
        [self.id, self.clone, "another-machine", "ann"]
    }

    /// Append `events`, each as this run's.
    fn records(&self, events: impl IntoIterator<Item = Event>) {
        let events: Vec<Event> = (events.into_iter())
            .map(|event| stamped(event, self.whose()))
            .collect();
        append_whole_events(self.root, &events);
    }

    /// The writer `spawn` records its piece's account with `files`, and the record that is.
    fn tells(&self, spawn: &str, files: Value) -> Event {
        self.tells_in(self.root, spawn, files)
    }

    /// The same, recorded in the tree or the clone at `tree`.
    fn tells_in(&self, tree: &Path, spawn: &str, files: Value) -> Event {
        let account = Self::answering(spawn, files).to_string();
        let envs = handed(self.whose(), spawn);
        run_rigger_envs_ok(tree, &["emit", TYPE_DECISION_MADE, &account], &envs);
        read_run_events(self.root).pop().unwrap()
    }

    /// The same, recorded by the `rigger_emit` of the session's own server.
    fn tells_by_its_tool(&self, tree: &Path, spawn: &str, files: Value) -> Event {
        self.records_by_its_tool(tree, spawn, Self::answering(spawn, files))
    }

    /// The writer `spawn` records `account` by the `rigger_emit` of its session's own server, in the tree at
    /// `tree`, and the record that is.
    pub(crate) fn records_by_its_tool(&self, tree: &Path, spawn: &str, account: Value) -> Event {
        let (envs, scratch) = (handed(self.whose(), spawn), tempfile::tempdir().unwrap());
        let session = rigger_command(tree, &["mcp", "--spawn", spawn], &envs, scratch.path());
        let mut session = McpSession::from_command(session);
        let asked = json!({"type": TYPE_DECISION_MADE, "data": account});
        session.tool_call("rigger_emit", asked);
        session.finish_cleanly();
        read_run_events(self.root).pop().unwrap()
    }

    /// The account of the piece `spawn` writes, with `files`.
    pub(crate) fn answering(spawn: &str, files: Value) -> Value {
        let mut account = piece_account(unit_of(spawn).unwrap(), "It works now.", "");
        account["account"]["files"] = files;
        account
    }

    /// The writer `spawn` records, in the tree or the clone at `tree`, its piece's account with what it says
    /// of `parts` of the project, and the record that is.
    fn tells_of_parts(&self, tree: &Path, spawn: &str, parts: Value) -> Event {
        let account = Self::telling_parts(spawn, parts).to_string();
        let envs = handed(self.whose(), spawn);
        run_rigger_envs_ok(tree, &["emit", TYPE_DECISION_MADE, &account], &envs);
        read_run_events(self.root).pop().unwrap()
    }

    /// The account of the piece `spawn` writes, with what it says of `parts` of the project.
    fn telling_parts(spawn: &str, parts: Value) -> Value {
        let mut account = piece_account(unit_of(spawn).unwrap(), "It works now.", "");
        account["account"]["parts"] = parts;
        account
    }

    /// The hand-back of the writer `spawn` is taken.
    pub(crate) fn hands_back(&self, spawn: &str) {
        let (unit, attempt) = (unit_of(spawn).unwrap(), attempt_of(spawn));
        self.records([
            ev_value(TYPE_UNIT_STARTED, json!({"id": unit})),
            result_of(spawn),
            status(unit, "green", attempt),
        ]);
    }

    /// The judge is asked for its verdict on what `spawn` handed back, and gives it.
    fn is_judged(&self, spawn: &str) {
        let (unit, attempt) = (unit_of(spawn).unwrap(), attempt_of(spawn));
        let judge = format!("{unit}/adjudicator#{attempt}");
        let asked = SpawnRequest {
            id: judge.clone(),
            unit: unit.to_string(),
            ..SpawnRequest::default()
        };
        let asked = ev_value(TYPE_SPAWN_REQUESTED, serde_json::to_value(asked).unwrap());
        self.records([asked, result_of(&judge)]);
    }

    /// The judge approves what `spawn` handed back.
    pub(crate) fn is_approved(&self, spawn: &str) {
        self.is_judged(spawn);
        self.records([status(
            unit_of(spawn).unwrap(),
            "reviewed",
            attempt_of(spawn),
        )]);
    }

    /// The judge sends back what `spawn` handed back.
    fn is_sent_back(&self, spawn: &str) {
        self.is_judged(spawn);
        self.fails(spawn, "reject");
    }

    /// The attempt `spawn` handed back in fails for `cause`.
    fn fails(&self, spawn: &str, cause: &str) {
        let (unit, attempt) = (unit_of(spawn).unwrap(), attempt_of(spawn));
        let failed =
            json!({"id": unit, "attempts": attempt + 1, "attempt": attempt, "cause": cause});
        self.records([ev_value(TYPE_UNIT_FAILED, failed)]);
    }

    /// The branch this run's work is on.
    fn item(&self) -> String {
        format!("rigger/item/{}", self.id)
    }

    /// The piece `unit` lands on the run's branch, which is then at the commit answered.
    pub(crate) fn lands(&self, unit: &str) -> String {
        let at = |rev: &str| git_answer(self.root, &["rev-parse", "--verify", "-q", rev]);
        let before = at(&self.item()).or_else(|| at("main")).unwrap();
        let commit = work_on(self.root, &self.item(), &format!("{}-{unit}", self.id));
        self.records(landed_as(unit, &commit, &before));
        commit
    }

    /// The piece `unit` lands on the run's branch, having made each of `texts` what [`RATES`] holds by a
    /// commit of its own. The last of them.
    fn lands_writing(&self, unit: &str, texts: &[String]) -> String {
        let before = git_answer(self.root, &["rev-parse", "--verify", "-q", &self.item()]);
        let before = before.unwrap_or_else(|| git_out(self.root, &["rev-parse", "main"]));
        for text in texts {
            commits(self.root, &self.item(), || put(self.root, RATES, text));
        }
        let commit = git_out(self.root, &["rev-parse", &self.item()]);
        self.records(landed_as(unit, &commit, &before));
        commit
    }

    /// The piece `unit` whole, as [`Run::builds`] has it, that answers `says` of [`RATES`] and made each
    /// of `texts` what that holds.
    fn writes(&self, unit: &str, says: (&str, Value), texts: &[String]) -> Event {
        let spawn = format!("{unit}/implementer#0");
        let (key, words) = says;
        let told = self.tells(&spawn, json!([{"path": RATES, key: words}]));
        self.hands_back(&spawn);
        self.is_approved(&spawn);
        self.lands_writing(unit, texts);
        told
    }

    /// The piece `unit` whole: its writer tells `files` and hands it back, the judge approves it and it
    /// lands on the run's branch. The record its account is.
    fn builds(&self, unit: &str, files: Value) -> Event {
        let spawn = format!("{unit}/implementer#0");
        let told = self.tells(&spawn, files);
        self.is_whole(&spawn);
        told
    }

    /// The piece `unit` whole, as [`Run::builds`] has it, whose writer tells what `parts` of the project are
    /// for.
    fn builds_parts(&self, unit: &str, parts: Value) -> Event {
        let spawn = format!("{unit}/implementer#0");
        let told = self.tells_of_parts(self.root, &spawn, parts);
        self.is_whole(&spawn);
        told
    }

    /// The piece `unit` whole, made in a tree of its own, which starts at the run's branch: its writer makes
    /// there a commit for each of `work`, by which the files it gives hold what each does and those it names are
    /// there no more, tells there what `parts` of the project are for, and the last commit lands. The record
    /// its account is.
    fn builds_in_its_tree(&self, unit: &str, work: &[Work], parts: Value) -> Event {
        let at = |rev: &str| git_answer(self.root, &["rev-parse", "--verify", "-q", rev]);
        let before = at(&self.item()).or_else(|| at("main")).unwrap();
        let beside = tempfile::tempdir().unwrap();
        let tree = beside.path().join(format!("{}-{unit}", self.id));
        let tree = linked_worktree(self.root, tree);
        let git = |args: &[&str]| git_ok_with_identity(&tree, args);
        git(&["reset", "-q", "--hard", &before]);
        for (files, gone) in work {
            for file in *gone {
                git(&["rm", "-q", file]);
            }
            files.iter().for_each(|(file, text)| put(&tree, file, text));
            git(&["commit", "-q", "-m", "work"]);
        }
        let commit = git_out(&tree, &["rev-parse", "HEAD"]);

        let spawn = format!("{unit}/implementer#0");
        let told = self.tells_of_parts(&tree, &spawn, parts);
        self.hands_back(&spawn);
        self.is_approved(&spawn);
        git_ok_with_identity(self.root, &["branch", "-f", &self.item(), &commit]);
        self.records(landed_as(unit, &commit, &before));
        told
    }

    /// The piece `spawn` writes, whose account it told, is handed back, approved and lands.
    fn is_whole(&self, spawn: &str) {
        self.hands_back(spawn);
        self.is_approved(spawn);
        self.lands(unit_of(spawn).unwrap());
    }

    /// The main line takes all this run landed by one squash, and is then at the commit answered.
    pub(crate) fn reaches_main(&self) -> String {
        squash(self.root, &self.item())
    }

    /// This run's landing is recorded by hand, found with `main` at `commit`.
    fn is_landed_by_hand(&self, commit: &str) {
        let landed = json!({"run": self.id, "base": "main", "commit": commit});
        let record = json!({"id": format!("landed-{}", self.id), "summary": "", "landed": landed});
        run_rigger_ok(
            self.root,
            &["emit", TYPE_DECISION_MADE, &record.to_string()],
        );
    }
}

/// Commit what `change` stages to the branch `on` of `root`, made from `main` where there is none, and
/// answer that commit, `main` checked out again.
fn commits(root: &Path, on: &str, change: impl FnOnce()) -> String {
    let git = |args: &[&str]| git_ok_with_identity(root, args);
    if git_answer(root, &["rev-parse", "--verify", "-q", on]).is_none() {
        git(&["branch", on, "main"]);
    }
    git(&["checkout", "-q", on]);
    change();
    git(&["commit", "-q", "--allow-empty", "-m", "work"]);
    git(&["checkout", "-q", "main"]);
    git_out(root, &["rev-parse", on])
}

/// Stage `text` as what the file `file` of `root` holds.
fn put(root: &Path, file: &str, text: &str) {
    write_file(&root.join(file), text.as_bytes());
    git_ok_with_identity(root, &["add", file]);
}

/// Thirty lines, each of `edits` in place of the one of its number.
fn rates(edits: &[(usize, &str)]) -> String {
    let line = |at: usize| {
        let edit = edits.iter().find(|(of, _)| *of == at);
        edit.map_or(format!("rate {at}\n"), |(_, text)| format!("{text}\n"))
    };
    (1..=30).map(line).collect()
}

/// `main` of `root` takes the branch `from` by `way`, one of [`WAYS`], and is then at the commit answered.
fn takes(root: &Path, way: &str, from: &str) -> String {
    let way: &[&str] = match way {
        "a squash" => return squash(root, from),
        "a merge" => &["--no-ff", "-m", "land"],
        _ => &["--ff-only"],
    };
    git_ok_with_identity(root, &[&["merge", "-q"], way, &[from]].concat());
    git_out(root, &["rev-parse", "main"])
}

/// A project on `main` that holds [`RATES`], on which the run `first` of the clone `here` landed an
/// account of it. That account's record.
fn project_with_rates() -> (tempfile::TempDir, Event) {
    project_with_rates_on("main")
}

/// [`project_with_rates`], where that run took `base` for its main line: `main`, or `origin/main`, which is then
/// where `main` is.
fn project_with_rates_on(base: &str) -> (tempfile::TempDir, Event) {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let base_is_at_main = || {
        if base != "main" {
            origin_is_at(root, "main");
        }
    };
    commits(root, "main", || put(root, RATES, &rates(&[])));
    base_is_at_main();
    let first = Run::on(root, ["first", "here"], base, judged());
    let told = first.writes(
        "u",
        ("account", json!("The rates.")),
        &[rates(&[(1, "one")])],
    );
    first.reaches_main();
    base_is_at_main();
    (dir, told)
}

/// The result of the session `spawn`.
fn result_of(spawn: &str) -> Event {
    ev_value(TYPE_SPAWN_RESULT, json!({"id": spawn, "output": "done"}))
}

/// The mark that `unit` came to `status` in its attempt `attempt`.
fn status(unit: &str, status: &str, attempt: u32) -> Event {
    ev_value(TYPE_UNIT_STATUS, json!({"id": unit, "status": status}))
        .with_meta(META_REPLAY_KEY, format!("{unit}/{status}#{attempt}"))
}

/// A panel of a lens whose judge decides.
fn judged() -> ReviewPanel {
    ReviewPanel {
        lenses: vec!["lens".to_string()],
        adjudicator: "judge".to_string(),
        ..ReviewPanel::default()
    }
}

/// The one answer that `FILE` is for what `words` say.
fn is_for(words: &str) -> Value {
    json!([{"path": FILE, "account": words}])
}

/// What a person at a terminal reads of what the file `path` of `root` is for, the same as an agent does.
fn read(root: &Path, path: &str) -> Vec<String> {
    let printed = run_rigger_ok(root, &["graph", "--show", path]);
    let account = (printed.lines()).skip_while(|line| !line.starts_with(PART_STANDS));
    let account: Vec<String> = account.map(str::to_string).collect();
    let mut session = McpSession::start(root);
    let answer = session.graph_tool(json!({"show": path}));
    session.finish_cleanly();
    assert_eq!(answer["account"], json!(account), "{path}: {answer}");
    account
}

/// `text` of who told `words` in `record`.
pub(crate) fn said(text: &str, record: &Event, words: &str) -> String {
    let at = utc(record.recorded_at);
    let of = |key: &str| record.meta[key].as_str();
    let slots = [
        ("by", of(META_SPAWN)),
        ("run", of(META_RUN_ID)),
        ("at", &at),
        ("words", words),
    ];
    fill(text, &slots)
}

/// How the account of `words` reads that `record` holds: called `called`, in the form `form`, and with
/// `more` said of it; the one that stands, that nothing changed its file since it landed.
fn account(called: &str, form: &str, words: &str, record: &Event, more: &[String]) -> Vec<String> {
    let head = fill(form, &[("account", called), ("words", words)]);
    let written = said(PART_WRITTEN, record, "");
    let since = (called == PART_STANDS).then(|| changes([0, 0, 0]));
    [&[head, written], more, since.as_slice()].concat()
}

/// How many changes reached a file since its account landed: with an answer, with none, and of which
/// neither can be told.
fn changes(each: [usize; 3]) -> String {
    let [answered, unanswered, untold] = each.map(|many| many.to_string());
    let slots = [
        ("answered", &*answered),
        ("unanswered", &unanswered),
        ("untold", &untold),
    ];
    fill(PART_CHANGES, &slots)
}

/// `account`, one that stands, with `count` in place of what it says of the changes since.
fn counted(mut account: Vec<String>, count: String) -> Vec<String> {
    account.pop();
    account.push(count);
    account
}

/// What is read of what changed the file `path` of `root` since its account landed.
fn changed(root: &Path, path: &str) -> Vec<String> {
    let mut lines = read(root, path);
    let count = [PART_CHANGES, PART_CHANGES_UNTOLD, PART_GONE]
        .map(|text| text.split(['{', ':']).next().unwrap());
    lines.retain(|line| count.iter().any(|of| line.starts_with(of)));
    lines
}

/// That the judge approved it, and that the judge sent it back.
fn approved() -> String {
    fill(PART_REVIEWED, &[("who", "judge")])
}
fn refused() -> String {
    fill(PART_REFUSED, &[("who", "judge")])
}

/// That it was written without sight of the account of the piece `unit` of the run `run`.
fn unseen([unit, run]: [&str; 2]) -> String {
    fill(PART_UNSEEN, &[("unit", unit), ("run", run)])
}

/// What no account stands of, followed by `others`.
fn none_recorded(others: &[Vec<String>]) -> Vec<String> {
    [vec![PART_NOT_RECORDED.to_string()], others.concat()].concat()
}

/// What `record` holds of which account existed for its writer, for each of its answers.
fn existed(record: &Event) -> Vec<Value> {
    let record: Value = record.decode().unwrap();
    let files = record["account"]["files"].as_array().unwrap();
    files.iter().map(|answer| answer["over"].clone()).collect()
}

/// That the account of the piece `unit` of the run `run` existed for a writer.
fn that_of([unit, run]: [&str; 2]) -> Value {
    json!({"account": {"run": run, "unit": unit}})
}

/// Move what ended runs leave to the archive, the clone at `clone` having started another run since.
fn reset_runs(root: &Path, clone: &str) {
    Run::on(root, ["the-next", clone], "main", judged());
    run_rigger_ok(root, &["reset", "--runs"]);
    let kept = read_run_events(root);
    let asked = kept.iter().any(|e| e.type_ == TYPE_SPAWN_REQUESTED);
    assert!(
        !asked,
        "premise: no request of an ended run is on the log yet"
    );
}

/// GIVEN a run whose piece says of five files what each is for, what it knew of it, that nobody writes it
/// or that it leaves it without an account, WHEN that run is on the main line, THEN each reads so at a
/// terminal and to an agent alike, a file the graph holds and one it holds no node of; a file nobody ever
/// spoke of reads "not recorded"; and a path that is no file, and a definition, are answered as they
/// were.
#[test]
fn a_file_is_told_what_it_is_for_whether_or_not_the_graph_holds_it() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    for file in ["src/held.rs", "src/silent.rs", "silent.dat"] {
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(file), "pub fn work_on() {}\n").unwrap();
        git_ok_with_identity(root, &["add", file]);
    }
    git_ok_with_identity(root, &["commit", "-q", "-m", "the code"]);
    let run = Run::of(root, "r");
    let files = json!([
        {"path": "src/held.rs", "account": "It asks\nfor work."},
        {"path": FILE, "account": "The rates we charge."},
        {"path": "data/part.dat", "only": "It is read at the start."},
        {"path": "data/made.dat", "generated": "Made by make. Do not edit."},
        {"path": "data/left.dat", "not_recorded": true},
    ]);
    let told = run.builds("u", files);
    assert_eq!(existed(&told), vec![json!("none"); 5]);

    let pending = |form: &str, words: &str| {
        none_recorded(&[account(PART_PENDING, form, words, &told, &[approved()])])
    };
    assert_eq!(
        read(root, FILE),
        pending(PART_WHOLE, "The rates we charge.")
    );

    run.reaches_main();
    let stands = |form: &str, words: &str| account(PART_STANDS, form, words, &told, &[approved()]);
    let cases = [
        ("src/held.rs", stands(PART_WHOLE, "It asks for work.")),
        (FILE, stands(PART_WHOLE, "The rates we charge.")),
        (
            "data/part.dat",
            stands(PART_ONLY, "It is read at the start."),
        ),
        (
            "data/made.dat",
            stands(PART_GENERATED, "Made by make. Do not edit."),
        ),
        ("data/left.dat", none_recorded(&[])),
        ("src/silent.rs", none_recorded(&[])),
        ("silent.dat", none_recorded(&[])),
    ];
    for (path, expected) in cases {
        assert_eq!(read(root, path), expected, "{path}");
    }

    let mut session = McpSession::start(root);
    for no_file in ["src/hled.rs", "src/held.rs::work_on"] {
        let printed = run_rigger_ok(root, &["graph", "--show", no_file]);
        let told = (printed.lines()).any(|line| line.starts_with(PART_STANDS));
        assert!(!told, "{no_file}: {printed}");
        let answer = session.graph_tool(json!({"show": no_file}));
        assert_eq!(answer.get("account"), None, "{no_file}: {answer}");
    }
    session.finish_cleanly();
}

/// GIVEN a file whose account a run's writer told and that the tree asked in does not hold, WHEN a decision
/// names it, so that the graph holds a node of it, THEN it reads as before: pending, and once the run is on
/// the main line as what the file is for.
#[test]
fn a_file_reads_the_same_once_a_decision_names_it() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let run = Run::of(root, "r");
    let told = run.builds("u", is_for("The rates we charge."));
    let decided = json!({"id": "d", "summary": "s", "governs": [FILE]}).to_string();
    run_rigger_ok(root, &["emit", TYPE_DECISION_MADE, &decided]);
    let shown = run_rigger_ok(root, &["graph", "--show", FILE]);
    let site = format!("site: {FILE}:0   kind artifact");
    assert!(
        shown.contains(&site),
        "premise: the graph holds it: {shown}"
    );

    let of = |called: &str| {
        let words = "The rates we charge.";
        account(called, PART_WHOLE, words, &told, &[approved()])
    };
    assert_eq!(read(root, FILE), none_recorded(&[of(PART_PENDING)]));
    run.reaches_main();
    assert_eq!(read(root, FILE), of(PART_STANDS));
}

/// GIVEN a run whose writer knew only a part of a file that had no account, and another whose writer told
/// the whole of what it is for, WHEN both reach the main line, THEN the whole account stands whichever came
/// last: where the part did, it reads beside it, and where the whole did, as what it replaced.
#[test]
fn what_a_writer_knew_of_a_part_never_replaces_a_whole_account() {
    for order in [["whole", "part"], ["part", "whole"]] {
        let (dir, _) = project_on_main();
        let root = dir.path();
        let runs = ["part", "whole"].map(|id| Run::of(root, id));
        let [part, whole] = &runs;
        let knew = part.builds(
            "u",
            json!([{"path": FILE, "only": "It is read at the start."}]),
        );
        let told = whole.builds("u", is_for("The rates we charge."));
        assert_eq!([existed(&knew), existed(&told)], [["none"], ["none"]]);
        for id in order {
            runs.iter().find(|run| run.id == id).unwrap().reaches_main();
        }
        let is_last = order[1] == "whole";
        let more = match is_last {
            true => vec![approved(), unseen(["u", "part"])],
            false => vec![approved()],
        };
        let called = if is_last { PART_REPLACED } else { PART_BESIDE };
        let words = "It is read at the start.";
        let expected = [
            account(
                PART_STANDS,
                PART_WHOLE,
                "The rates we charge.",
                &told,
                &more,
            ),
            account(called, PART_ONLY, words, &knew, &[approved()]),
        ]
        .concat();
        assert_eq!(read(root, FILE), expected, "{order:?}");
    }
}

/// GIVEN a piece that was sent back and attempted again, whose builder told its account once more in its
/// meeting, and one whose last session has not handed back, WHEN its file is asked for, THEN it reads by
/// its last hand-back alone, as told last in the meeting; a file only the first attempt spoke of reads
/// "not recorded"; and after `rigger reset --runs` the answers are the same.
#[test]
fn a_piece_reads_by_its_last_hand_back_and_what_its_builder_told_in_the_meeting_since() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let run = Run::of(root, "r");
    let dropped = "data/dropped.dat";
    let both = json!([
        {"path": FILE, "account": "As it was first."},
        {"path": dropped, "account": "Made by the first attempt."},
    ]);
    let first = run.tells("u/implementer#0", both);
    assert_eq!(read(root, FILE), none_recorded(&[]), "not handed back");
    run.hands_back("u/implementer#0");
    run.is_sent_back("u/implementer#0");
    let words = "Made by the first attempt.";
    let sent_back = account(PART_PENDING, PART_WHOLE, words, &first, &[refused()]);
    assert_eq!(read(root, dropped), none_recorded(&[sent_back]));

    run.tells("u/implementer#1", is_for("As the second attempt has it."));
    run.hands_back("u/implementer#1");
    let last = run.tells("u/implementer#1~turn1", is_for("As the meeting left it."));
    run.is_approved("u/implementer#1");
    run.lands("u");
    run.reaches_main();

    let other = Run::of(root, "going");
    let over = other.tells("u/implementer#0", is_for("As another has it."));
    other.hands_back("u/implementer#0");
    assert_eq!(existed(&over), [that_of(["u", "r"])]);
    let to_come = PART_REVIEW_TO_COME.to_string();
    let expected = [
        account(
            PART_STANDS,
            PART_WHOLE,
            "As the meeting left it.",
            &last,
            &[approved()],
        ),
        account(
            PART_PENDING,
            PART_WHOLE,
            "As another has it.",
            &over,
            &[to_come],
        ),
    ]
    .concat();
    for when in ["before", "after"] {
        assert_eq!(read(root, FILE), expected, "{when} the reset");
        assert_eq!(read(root, dropped), none_recorded(&[]), "{when} the reset");
        if when == "before" {
            reset_runs(root, "r");
        }
    }
}

/// GIVEN two pieces of one run that both wrote a file's account, the one that landed first having told
/// its account again after the other told its own, WHEN the run reaches the main line in one squash, THEN
/// the later to land stands, and says that it was written without sight of the one it replaced.
#[test]
fn of_two_pieces_of_a_run_the_later_to_land_stands() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let run = Run::of(root, "r");
    let later = run.tells("v/implementer#0", is_for("As v has it."));
    run.tells("u/implementer#0", is_for("As u had it."));
    run.hands_back("u/implementer#0");
    run.hands_back("v/implementer#0");
    let earlier = run.tells("u/implementer#0~turn1", is_for("As u has it."));
    for unit in ["u", "v"] {
        run.is_approved(&format!("{unit}/implementer#0"));
        run.lands(unit);
    }
    run.reaches_main();

    let more = [approved(), unseen(["u", "r"])];
    let expected = [
        account(PART_STANDS, PART_WHOLE, "As v has it.", &later, &more),
        account(
            PART_REPLACED,
            PART_WHOLE,
            "As u has it.",
            &earlier,
            &[approved()],
        ),
    ]
    .concat();
    assert_eq!(read(root, FILE), expected);
}

/// GIVEN two runs of two clones that each wrote a file's account, WHEN they reach the main line in the
/// order they started or in the other, and one look of `rigger watch` finds both or none ever looks, THEN
/// the later on the main line stands and the other reads as replaced.
#[test]
fn of_two_runs_the_later_on_the_main_line_stands_whichever_started_first() {
    for (watched, order) in [
        (true, ["one", "two"]),
        (true, ["two", "one"]),
        (false, ["one", "two"]),
        (false, ["two", "one"]),
    ] {
        let case = format!("{order:?}, watched: {watched}");
        let (dir, _) = project_on_main();
        let root = dir.path();
        let runs = ["one", "two"].map(|id| Run::of(root, id));
        let told = runs.each_ref().map(|run| {
            let words = format!("As {} has it.", run.id);
            (run.id, run.builds("u", is_for(&words)), words)
        });
        for id in order {
            runs.iter().find(|run| run.id == id).unwrap().reaches_main();
        }
        if watched {
            run_rigger_ok(root, &["watch", "--once"]);
        }
        let landed = read_run_events(root);
        let landed = (landed.iter()).filter_map(|e| e.decode::<Value>()?.get("landed").cloned());
        assert_eq!(landed.count(), if watched { 2 } else { 0 }, "{case}");

        let [(_, earlier, was), (_, later, is)] =
            order.map(|id| told.iter().find(|(of, ..)| *of == id).unwrap());
        let more = [approved(), unseen(["u", order[0]])];
        let expected = [
            account(PART_STANDS, PART_WHOLE, is, later, &more),
            account(PART_REPLACED, PART_WHOLE, was, earlier, &[approved()]),
        ]
        .concat();
        assert_eq!(read(root, FILE), expected, "{case}");
    }
}

/// GIVEN a file with an account on the main line and a run two of whose pieces each wrote it and its
/// account anew, the second over the first's very line, WHEN the run reaches the main line by a squash, by
/// one for each piece, by a merge commit or by a fast-forward, which then rewrites the file, and no watch
/// looks, THEN the second's account stands, the others read as replaced, and the first's of another file
/// stands too.
#[test]
fn an_account_stands_however_its_work_reached_the_main_line() {
    const REWRITTEN: &str = "rates.dat";
    const KEPT: &str = "data/u.dat";
    for way in ["a squash", "a squash a piece", "a merge", "a fast-forward"] {
        let (dir, _) = project_on_main();
        let root = dir.path();
        let git = |args: &[&str]| {
            git_ok_with_identity(root, args);
        };
        let writes = |text: &str| {
            write_file(&root.join(REWRITTEN), text.as_bytes());
            git(&["add", REWRITTEN]);
            git(&["commit", "-q", "-m", text]);
            git_out(root, &["rev-parse", "HEAD"])
        };
        let of_it = |words: &str| json!({"path": REWRITTEN, "account": words});
        let before = Run::of(root, "before");
        let first = before.builds("u", json!([of_it("As it was.")]));
        before.reaches_main();

        let run = Run::of(root, "r");
        git(&["branch", &run.item()]);
        let lands = |unit: &str, files: Value| {
            let writer = format!("{unit}/implementer#0");
            let told = run.tells(&writer, files);
            run.hands_back(&writer);
            run.is_approved(&writer);
            let made_on = git_out(root, &["rev-parse", &run.item()]);
            git(&["checkout", "-q", &run.item()]);
            let commit = writes(&format!("as {unit} has it\n"));
            git(&["checkout", "-q", "main"]);
            run.records(landed_as(unit, &commit, &made_on));
            (told, commit)
        };
        let kept = json!({"path": KEPT, "account": "Of u alone."});
        let (by_u, commit_u) = lands("u", json!([of_it("As u has it."), kept]));
        let (by_v, commit_v) = lands("v", json!([of_it("As v has it.")]));
        match way {
            "a squash" => drop(run.reaches_main()),
            "a squash a piece" => {
                for commit in [&commit_u, &commit_v] {
                    git(&["cherry-pick", "--no-commit", commit]);
                    git(&["commit", "-q", "-m", "land"]);
                }
            }
            "a merge" => git(&["merge", "-q", "--no-ff", "-m", "land", &run.item()]),
            _ => git(&["merge", "-q", "--ff-only", &run.item()]),
        }
        writes("as the base has it\n");

        let of = |called: &str, words: &str, record: &Event| {
            account(called, PART_WHOLE, words, record, &[approved()])
        };
        let expected = [
            counted(of(PART_STANDS, "As v has it.", &by_v), changes([0, 1, 0])),
            of(PART_REPLACED, "As u has it.", &by_u),
            of(PART_REPLACED, "As it was.", &first),
        ]
        .concat();
        assert_eq!(read(root, REWRITTEN), expected, "{way}");
        let stands = of(PART_STANDS, "Of u alone.", &by_u);
        assert_eq!(read(root, KEPT), stands, "{way}");
    }
}

/// GIVEN an account on the main line and a writer at work in its piece's own tree, WHEN it answers there
/// through `rigger emit` or its session's `rigger_emit`, THEN the account that stands is recorded as the
/// one it answered about; and WHEN a file is asked for there, THEN what is told is what the main checkout
/// tells, and a file that tree alone holds reads "not recorded".
#[test]
fn a_writer_in_its_pieces_own_tree_answers_about_the_account_that_stands() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let one = Run::of(root, "one");
    let told = one.builds("u", is_for("As one has it."));
    one.reaches_main();

    let beside = tempfile::tempdir().unwrap();
    let tree = linked_worktree(root, beside.path().join("piece"));
    let run = Run::of(root, "r");
    let writer = "u/implementer#0";
    let holds = json!([{"path": FILE, "holds": true}]);
    let held = run.tells_in(&tree, writer, holds.clone());
    assert_eq!(existed(&held), [that_of(["u", "one"])]);

    let by_tool = run.tells_by_its_tool(&tree, writer, holds);
    assert!(by_tool.position > held.position, "the tool recorded it");
    assert_eq!(existed(&by_tool), [that_of(["u", "one"])]);

    let more = [approved()];
    let stands = account(PART_STANDS, PART_WHOLE, "As one has it.", &told, &more);
    assert_eq!(read(root, FILE), stands);
    assert_eq!(read(&tree, FILE), stands);
    write_file(&tree.join("new.dat"), b"new");
    assert_eq!(read(&tree, "new.dat"), none_recorded(&[]));
}

/// GIVEN a file whose account stands on the main line and a writer's own tree in which it has another name,
/// WHEN the writer says there that the account holds, through `rigger emit` or its session's `rigger_emit`,
/// THEN the account of the file's old path is recorded as the one it answered about; and WHEN git cannot tell
/// what that tree renamed, THEN it is recorded that which one existed could not be told.
#[test]
fn a_renamed_files_answer_is_of_the_account_of_its_old_path() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let one = Run::of(root, "one");
    one.builds("u", json!([{"path": "one-u", "account": "The rates."}]));
    one.reaches_main();

    let beside = tempfile::tempdir().unwrap();
    let tree = linked_worktree(root, beside.path().join("piece"));
    git_ok_with_identity(&tree, &["mv", "one-u", "renamed"]);
    let run = Run::of(root, "r");
    let writer = "u/implementer#0";
    let holds = json!([{"path": "renamed", "holds": true}]);
    let by_emit = run.tells_in(&tree, writer, holds.clone());
    let by_tool = run.tells_by_its_tool(&tree, writer, holds);
    assert!(by_tool.position > by_emit.position, "the tool recorded it");
    for (surface, held) in [("rigger emit", by_emit), ("rigger_emit", by_tool)] {
        assert_eq!(existed(&held), [that_of(["u", "one"])], "{surface}");
    }

    // Git stages no tree that holds a repository with no commit.
    std::fs::create_dir(tree.join("nested")).unwrap();
    git_ok_with_identity(tree.join("nested"), &["init", "-q"]);
    let holds = json!([{"path": "renamed", "holds": true}]);
    assert_eq!(existed(&run.tells_in(&tree, writer, holds)), [UNTOLD]);
}

/// GIVEN two clones on one record, WHEN a run of the first has landed and its watch found that, THEN the
/// second, which holds none of that run's commits, reads its account as the one that stands, with no count
/// of the changes since, beside one
/// pending of a run whose work it has not got either, and its writer's answer is about that account; WHEN
/// another run lands, THEN the second cannot tell their order until it fetches the main line, and then
/// reads the later as standing, with the count once its own main line has moved there.
#[test]
fn a_clone_reads_the_accounts_of_runs_whose_commits_it_has_not_got() {
    let (dir, _, beside) = two_clones();
    let root = dir.path();
    let other = beside.path().join("ran");
    let lands = |run: &Run| {
        run.reaches_main();
        run_rigger_ok(root, &["watch", "--once"]);
    };
    let [one, two] = ["one", "two"].map(|id| Run::of(root, id));
    let first = one.builds("u", is_for("As one has it."));
    lands(&one);
    let second = two.builds("u", is_for("As two has it."));
    let of = |called: &str, words: &str, record: &Event| {
        account(called, PART_WHOLE, words, record, &[approved()])
    };
    let pending = of(PART_PENDING, "As two has it.", &second);
    let stands = of(PART_STANDS, "As one has it.", &first);
    let expected = [&stands[..], &pending].concat();
    assert_eq!(read(root, FILE), expected, "where they ran");
    let cannot_tell = || PART_CHANGES_UNTOLD.to_string();
    let expected = [counted(stands, cannot_tell()), pending].concat();
    assert_eq!(read(&other, FILE), expected, "in the other clone");

    let theirs = Run::of(root, "theirs");
    let holds = json!([{"path": FILE, "holds": true}]);
    let held = theirs.tells_in(&other, "u/implementer#0", holds);
    assert_eq!(existed(&held), [that_of(["u", "one"])]);

    lands(&two);
    let stands = of(PART_STANDS, "As two has it.", &second);
    let replaced = of(PART_REPLACED, "As one has it.", &first);
    let later = [&stands[..], &replaced].concat();
    let unordered = [
        vec![PART_CANNOT_TELL.to_string()],
        of(PART_UNORDERED, "As two has it.", &second),
        of(PART_UNORDERED, "As one has it.", &first),
    ]
    .concat();
    assert_eq!(read(root, FILE), later, "where they ran");
    assert_eq!(read(&other, FILE), unordered, "before the fetch");
    git_ok_with_identity(&other, &["fetch", "-q", "origin", "main"]);
    let behind = [counted(stands, cannot_tell()), replaced].concat();
    assert_eq!(read(&other, FILE), behind, "after the fetch");
    git_ok_with_identity(&other, &["merge", "-q", "--ff-only", "origin/main"]);
    assert_eq!(read(&other, FILE), later, "once its own main line is there");
}

/// GIVEN two runs whose landings a person recorded by hand, each with work git does not show, WHEN the
/// file both wrote of is asked for, THEN both accounts are given and neither stands; an answer emitted
/// then, as one emitted while git cannot read the other's base, is taken and recorded as one of which it
/// could not be told which account existed, and its `holds` confirms nothing; and an account written so
/// that is the latest on the main line stands, saying that.
#[test]
fn where_the_order_cannot_be_told_none_stands_and_an_answer_is_taken_all_the_same() {
    let (dir, start) = project_on_main();
    let root = dir.path();
    let [one, two] = ["one", "two"].map(|id| {
        let run = Run::of(root, id);
        let told = run.builds("u", is_for(&format!("As {id} has it.")));
        run.is_landed_by_hand(&start);
        told
    });
    let either = |record: &Event, words: &str| {
        account(PART_UNORDERED, PART_WHOLE, words, record, &[approved()])
    };
    let unordered = [
        vec![PART_CANNOT_TELL.to_string()],
        either(&two, "As two has it."),
        either(&one, "As one has it."),
    ]
    .concat();
    assert_eq!(read(root, FILE), unordered);

    let holds = Run::of(root, "holds");
    let held = holds.builds("u", json!([{"path": FILE, "holds": true}]));
    assert_eq!(existed(&held), [UNTOLD]);
    holds.reaches_main();
    assert_eq!(read(root, FILE), unordered);

    let last = Run::of(root, "last");
    let written = last.builds("u", is_for("As it is now."));
    assert_eq!(existed(&written), [UNTOLD]);
    last.reaches_main();
    let more = [approved(), PART_SIGHT_UNTOLD.to_string()];
    let replaced = |record: &Event, words: &str| {
        account(PART_REPLACED, PART_WHOLE, words, record, &[approved()])
    };
    let expected = [
        account(PART_STANDS, PART_WHOLE, "As it is now.", &written, &more),
        replaced(&two, "As two has it."),
        replaced(&one, "As one has it."),
    ]
    .concat();
    assert_eq!(read(root, FILE), expected);
}

/// GIVEN a run on a base this clone does not hold, WHEN another's writer confirms or disputes the account
/// it wrote, THEN the answer is taken and recorded as one of which it could not be told which account
/// existed; and WHEN git shows both on their bases, THEN that account stands, neither confirmed nor
/// disputed.
#[test]
fn an_answer_given_while_git_fails_neither_confirms_nor_disputes() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let apart = Run::on(root, ["apart", "apart"], "release", judged());
    let told = apart.builds("u", is_for("The rates we charge."));
    let run = Run::of(root, "r");
    let held = run.builds("u", json!([{"path": FILE, "holds": true}]));
    let disputed = run.builds("v", json!([{"path": FILE, "no_longer": "They moved."}]));
    for answer in [&held, &disputed] {
        assert_eq!(existed(answer), [UNTOLD]);
    }
    let cannot_tell = [
        vec![PART_CANNOT_TELL.to_string()],
        account(
            PART_UNORDERED,
            PART_WHOLE,
            "The rates we charge.",
            &told,
            &[approved()],
        ),
    ]
    .concat();
    assert_eq!(read(root, FILE), cannot_tell);

    run.reaches_main();
    git_ok_with_identity(root, &["branch", "release", &apart.item()]);
    let stands = account(
        PART_STANDS,
        PART_WHOLE,
        "The rates we charge.",
        &told,
        &[approved()],
    );
    assert_eq!(read(root, FILE), stands);
}

/// GIVEN a run that landed three pieces and handed the fourth back, for its gates or because its reviewers
/// sent it back, WHEN a person merges the run's branch by hand, and the fourth's own too, THEN the three
/// accounts stand and the fourth's is pending, saying who refused it where somebody did; and after
/// `rigger reset --runs` the answers are the same.
#[test]
fn a_piece_handed_back_is_pending_though_its_run_was_merged_by_hand() {
    for (cause, why) in [
        ("reject", refused()),
        ("gate-red", PART_REVIEW_ENDED.to_string()),
    ] {
        let (dir, _) = project_on_main();
        let root = dir.path();
        let run = Run::of(root, "r");
        let of = |unit: &str| json!([{"path": format!("data/{unit}.dat"), "account": unit}]);
        let landed = ["u", "v", "w"].map(|unit| (unit, run.builds(unit, of(unit))));
        let writer = "x/implementer#0";
        let handed_back = run.tells(writer, of("x"));
        run.hands_back(writer);
        if cause == "reject" {
            run.is_judged(writer);
        }
        run.fails(writer, cause);
        run.records([ev_value(TYPE_UNIT_ESCALATED, json!({"id": "x"}))]);
        run.reaches_main();
        work_on(root, "rigger/unit/x", "x-apart");
        squash(root, "rigger/unit/x");

        let pending = account(PART_PENDING, PART_WHOLE, "x", &handed_back, &[why]);
        for when in ["before", "after"] {
            for (unit, told) in &landed {
                let stands = account(PART_STANDS, PART_WHOLE, unit, told, &[approved()]);
                let path = format!("data/{unit}.dat");
                assert_eq!(read(root, &path), stands, "{cause}, {when} the reset");
            }
            let fourth = read(root, "data/x.dat");
            let expected = none_recorded(std::slice::from_ref(&pending));
            assert_eq!(fourth, expected, "{cause}, {when} the reset");
            if when == "before" {
                reset_runs(root, "r");
            }
        }
    }
}

/// GIVEN a piece that landed in its run and was taken back there, WHEN the run reaches the main line, THEN
/// that piece's account does not stand and another's does.
#[test]
fn an_account_of_a_piece_taken_back_in_its_run_does_not_stand() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let run = Run::of(root, "r");
    let taken = run.builds("u", is_for("As u has it."));
    let commit = git_out(root, &["rev-parse", &run.item()]);
    let failed = json!({"id": "u", "attempts": 1, "attempt": 0, "cause": "compensated"});
    let failed = ev_value(TYPE_UNIT_FAILED, failed);
    run.records([failed.with_meta(META_COMPENSATED, &commit)]);
    let kept = run.builds(
        "v",
        json!([{"path": "data/v.dat", "account": "As v has it."}]),
    );
    run.reaches_main();

    let pending = account(
        PART_PENDING,
        PART_WHOLE,
        "As u has it.",
        &taken,
        &[approved()],
    );
    assert_eq!(read(root, FILE), none_recorded(&[pending]));
    let stands = account(
        PART_STANDS,
        PART_WHOLE,
        "As v has it.",
        &kept,
        &[approved()],
    );
    assert_eq!(read(root, "data/v.dat"), stands);
}

/// GIVEN a file with an account on the main line and a run whose first piece wrote it anew, WHEN its
/// second says that the account holds, which part of it no longer does, or writes its own, THEN that is
/// of the first piece's account and not of the one on the main line: it confirms it, disputes it, or
/// replaces it with nothing said of a want of sight.
#[test]
fn a_piece_answers_for_the_account_an_earlier_piece_of_its_run_wrote() {
    let answers = [
        json!([{"path": FILE, "holds": true}]),
        json!([{"path": FILE, "no_longer": "The rates moved."}]),
        is_for("As v has it."),
    ];
    for (at, answer) in answers.into_iter().enumerate() {
        let (dir, _) = project_on_main();
        let root = dir.path();
        let before = Run::of(root, "before");
        let first = before.builds("u", is_for("As it was."));
        before.reaches_main();
        let run = Run::of(root, "r");
        let anew = run.builds("u", is_for("As u has it."));
        let second = run.builds("v", answer);
        run.reaches_main();
        assert_eq!(existed(&first), ["none"]);
        assert_eq!(existed(&anew), [that_of(["u", "before"])]);
        assert_eq!(existed(&second), [that_of(["u", "r"])]);

        let replaced = |words: &str, record: &Event| {
            account(PART_REPLACED, PART_WHOLE, words, record, &[approved()])
        };
        let of_u = |more: String| {
            let more = [approved(), more];
            account(PART_STANDS, PART_WHOLE, "As u has it.", &anew, &more)
        };
        let expected = match at {
            0 => of_u(said(PART_CONFIRMED, &second, "")),
            1 => of_u(said(PART_DISPUTED, &second, "The rates moved.")),
            _ => {
                let own = account(
                    PART_STANDS,
                    PART_WHOLE,
                    "As v has it.",
                    &second,
                    &[approved()],
                );
                [own, replaced("As u has it.", &anew)].concat()
            }
        };
        let expected = [expected, replaced("As it was.", &first)].concat();
        assert_eq!(read(root, FILE), expected, "{at}");
    }
}

/// GIVEN an account on the main line that no watch has found yet, WHEN a writer says that it holds, THEN
/// that confirms it, before the watch looks and after; and WHEN another account came to stand between an
/// answer and its landing, THEN a `holds` given for the one before confirms nothing, and an account
/// written over it says that it was written without sight of the other.
#[test]
fn an_answer_is_of_the_account_that_stood_when_it_was_given() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let one = Run::of(root, "one");
    let first = one.builds("u", is_for("As one has it."));
    one.reaches_main();
    let confirms = Run::of(root, "confirms");
    let held = confirms.builds("u", json!([{"path": FILE, "holds": true}]));
    confirms.reaches_main();
    assert_eq!(existed(&held), [that_of(["u", "one"])]);
    let confirmed = [approved(), said(PART_CONFIRMED, &held, "")];
    let stands = account(
        PART_STANDS,
        PART_WHOLE,
        "As one has it.",
        &first,
        &confirmed,
    );
    assert_eq!(read(root, FILE), stands);
    run_rigger_ok(root, &["watch", "--once"]);
    assert_eq!(read(root, FILE), stands, "once the watch found it");

    let late = Run::of(root, "late");
    late.builds("u", json!([{"path": FILE, "holds": true}]));
    let unaware = Run::of(root, "unaware");
    let last = unaware.builds("u", is_for("As the last has it."));
    let two = Run::of(root, "two");
    let second = two.builds("u", is_for("As two has it."));
    two.reaches_main();
    late.reaches_main();
    let replaced = |words: &str, record: &Event| {
        account(PART_REPLACED, PART_WHOLE, words, record, &[approved()])
    };
    let expected = [
        account(
            PART_STANDS,
            PART_WHOLE,
            "As two has it.",
            &second,
            &[approved()],
        ),
        replaced("As one has it.", &first),
    ]
    .concat();
    let pending = account(
        PART_PENDING,
        PART_WHOLE,
        "As the last has it.",
        &last,
        &[approved()],
    );
    let (stands, rest) = expected.split_at(4);
    assert_eq!(read(root, FILE), [stands, &pending, rest].concat());

    unaware.reaches_main();
    let more = [approved(), unseen(["u", "two"])];
    let expected = [
        account(PART_STANDS, PART_WHOLE, "As the last has it.", &last, &more),
        replaced("As two has it.", &second),
        replaced("As one has it.", &first),
    ]
    .concat();
    assert_eq!(read(root, FILE), expected);
}

/// GIVEN an account nobody else reviewed or a meeting did, WHEN its file is asked for, THEN it says why
/// nobody did, that the workflow declares no review or that the run ended before it, or names the
/// meeting's reviewers.
#[test]
fn an_account_says_who_reviewed_it_or_why_nobody_did() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let none = Run::on(root, ["none", "none"], "main", ReviewPanel::default());
    let writer = "u/implementer#0";
    let unreviewed = none.tells(writer, json!([{"path": "data/none.dat", "account": "a"}]));
    none.hands_back(writer);
    none.lands("u");
    none.reaches_main();

    let met = Run::of(root, "met");
    let settled = met.tells(writer, json!([{"path": "data/met.dat", "account": "b"}]));
    met.hands_back(writer);
    let reviewed =
        json!({"id": "u", "status": "reviewed", "evidence": {"settled": "lens, hunter"}});
    met.records([ev_value(TYPE_UNIT_STATUS, reviewed)]);
    met.lands("u");
    met.reaches_main();

    let ended = Run::of(root, "ended");
    let cut_short = ended.tells(writer, json!([{"path": "data/ended.dat", "account": "c"}]));
    ended.hands_back(writer);
    Run::on(root, ["since", "ended"], "main", judged());

    let met = fill(PART_REVIEWED, &[("who", "lens, hunter")]);
    let undeclared = PART_REVIEW_UNDECLARED.to_string();
    let too_late = PART_REVIEW_ENDED.to_string();
    let cases = [
        (
            "data/none.dat",
            account(PART_STANDS, PART_WHOLE, "a", &unreviewed, &[undeclared]),
        ),
        (
            "data/met.dat",
            account(PART_STANDS, PART_WHOLE, "b", &settled, &[met]),
        ),
        (
            "data/ended.dat",
            none_recorded(&[account(
                PART_PENDING,
                PART_WHOLE,
                "c",
                &cut_short,
                &[too_late],
            )]),
        ),
    ];
    for (path, expected) in cases {
        assert_eq!(read(root, path), expected, "{path}");
    }
}

/// GIVEN a writer whose answers are malformed or name one file twice, WHEN it records its account through
/// `rigger emit` or its session's `rigger_emit`, THEN it is refused, saying what the answers have to be,
/// and nothing is recorded; WHEN the answers are well made, THEN what the writer itself says of which
/// account existed is not what is recorded.
#[test]
fn malformed_answers_are_refused_on_every_surface_and_rigger_alone_says_what_existed() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let run = Run::of(root, "r");
    let writer = "u/implementer#0";
    let envs = handed(run.whose(), writer);
    let refusal = fill(ACCOUNT_REFUSED_FILES, &[("id", "account-u"), ("why", "")]);
    let record = |files: Value| {
        let mut account = piece_account("u", "It works now.", "");
        account["account"]["files"] = files;
        account
    };
    let recorded = |root: &Path| read_run_events(root).len();
    let malformed = [
        json!({"path": FILE, "holds": true}),
        json!([{"path": FILE}]),
        json!([{"path": FILE, "holds": true, "only": "It is read."}]),
        json!([{"path": FILE, "account": " "}]),
        json!([{"path": "/etc/passwd", "holds": true}]),
        json!([{"path": FILE, "holds": true}, {"path": FILE, "account": "The rates."}]),
    ];
    let mut session = rigger_command(root, &["mcp", "--spawn", writer], &envs, root);
    session.env("RIGGER_NO_DASH", "1");
    let mut session = McpSession::from_command(session);
    let before = recorded(root);
    for files in malformed {
        let account = record(files.clone());
        let emit = ["emit", TYPE_DECISION_MADE, &account.to_string()];
        let (_, err, ok) = run_rigger_envs(root, &emit, &envs);
        assert!(!ok && err.contains(&refusal), "{files}: {err}");
        let asked = json!({"type": TYPE_DECISION_MADE, "data": account});
        let answer = session.tool_call("rigger_emit", asked);
        let said = answer["error"]["message"].as_str().unwrap_or_default();
        assert!(said.contains(&refusal), "{files}: {answer}");
        assert_eq!(recorded(root), before, "{files}");
    }

    let claimed = json!([{"path": FILE, "account": "The rates.", "over": that_of(["v", "r"])}]);
    assert_eq!(existed(&run.tells(writer, claimed.clone())), ["none"]);
    let asked = json!({"type": TYPE_DECISION_MADE, "data": record(claimed)});
    session.tool_call("rigger_emit", asked);
    session.finish_cleanly();
    assert_eq!(recorded(root), before + 2);
    assert_eq!(existed(read_run_events(root).last().unwrap()), ["none"]);
}

/// A workflow of one piece, `solo`, and its agents, each with its persona.
const SOLO: &str = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  solo:
    agent: worker
    gates: [ok]
    on_pass: merge
    review: { lenses: [lens], adjudicator: judge }
"#;
const SOLO_AGENTS: [(&str, &str); 3] = [
    ("worker", "Do the unit."),
    ("lens", "Review it."),
    ("judge", "Judge it."),
];

/// GIVEN a project whose one piece a lens and a judge review, WHEN `rigger run` drives it and its writer
/// says what its file is for, THEN that reads as pending and reviewed, and once a person merged the run's
/// branch, as what the file is for.
#[test]
fn what_the_writer_of_a_real_run_says_of_its_file_is_read_once_it_is_merged() {
    const ARMS: &str = r#"  *"Do the unit."*)
    own_account=1
    echo "pub fn work() {}" > work.rs
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"Work can be asked for.","account":{"of":"piece","unit":"solo","not_done":"","files":[{"path":"work.rs","account":"Where work is asked for."}]}}' >&2
    ;;
  *"Review it."*)
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo '{"verdict":"approve"}'
    ;;
"#;
    let project = project_of_agents(&SOLO_AGENTS, SOLO);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, _fake) = run_on_arms(root, &["run"], scratch.path(), ARMS);
    assert!(ok, "the piece lands: {out}\n{err}");
    let events = read_run_events(root);
    let told = (events.iter().filter(|e| e.type_ == TYPE_DECISION_MADE))
        .find(|e| e.decode::<Value>().unwrap()["id"] == "account-solo")
        .unwrap();
    assert_eq!(existed(told), ["none"]);

    let words = "Where work is asked for.";
    let pending = account(PART_PENDING, PART_WHOLE, words, told, &[approved()]);
    assert_eq!(read(root, "work.rs"), none_recorded(&[pending]));
    git_ok_with_identity(root, &["merge", "-q", "--squash", NO_SPEC_ITEM]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "land"]);
    let stands = account(PART_STANDS, PART_WHOLE, words, told, &[approved()]);
    assert_eq!(read(root, "work.rs"), stands);
}

/// GIVEN a file with an account on the main line, WHEN `rigger run` drives a piece whose writer makes three
/// commits to it and answers `holds`, and a person takes the run's branch by a squash, a merge or a
/// fast-forward and then changes the file, THEN what the driver itself recorded reads as one change with an
/// answer, and the person's as one with none.
#[test]
fn the_commits_of_a_real_runs_piece_are_one_change_with_an_answer() {
    const WORKFLOW: &str = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  solo:
    agent: worker
    gates: [ok]
    on_pass: merge
"#;
    const ARMS: &str = r#"  *"Do the unit."*)
    own_account=1
    for line in two three four; do
      echo "$line" >> rates.dat
      git -c user.name=w -c user.email=w@example.com commit -q -a -m "$line" >&2
    done
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"More rates.","account":{"of":"piece","unit":"solo","not_done":"","files":[{"path":"rates.dat","holds":true}]}}' >&2
    ;;
"#;
    for way in WAYS {
        let project = project_of_agents(&[("worker", "Do the unit.")], WORKFLOW);
        let root = project.path();
        git_ok_with_identity(root, &["branch", "-M", "main"]);
        commits(root, "main", || put(root, RATES, &rates(&[])));
        let first = Run::of(root, "first");
        let says = ("account", json!("The rates."));
        first.writes("u", says, &[rates(&[(1, "one")])]);
        first.reaches_main();

        let scratch = tempfile::tempdir().unwrap();
        let (out, err, ok, _fake) = run_on_arms(root, &["run"], scratch.path(), ARMS);
        assert!(ok, "the piece lands: {out}\n{err}");
        let made = [
            "rev-list",
            "--count",
            &format!("main..{NO_SPEC_ITEM}"),
            "--",
            RATES,
        ];
        assert_eq!(git_out(root, &made), "3", "premise: its commits are kept");
        assert_eq!(changed(root, RATES), [changes([0, 0, 0])], "{way}");

        takes(root, way, NO_SPEC_ITEM);
        assert_eq!(changed(root, RATES), [changes([1, 0, 0])], "{way}");
        commits(root, "main", || put(root, RATES, "anew\n"));
        assert_eq!(changed(root, RATES), [changes([1, 1, 0])], "{way}");
    }
}

/// GIVEN a file whose account landed, which a run that answered `holds` then changed by one piece of three
/// commits, a person by one commit and a run from before accounts by two, WHEN each reached the main line
/// by a squash, a merge or a fast-forward, THEN the account says one change with an answer and two with
/// none, and the same after `rigger reset --runs`; and WHEN another account lands, THEN it counts from there.
#[test]
fn an_account_says_how_many_changes_reached_its_file_since_it_landed() {
    for way in WAYS {
        let (dir, _) = project_with_rates();
        let root = dir.path();
        let holds = Run::on(root, ["holds", "here"], "main", judged());
        let texts = ["two", "three", "four"].map(|text| rates(&[(1, text)]));
        holds.writes("u", ("holds", json!(true)), &texts);
        takes(root, way, &holds.item());
        assert_eq!(changed(root, RATES), [changes([1, 0, 0])], "{way}");

        commits(root, "main", || put(root, RATES, &rates(&[(1, "five")])));
        assert_eq!(changed(root, RATES), [changes([1, 1, 0])], "{way}");

        let old = Run::from_before(root, ["old", "here"]);
        old.lands_writing("u", &["six", "seven"].map(|text| rates(&[(1, text)])));
        takes(root, way, &old.item());
        assert_eq!(changed(root, RATES), [changes([1, 2, 0])], "{way}");
        reset_runs(root, "here");
        let after = changed(root, RATES);
        assert_eq!(after, [changes([1, 2, 0])], "{way}, after the reset");

        let anew = Run::on(root, ["anew", "here"], "main", judged());
        let says = ("account", json!("The rates, by the year."));
        anew.writes("u", says, &[rates(&[(1, "eight")])]);
        takes(root, way, &anew.item());
        assert_eq!(changed(root, RATES), [changes([0, 0, 0])], "{way}");
        commits(root, "main", || put(root, RATES, &rates(&[(1, "nine")])));
        assert_eq!(changed(root, RATES), [changes([0, 1, 0])], "{way}");
    }
}

/// GIVEN a file with an account on the main line and two runs of two pieces that each changed it, one piece
/// of the first having answered `holds` and none of the second anything, WHEN each run reached the main line
/// by a squash, by one for each piece, by a merge or by a fast-forward, THEN each run is one change.
#[test]
fn the_pieces_of_a_run_are_one_change_together() {
    for way in [&WAYS[..], &["a squash a piece"]].concat() {
        let (dir, _) = project_with_rates();
        let root = dir.path();
        let reaches = |run: &Run, pieces: [String; 2]| match way {
            "a squash a piece" => {
                for piece in pieces {
                    git_ok_with_identity(root, &["cherry-pick", &piece]);
                }
            }
            _ => drop(takes(root, way, &run.item())),
        };
        let run = Run::of(root, "r");
        run.writes(
            "u",
            ("holds", json!(true)),
            &[rates(&[(1, "one"), (9, "u")])],
        );
        let u = git_out(root, &["rev-parse", &run.item()]);
        let v = run.lands_writing("v", &[rates(&[(1, "one"), (9, "u"), (20, "v")])]);
        reaches(&run, [u, v]);
        assert_eq!(changed(root, RATES), [changes([1, 0, 0])], "{way}");

        let silent = Run::of(root, "silent");
        let u = silent.lands_writing("u", &[rates(&[(1, "one"), (9, "x"), (20, "v")])]);
        let v = silent.lands_writing("v", &[rates(&[(1, "one"), (9, "x"), (20, "y")])]);
        reaches(&silent, [u, v]);
        assert_eq!(changed(root, RATES), [changes([1, 1, 0])], "{way}");
    }
}

/// GIVEN a file with an account on the main line, WHEN a run changes it whose `holds` was given for the
/// account before that one, or while it could not be told which existed, THEN its change counts as one
/// with no answer, or as one that cannot be told.
#[test]
fn a_change_has_an_answer_only_where_that_was_of_the_account_that_stands() {
    let (dir, _) = project_with_rates();
    let root = dir.path();
    let late = Run::of(root, "late");
    let held = late.writes(
        "u",
        ("holds", json!(true)),
        &[rates(&[(1, "one"), (30, "late")])],
    );
    assert_eq!(existed(&held), [that_of(["u", "first"])]);
    let anew = Run::of(root, "anew");
    let says = ("account", json!("The rates, by the year."));
    anew.writes("u", says, &[rates(&[(1, "anew")])]);
    anew.reaches_main();
    late.reaches_main();
    assert_eq!(changed(root, RATES), [changes([0, 1, 0])]);

    let apart = Run::on(root, ["apart", "apart"], "release", judged());
    apart.writes(
        "u",
        ("account", json!("As apart has it.")),
        &[rates(&[(2, "x")])],
    );
    let unsure = Run::of(root, "unsure");
    let text = rates(&[(1, "anew"), (15, "unsure"), (30, "late")]);
    let held = unsure.writes("u", ("holds", json!(true)), &[text]);
    assert_eq!(existed(&held), [UNTOLD]);
    git_ok_with_identity(root, &["branch", "release", "main"]);
    unsure.reaches_main();
    assert_eq!(changed(root, RATES), [changes([0, 1, 1])]);
}

/// GIVEN a commit of a person's and then a run made on it that answered `holds` and whose change a person
/// squashed with the lines it changed written otherwise, so that git shows no place of it, WHEN that is the
/// one change to the file since, THEN it reads as one that cannot be told, and the commit before it as one
/// with none, whether or not a person recorded its landing; and a commit made after that landing counts with
/// none.
#[test]
fn a_run_whose_place_cannot_be_told_is_one_change_with_the_commits_that_may_be_its() {
    for (recorded, before) in [(true, 0), (false, 0), (true, 1), (false, 1)] {
        let case = format!("recorded: {recorded}, commits before it: {before}");
        let (dir, _) = project_with_rates();
        let root = dir.path();
        let text = |first| match before {
            0 => rates(&[(1, first)]),
            _ => rates(&[(1, first), (20, "before")]),
        };
        if before == 1 {
            commits(root, "main", || put(root, RATES, &text("one")));
        }
        let run = Run::of(root, "r");
        let says = ("holds", json!(true));
        run.writes("u", says, &[text("as the run has it")]);
        let yet = changes([0, before, 0]);
        assert_eq!(changed(root, RATES), [yet], "{case}, not there yet");
        let altered = commits(root, "main", || {
            put(root, RATES, &text("as a person has it"))
        });
        if recorded {
            run.is_landed_by_hand(&altered);
        }
        assert_eq!(changed(root, RATES), [changes([0, before, 1])], "{case}");
        if recorded {
            commits(root, "main", || put(root, RATES, &rates(&[(1, "since")])));
            let since = changes([0, before + 1, 1]);
            assert_eq!(changed(root, RATES), [since], "{case}");
        }
    }
}

/// GIVEN a run that answered `holds` of a file it did not change, and whose change to another a person
/// squashed with its lines written otherwise, WHEN a person then changes the file, THEN that run is no change
/// to it and the person's counts with none, whether or not a person recorded the run's landing.
#[test]
fn a_run_whose_place_cannot_be_told_is_no_change_to_a_file_it_left_alone() {
    for recorded in [true, false] {
        let (dir, _) = project_with_rates();
        let root = dir.path();
        let other = |text| commits(root, "main", || put(root, "other.dat", text));
        other("as it was\n");
        let run = Run::of(root, "r");
        let spawn = "u/implementer#0";
        run.tells(spawn, json!([{"path": RATES, "holds": true}]));
        run.hands_back(spawn);
        run.is_approved(spawn);
        let before = git_out(root, &["rev-parse", "main"]);
        let commit = commits(root, &run.item(), || {
            put(root, "other.dat", "as the run has it\n")
        });
        run.records(landed_as("u", &commit, &before));
        let altered = other("as a person has it\n");
        if recorded {
            run.is_landed_by_hand(&altered);
        }
        assert_eq!(changed(root, RATES), [changes([0, 0, 0])], "{recorded}");
        commits(root, "main", || put(root, RATES, &rates(&[(1, "since")])));
        assert_eq!(changed(root, RATES), [changes([0, 1, 0])], "{recorded}");
    }
}

/// GIVEN a run of two pieces, of which the first answered `holds` and the second nothing, WHEN a person takes
/// both by one squash, or each by one, with the line of the first written otherwise, THEN git shows the place
/// of the second alone, and the run reads as one change that cannot be told.
#[test]
fn a_run_of_which_the_piece_that_answered_cannot_be_placed_cannot_be_told() {
    for apart in [false, true] {
        let (dir, _) = project_with_rates();
        let root = dir.path();
        let run = Run::of(root, "r");
        let says = ("holds", json!(true));
        run.writes("u", says, &[rates(&[(1, "as the run has it")])]);
        run.lands_writing("v", &[rates(&[(1, "as the run has it"), (20, "v")])]);
        if apart {
            let text = rates(&[(1, "as a person has it")]);
            commits(root, "main", || put(root, RATES, &text));
        }
        let text = rates(&[(1, "as a person has it"), (20, "v")]);
        commits(root, "main", || put(root, RATES, &text));
        assert_eq!(changed(root, RATES), [changes([0, 0, 1])], "apart: {apart}");
    }
}

/// GIVEN a piece that answered about a file and was handed back, WHEN a person takes its own branch into
/// the main line, THEN its change counts with none, though another piece of its run landed.
#[test]
fn the_change_of_a_piece_handed_back_and_merged_by_hand_counts_with_none() {
    for way in WAYS {
        let (dir, _) = project_with_rates();
        let root = dir.path();
        let run = Run::of(root, "r");
        run.builds("v", is_for("Of v."));
        let writer = "u/implementer#0";
        run.tells(writer, json!([{"path": RATES, "holds": true}]));
        run.hands_back(writer);
        run.is_sent_back(writer);
        run.records([ev_value(TYPE_UNIT_ESCALATED, json!({"id": "u"}))]);
        takes(root, way, &run.item());
        let text = rates(&[(1, "as u has it")]);
        commits(root, "rigger/unit/u", || put(root, RATES, &text));
        takes(root, way, "rigger/unit/u");
        assert_eq!(changed(root, RATES), [changes([0, 1, 0])], "{way}");
    }
}

/// GIVEN a file with an account on the main line, WHEN a run renames it or a person does, THEN that account
/// stands under the new path, where a writer's `holds` is then of it; the old path says that the file is
/// gone, and a file written there anew has no account; and WHEN the file is deleted, THEN its account is
/// still read at its path, which says that it is gone.
#[test]
fn an_account_follows_its_file_to_a_new_path_and_outlasts_it() {
    const MOVED: &str = "data/moved.dat";
    for by_a_run in [true, false] {
        let case = if by_a_run { "by a run" } else { "by hand" };
        let (dir, told) = project_with_rates();
        let root = dir.path();
        let git = |args: &[&str]| {
            git_ok_with_identity(root, args);
        };
        let moves = || {
            std::fs::create_dir_all(root.join("data")).unwrap();
            git(&["mv", RATES, MOVED]);
        };
        if by_a_run {
            let run = Run::of(root, "r");
            let before = git_out(root, &["rev-parse", "main"]);
            let commit = commits(root, &run.item(), moves);
            run.records(landed_as("u", &commit, &before));
            run.reaches_main();
        } else {
            commits(root, "main", moves);
        }
        let stands = |count: [usize; 3], more: &[String]| {
            let more = [&[approved()], more].concat();
            let stands = account(PART_STANDS, PART_WHOLE, "The rates.", &told, &more);
            counted(stands, changes(count))
        };
        let gone = |count| [stands(count, &[]), vec![PART_GONE.to_string()]].concat();
        assert_eq!(read(root, MOVED), stands([0, 1, 0], &[]), "{case}");
        assert_eq!(read(root, RATES), gone([0, 1, 0]), "{case}");

        let next = Run::of(root, "next");
        let held = next.tells("u/implementer#0", json!([{"path": MOVED, "holds": true}]));
        assert_eq!(existed(&held), [that_of(["u", "first"])], "{case}");
        next.hands_back("u/implementer#0");
        next.is_approved("u/implementer#0");
        let before = git_out(root, &["rev-parse", "main"]);
        let text = rates(&[(1, "one"), (9, "nine")]);
        let commit = commits(root, &next.item(), || put(root, MOVED, &text));
        next.records(landed_as("u", &commit, &before));
        next.reaches_main();
        let confirmed = [said(PART_CONFIRMED, &held, "")];
        assert_eq!(read(root, MOVED), stands([1, 1, 0], &confirmed), "{case}");

        commits(root, "main", || put(root, RATES, "another file\n"));
        assert_eq!(read(root, RATES), none_recorded(&[]), "{case}");

        commits(root, "main", || git(&["rm", "-q", MOVED]));
        let gone = [stands([1, 2, 0], &confirmed), vec![PART_GONE.to_string()]].concat();
        assert_eq!(read(root, MOVED), gone, "{case}");
    }
}

/// GIVEN a run that changed a file and answered `holds` under the path it had then, WHEN a person renames
/// the file on the main line before that run reaches it, THEN under the new path, which git quotes, the
/// answer confirms the account and the run's change has an answer, whatever the clone's git is set to show.
#[test]
fn an_answer_under_the_path_a_file_had_counts_once_the_main_line_renamed_it() {
    const MOVED: &str = "data/r\u{e4}tes [1] \"new\".dat";
    for way in ["a squash", "a merge"] {
        let (dir, told) = project_with_rates();
        let root = dir.path();
        let run = Run::of(root, "r");
        let text = rates(&[(1, "one"), (9, "nine")]);
        let held = run.writes("u", ("holds", json!(true)), &[text]);
        commits(root, "main", || {
            std::fs::create_dir_all(root.join("data")).unwrap();
            git_ok_with_identity(root, &["mv", RATES, MOVED]);
        });
        assert_eq!(changed(root, MOVED), [changes([0, 1, 0])], "{way}");

        takes(root, way, &run.item());
        let more = [approved(), said(PART_CONFIRMED, &held, "")];
        let stands = account(PART_STANDS, PART_WHOLE, "The rates.", &told, &more);
        let expected = counted(stands, changes([1, 1, 0]));
        assert_eq!(read(root, MOVED), expected, "{way}");
        for (key, value) in [("diff.renames", "false"), ("log.showSignature", "true")] {
            git_ok_with_identity(root, &["config", key, value]);
        }
        assert_eq!(read(root, MOVED), expected, "{way}, set otherwise");
    }
}

/// GIVEN an account whose run's landing a person recorded and git does not show, WHEN its file is asked
/// for, THEN it is given, and the count of the changes since says that it cannot tell.
#[test]
fn where_the_accounts_own_place_cannot_be_told_the_count_says_so_and_the_account_is_given() {
    let (dir, start) = project_on_main();
    let root = dir.path();
    let run = Run::of(root, "r");
    let told = run.builds("u", is_for("The rates we charge."));
    run.is_landed_by_hand(&start);
    let more = [approved()];
    let stands = account(
        PART_STANDS,
        PART_WHOLE,
        "The rates we charge.",
        &told,
        &more,
    );
    let cannot_tell = PART_CHANGES_UNTOLD.to_string();
    assert_eq!(read(root, FILE), counted(stands, cannot_tell));
}

/// GIVEN a file with two accounts that have no order, WHEN the writer of a real run changes it and says that
/// the account holds, THEN its hand-back is refused and it is given both; and WHEN it writes the file's account
/// anew, THEN the piece lands.
#[test]
fn a_writer_cannot_confirm_one_of_two_accounts_with_no_order_and_writes_its_own() {
    let workflow =
        "defaults:\n  grounder: nop\ngates:\n  ok: { run: \"true\", kind: core }\nstages:\n  \
                    solo:\n    agent: worker\n    gates: [ok]\n    on_pass: merge\n";
    let project = project_of_agents(&[("worker", "Do the unit.")], workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    write_file(&root.join("rates.dat"), b"one\n");
    git_ok_with_identity(root, &["add", "rates.dat"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    init_event_log(root);
    let start = git_out(root, &["rev-parse", "main"]);
    let has = ["As one has it.", "As two has it."];
    for (id, words) in ["one", "two"].into_iter().zip(has) {
        let run = Run::of(root, id);
        run.builds("u", json!([{"path": "rates.dat", "account": words}]));
        run.is_landed_by_hand(&start);
    }
    let says = |answer: Value| emit_answers("solo", &json!([answer]));
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    echo more >> rates.dat
    if [ -e "$here/worker-1" ]; then
        printf '%s\n' "$first" > "$here/worker-2"
        {written}
    else
        printf '%s\n' "$first" > "$here/worker-1"
        {holds}
    fi
    ;;
"#,
        written = says(json!({"path": "rates.dat", "account": "As it is now."})),
        holds = says(json!({"path": "rates.dat", "holds": true})),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "the piece lands: {out}\n{err}");
    let refused = json!({"line": false, "account": null, "files": ["rates.dat"]});
    assert_eq!(lacked(&read_run_events(root), "infra-retry"), [refused]);
    let again = recorded_task(&fake.path().join("bin").join("worker-2"));
    let (silent, _) = again.split_once(&writers_ask("solo")).unwrap();
    assert!(silent.contains(PART_CANNOT_TELL), "{silent}");
    for words in has {
        assert!(silent.contains(words), "{words} in {silent}");
    }
}

/// GIVEN a file with an account on the main line, which one piece of a real run renames and writes an account
/// of anew, and the next renames again and says holds, WHEN the writer of a third renames it once more and
/// says that the account holds, THEN the first piece's is the one each of them answered about and no
/// hand-back is refused; and who reviews what the run landed reads it beneath each of their answers.
#[test]
fn a_file_two_pieces_of_its_run_renamed_has_the_account_the_first_of_them_wrote() {
    let stage = |name: &str, needs: &str| {
        format!(
            "  {name}:\n    needs: [{needs}]\n    agent: worker\n    gates: [ok]\n    on_pass: merge\n"
        )
    };
    let stages = [("one", ""), ("two", "one"), ("three", "two")];
    let stages = stages.map(|(name, needs)| stage(name, needs)).concat();
    let workflow = format!(
        "defaults:\n  grounder: nop\ngates:\n  ok: {{ run: \"true\", kind: core }}\nstages:\n{stages}  \
         audit:\n    needs: [three]\n    agents: [lens]\n    adjudicator: judge\n    gates: [ok]\n    \
         on_pass: none\n"
    );
    let agents = [
        ("worker", "Do the unit."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    let project = project_of_agents(&agents, &workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    init_event_log(root);
    let before = Run::of(root, "before");
    before.builds("u", json!([{"path": "before-u", "account": "The rates."}]));
    before.reaches_main();

    let says = |unit: &str, answer: Value| emit_answers(unit, &json!([answer]));
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    case "$RIGGER_SPAWN" in
    one/*) git mv before-u first; {anew} ;;
    two/*) git mv first second; {still} ;;
    *) git mv second third; {holds} ;;
    esac
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens"
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo '{{"verdict":"approve"}}'
    ;;
"#,
        anew = says(
            "one",
            json!({"path": "first", "account": "What we charge."})
        ),
        still = says("two", json!({"path": "second", "holds": true})),
        holds = says("three", json!({"path": "third", "holds": true})),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "the three land: {out}\n{err}");
    let events = read_run_events(root);
    assert_eq!(lacked(&events, "infra-retry"), [Value::Null; 0]);
    let start = events
        .iter()
        .rfind(|e| e.type_ == TYPE_RUN_STARTED)
        .unwrap();
    let run = start.decode::<Value>().unwrap()["run"].clone();
    let told = |unit: &str| {
        let is_its = |e: &&Event| {
            let by = e.meta.get(META_SPAWN).and_then(|by| unit_of(by));
            e.type_ == TYPE_DECISION_MADE && by == Some(unit)
        };
        existed(events.iter().find(is_its).unwrap())
    };
    let of_the_first = that_of(["one", run.as_str().unwrap()]);
    assert_eq!(told("one"), [that_of(["u", "before"])]);
    for unit in ["two", "three"] {
        assert_eq!(told(unit), std::slice::from_ref(&of_the_first), "{unit}");
    }

    let given = recorded_task(&fake.path().join("bin").join("lens"));
    for path in ["second", "third"] {
        let held = [
            ("path", path),
            ("key", "holds"),
            ("words", ""),
            ("account", ""),
        ];
        let (_, account) = given.split_once(&fill(REVIEW_ANSWER, &held)).expect(&given);
        let account = account.lines().next().unwrap();
        assert!(account.contains("What we charge."), "{path}: {account}");
    }
}

/// What files hold each of whose functions calls every other of them all, which makes them one group: each
/// file of `files` with the names of its functions.
pub(crate) fn calling_each_other(files: &[(&str, &[&str])]) -> Vec<(String, String)> {
    let all: Vec<&str> = files
        .iter()
        .flat_map(|(_, names)| *names)
        .copied()
        .collect();
    let function = |name: &&str| {
        let others = all.iter().filter(|other| *other != name);
        let calls: String = others.map(|other| format!("    {other}();\n")).collect();
        format!("pub fn {name}() {{\n{calls}}}\n\n")
    };
    let text = |names: &[&str]| names.iter().map(function).collect();
    (files
        .iter()
        .map(|(file, names)| (file.to_string(), text(names))))
    .collect()
}

/// `main` of `root` holds `files`, each with its text, and not `gone`, by one commit more.
pub(crate) fn holds(root: &Path, files: &[(String, String)], gone: &[&str]) {
    commits(root, "main", || {
        for file in gone {
            git_ok_with_identity(root, &["rm", "-q", file]);
        }
        files.iter().for_each(|(file, text)| put(root, file, text));
    });
}

/// The functions of the group the tests here write an account of: those of `src/rates.rs`, and those of
/// `src/table.rs`.
pub(crate) const OF_RATES: [&str; 4] = ["rate", "net", "gross", "tax"];
pub(crate) const OF_TABLE: [&str; 4] = ["table", "row", "cell", "head"];

/// The ids of the members of that group: both files, and each function of either.
fn members_of_rates() -> Vec<String> {
    let of = |file: &str, names: [&str; 4]| {
        let names = names.map(|name| format!("{file}::{name}"));
        [vec![file.to_string()], names.to_vec()].concat()
    };
    let mut members = [of("src/rates.rs", OF_RATES), of("src/table.rs", OF_TABLE)].concat();
    members.sort();
    members
}

/// That group and another, of `src/mail.rs`, and two documents that cite them: `docs/rates.md` both files of
/// the first, `docs/mail.md` `src/rates.rs` and the other group's file.
pub(crate) fn rates_and_mail() -> Vec<(String, String)> {
    let rates = calling_each_other(&[("src/rates.rs", &OF_RATES), ("src/table.rs", &OF_TABLE)]);
    let mail = calling_each_other(&[("src/mail.rs", &["post", "letter", "stamp"])]);
    let doc = |file: &str, text: &str| (file.to_string(), text.to_string());
    let docs = [
        doc(
            "docs/rates.md",
            "# What we charge\n\nThe rates are in `src/rates.rs` and `src/table.rs`, whose head is \
             `src/table.rs:2`.\n",
        ),
        doc(
            "docs/mail.md",
            "# What we post\n\n`src/mail.rs` posts what `src/rates.rs` says.\n",
        ),
    ];
    [rates, mail, docs.to_vec()].concat()
}

/// A project on `main` that holds [`rates_and_mail`].
pub(crate) fn project_of_parts() -> tempfile::TempDir {
    let (dir, _) = project_on_main();
    holds(dir.path(), &rates_and_mail(), &[]);
    dir
}

/// What `show` of the file `path` of `root` says it is in, its group and its concepts, each as its id and its
/// name, the same to a person as to an agent.
pub(crate) fn is_in(root: &Path, path: &str) -> (Option<[String; 2]>, Vec<[String; 2]>) {
    let mut session = McpSession::start(root);
    let answer = session.graph_tool(json!({"show": path}));
    session.finish_cleanly();
    let part = |of: &Value| ["id", "name"].map(|key| of[key].as_str().unwrap().to_string());
    let group = answer.get("group").map(part);
    let concepts = answer["concepts"].as_array().into_iter().flatten();
    let concepts: Vec<[String; 2]> = concepts.map(part).collect();

    let printed = run_rigger_ok(root, &["graph", "--show", path]);
    let called = |of: &str, part: &[String; 2]| fill(PART_IN, &[("part", &part_called(of, part))]);
    let expected = (group.iter().map(|group| called("group", group)))
        .chain(concepts.iter().map(|concept| called("concept", concept)));
    let (opens, _) = PART_IN.split_once('{').unwrap();
    let is_in = printed.lines().filter(|line| line.starts_with(opens));
    assert!(is_in.eq(expected), "{path}: {answer}\n{printed}");
    (group, concepts)
}

/// The id of the group of the file `path` of `root`.
pub(crate) fn group_of(root: &Path, path: &str) -> String {
    let [id, _] = is_in(root, path).0.expect(path);
    id
}

/// The id of the one concept that holds `document` of `root`.
fn concept_of(root: &Path, document: &str) -> String {
    let (_, concepts) = is_in(root, document);
    let [[id, _]] = &concepts[..] else {
        panic!("{document} is in {concepts:?}");
    };
    id.clone()
}

/// An account of `words` of the part `of` with `member` in it.
pub(crate) fn part_is_for(of: &str, member: &str, words: &str) -> Value {
    json!({"of": of, "member": member, "account": words})
}

/// How the account of a part that stands reads that `record` holds as `words`: `more` is said of it, it fits
/// by `members`, as [`fits`] has it, where it is of a group or a concept, and `files` of the part changed.
fn of_part(
    words: &str,
    record: &Event,
    more: &[String],
    members: Option<[usize; 3]>,
    files: [usize; 2],
) -> Vec<String> {
    let mut lines = account(PART_STANDS, PART_WHOLE, words, record, more);
    lines.pop();
    lines.extend(members.map(fits));
    lines.push(files_changed(files));
    lines
}

/// That an account was written for so many members, how many of them are still in its part, and how many
/// others are.
pub(crate) fn fits(each: [usize; 3]) -> String {
    let [written, here, others] = each.map(|many| many.to_string());
    let slots = [("written", &*written), ("here", &here), ("others", &others)];
    fill(PART_MEMBERS, &slots)
}

/// That so many of the files in a part changed, of how many.
fn files_changed(each: [usize; 2]) -> String {
    let [changed, files] = each.map(|many| many.to_string());
    fill(PART_FILES, &[("changed", &changed), ("files", &files)])
}

/// How the account the piece `unit` of the run `run` told `nth` is listed, called `called`, for a part that
/// holds some of the members of the part `of` with `member` in it, `here` of `written`.
fn earlier(
    [called, unit, run]: [&str; 3],
    nth: usize,
    [of, member]: [&str; 2],
    [here, written]: [usize; 2],
) -> String {
    let slots = [
        ("account", called),
        ("part", &*part_with(of, member)),
        ("here", &here.to_string()),
        ("written", &written.to_string()),
        ("address", &address([unit, run], nth)),
    ];
    fill(PART_BEFORE, &slots)
}

/// How a part is named that `member` is in.
fn part_with(of: &str, member: &str) -> String {
    fill(PART_WITH, &[("of", of), ("member", member)])
}

/// The address of the account the piece `unit` of the run `run` told `nth` of the parts it told of.
fn address([unit, run]: [&str; 2], nth: usize) -> String {
    format!("account:{run}/{unit}/{nth}")
}

/// What `record` holds of the members each part had for its writer.
fn members(record: &Event) -> Vec<Value> {
    told_of_parts(record, "members")
}

/// What `record` holds under `key` in each of its accounts of a part.
fn told_of_parts(record: &Event, key: &str) -> Vec<Value> {
    let record: Value = record.decode().unwrap();
    let parts = record["account"]["parts"].as_array().unwrap();
    parts.iter().map(|part| part[key].clone()).collect()
}

/// GIVEN a piece whose writer says what the group of a file it changed is for, what a concept is and what the
/// system is, WHEN it is handed back, lands and reaches the main line, and another piece writes the group's
/// anew, THEN each is recorded with the members its part had and which account existed, and reads by the
/// part's id, or `.`, by the rules a file's does: pending, standing, then replaced; and `show` of a file
/// names its group and the concepts it is in, and no account of its own.
#[test]
fn a_group_a_concept_and_the_system_are_told_what_they_are_for() {
    let dir = project_of_parts();
    let root = dir.path();
    let (group, concepts) = is_in(root, "src/rates.rs");
    let group = group.unwrap();
    assert_eq!(concepts.len(), 2, "both documents cite it: {concepts:?}");
    assert_eq!(is_in(root, "src/table.rs").0.as_ref(), Some(&group));
    assert_eq!(is_in(root, "src/mail.rs").1.len(), 1);
    let [group, _] = group;
    let concept = concept_of(root, "docs/rates.md");
    for part in [&*group, &concept, "."] {
        assert_eq!(read(root, part), none_recorded(&[]), "{part}");
    }

    let run = Run::of(root, "r");
    let told = run.builds_parts(
        "u",
        json!([
            part_is_for("group", "src/rates.rs", "It works out\nwhat we charge."),
            part_is_for("concept", "docs/rates.md", "What a price is."),
            {"of": "system", "account": "It bills people."},
        ]),
    );
    assert_eq!(told_of_parts(&told, "over"), vec![json!("none"); 3]);
    let [of_group, of_concept, of_system] = &members(&told)[..] else {
        panic!("three were told of: {told:?}");
    };
    assert_eq!(*of_group, json!(members_of_rates()));
    let of_concept: Vec<&str> = (of_concept.as_array().unwrap().iter())
        .map(|member| member.as_str().unwrap())
        .collect();
    assert!(of_concept.contains(&"docs/rates.md"), "{of_concept:?}");
    assert_eq!(*of_system, Value::Null);

    let words = "It works out what we charge.";
    let pending = account(PART_PENDING, PART_WHOLE, words, &told, &[approved()]);
    assert_eq!(read(root, &group), none_recorded(&[pending]));
    run.reaches_main();
    let all = of_concept.len();
    let files = of_concept.iter().map(|member| member.split(':').next());
    let files = files.collect::<std::collections::BTreeSet<_>>().len();
    let in_all = git_out(root, &["ls-files"]).lines().count();
    let stands = [
        (&*group, words, Some([10, 10, 0]), 2),
        (&concept, "What a price is.", Some([all, all, 0]), files),
        (".", "It bills people.", None, in_all),
    ];
    for (part, words, members, files) in stands {
        let expected = of_part(words, &told, &[approved()], members, [0, files]);
        assert_eq!(read(root, part), expected, "{part}");
    }
    assert_eq!(read(root, "src/rates.rs"), none_recorded(&[]));

    let other = Run::of(root, "s");
    let parts = json!([part_is_for("group", "src/table.rs::row", "As s has it.")]);
    let anew = other.builds_parts("v", parts);
    assert_eq!(told_of_parts(&anew, "over"), [that_of(["u", "r"])]);
    assert_eq!(members(&anew), [json!(members_of_rates())]);
    other.reaches_main();
    let expected = [
        of_part(
            "As s has it.",
            &anew,
            &[approved()],
            Some([10, 10, 0]),
            [0, 2],
        ),
        account(PART_REPLACED, PART_WHOLE, words, &told, &[approved()]),
    ]
    .concat();
    assert_eq!(read(root, &group), expected);
}

/// GIVEN accounts of a group and of a concept on the main line, WHEN the code moves there so that every group
/// and every concept has another number, one of their files is renamed and one function makes way for another,
/// THEN the group and the concept that are mostly what was written of have them, which say how many members
/// they were written for, how many of these are still there and how many others; and a writer's emit says so
/// too of a part its own tree has renamed the named file of.
#[test]
fn a_part_keeps_its_account_while_it_is_mostly_what_was_written_of() {
    let dir = project_of_parts();
    let root = dir.path();
    let (group, concept) = (
        group_of(root, "src/rates.rs"),
        concept_of(root, "docs/rates.md"),
    );
    let run = Run::of(root, "r");
    let told = run.builds_parts(
        "u",
        json!([
            part_is_for("concept", "docs/rates.md", "What a price is."),
            part_is_for("group", "src/table.rs", "It works out what we charge."),
        ]),
    );
    run.reaches_main();

    let before = calling_each_other(&[("src/adder.rs", &["add", "sum", "total"])]);
    let about = "# What we add\n\nThe sums are in `src/adder.rs`.\n";
    let about = [("docs/adder.md".to_string(), about.to_string())];
    let moved = calling_each_other(&[
        ("src/rates.rs", &OF_RATES),
        ("src/tariff.rs", &["table", "row", "cell", "foot"]),
    ]);
    holds(root, &[before, about.to_vec()].concat(), &[]);
    commits(root, "main", || {
        git_ok_with_identity(root, &["mv", "src/table.rs", "src/tariff.rs"]);
    });
    let doc =
        "# What we charge\n\nThe rates are in `src/rates.rs` and `src/tariff.rs`, whose head is \
               `src/tariff.rs:2`.\n";
    let doc = [("docs/rates.md".to_string(), doc.to_string())];
    holds(root, &[moved, doc.to_vec()].concat(), &[]);

    let now = group_of(root, "src/rates.rs");
    assert_ne!(now, group, "premise: the group has another number");
    let words = "It works out what we charge.";
    let stands = |changed| of_part(words, &told, &[approved()], Some([10, 9, 1]), [changed, 2]);
    assert_eq!(read(root, &now), stands(2));
    assert_eq!(
        read(root, &group_of(root, "src/adder.rs")),
        none_recorded(&[])
    );

    let now = concept_of(root, "docs/rates.md");
    assert_ne!(now, concept, "premise: the concept has another number");
    let all = members(&told)[0].as_array().unwrap().len();
    let of_it = read(root, &now);
    assert_eq!(
        of_it[0],
        fill(
            PART_WHOLE,
            &[("account", PART_STANDS), ("words", "What a price is.")]
        )
    );
    assert_eq!(of_it[3], fits([all, all, 0]));

    let later = Run::of(root, "s");
    let beside = tempfile::tempdir().unwrap();
    let tree = linked_worktree(root, beside.path().join("piece"));
    git_ok_with_identity(&tree, &["mv", "src/tariff.rs", "src/prices.rs"]);
    let parts = json!([part_is_for("group", "src/prices.rs::row", "As s has it.")]);
    let anew = later.tells_of_parts(&tree, "v/implementer#0", parts);
    assert_eq!(told_of_parts(&anew, "over"), [that_of(["u", "r"])]);
}

/// GIVEN accounts of groups on the main line, WHEN one splits with no part that is mostly it, one loses the
/// small part that holds the member its account named, and two merge, THEN each part no account fits reads
/// "not recorded" and lists those it holds members of, each read whole by the address the list gives; and the
/// large part of a split and a merged group that is mostly one of the two have theirs.
#[test]
fn a_part_that_no_account_fits_lists_those_of_the_parts_that_were() {
    const LONG: [&str; 9] = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    let (dir, _) = project_on_main();
    let root = dir.path();
    let halves = [("src/rates.rs", &OF_RATES[..]), ("src/table.rs", &OF_TABLE)];
    let uneven = [("src/long.rs", &LONG[..]), ("src/small.rs", &["small"])];
    let first = [("src/one.rs", &["one_a", "one_b", "one_c"][..])];
    let second = [("src/two.rs", &["two_a", "two_b", "two_c"][..])];
    let big = [(
        "src/big.rs",
        &[
            "big_a", "big_b", "big_c", "big_d", "big_e", "big_f", "big_g",
        ][..],
    )];
    let bit = [("src/bit.rs", &["bit"][..])];
    let groups = [&halves[..], &uneven, &first, &second, &big, &bit];
    holds(root, &groups.map(calling_each_other).concat(), &[]);
    let run = Run::of(root, "r");
    let of = |member: &str| part_is_for("group", member, &format!("Of {member}."));
    let named = [
        "src/rates.rs",
        "src/small.rs::small",
        "src/one.rs",
        "src/two.rs",
        "src/big.rs",
        "src/bit.rs",
    ];
    let told = run.builds_parts("u", json!(named.map(of)));
    let had = members(&told)
        .iter()
        .map(|of| of.as_array().unwrap().len())
        .collect::<Vec<_>>();
    assert_eq!(had, [10, 12, 4, 4, 8, 2], "premise: these are the groups");
    run.reaches_main();

    let apart = |each: &[(&str, &[&str])]| -> Vec<(String, String)> {
        each.iter()
            .flat_map(|file| calling_each_other(&[*file]))
            .collect()
    };
    let merged = [first, second].concat();
    let taken_in = [big, bit].concat();
    let now = [
        apart(&halves),
        apart(&uneven),
        calling_each_other(&merged),
        calling_each_other(&taken_in),
    ];
    holds(root, &now.concat(), &[]);

    let listed = |nth: usize, here: usize| {
        let of = ["group", named[nth - 1]];
        earlier([PART_EARLIER, "u", "r"], nth, of, [here, had[nth - 1]])
    };
    let none = |others: &[String]| none_recorded(&[others.to_vec()]);
    let cases = [
        ("src/rates.rs", none(&[listed(1, 5)])),
        ("src/table.rs", none(&[listed(1, 5)])),
        ("src/small.rs", none(&[listed(2, 2)])),
        ("src/two.rs", none(&[listed(3, 4), listed(4, 4)])),
    ];
    for (file, expected) in cases {
        assert_eq!(read(root, &group_of(root, file)), expected, "{file}");
    }
    let fitted = [
        ("src/long.rs", 2, [12, 10, 0], [1, 1]),
        ("src/bit.rs", 5, [8, 8, 2], [2, 2]),
    ];
    for (file, nth, members, files) in fitted {
        let words = format!("Of {}.", named[nth - 1]);
        let expected = of_part(&words, &told, &[approved()], Some(members), files);
        assert_eq!(read(root, &group_of(root, file)), expected, "{file}");
    }

    for nth in 1..=named.len() {
        let member = named[nth - 1];
        let words = format!("Of {member}.");
        let mut expected = account(PART_STANDS, PART_WHOLE, &words, &told, &[approved()]);
        expected.pop();
        let slots = [
            ("part", &*part_with("group", member)),
            ("written", &had[nth - 1].to_string()),
        ];
        expected.push(fill(PART_WRITTEN_FOR, &slots));
        assert_eq!(read(root, &address(["u", "r"], nth)), expected, "{member}");
    }
    for none in [
        address(["u", "r"], 7),
        address(["u", "r"], 0),
        address(["v", "r"], 1),
    ] {
        let printed = run_rigger_ok(root, &["graph", "--show", &none]);
        let told = printed.lines().any(|line| line.starts_with(PART_STANDS));
        assert!(!told, "{none}: {printed}");
    }
}

/// GIVEN two documents that cite mostly the same files, each in a concept of its own, WHEN a writer names one
/// of those files as the member of the concept it writes of, by the command or by its tool, THEN nothing is
/// recorded and it is told to name a member of one; and WHEN it names one of the documents, THEN that
/// document's concept has the account and the other's has none.
#[test]
fn an_account_of_a_concept_is_of_the_one_that_holds_its_member() {
    let (dir, _) = project_on_main();
    let root = dir.path();
    let code = [
        ("src/a.rs", "a"),
        ("src/b.rs", "b"),
        ("src/c.rs", "c"),
        ("src/d.rs", "d"),
    ];
    let code = code.map(|(file, name)| (file.to_string(), format!("pub fn {name}() {{}}\n")));
    let doc = |name: &str, cites: [&str; 3]| {
        let cites: String = cites
            .iter()
            .map(|of| format!("- `src/{of}.rs`\n"))
            .collect();
        (
            format!("docs/{name}.md"),
            format!("# About {name}\n\n{cites}"),
        )
    };
    let docs = [
        doc("first", ["a", "b", "c"]),
        doc("second", ["a", "b", "d"]),
    ];
    holds(root, &[code.to_vec(), docs.to_vec()].concat(), &[]);
    let [first, second] = ["docs/first.md", "docs/second.md"].map(|doc| concept_of(root, doc));
    assert_ne!(first, second, "premise: each is in a concept of its own");
    let (ids, names): (Vec<String>, Vec<String>) = (is_in(root, "src/a.rs").1.into_iter())
        .map(|[id, name]| (id, name))
        .unzip();
    assert_eq!(ids, [&*first, &*second]);

    let run = Run::of(root, "r");
    let file = part_is_for("concept", "src/a.rs", "What is told first.");
    let slots = [("member", "src/a.rs"), ("parts", &names.join(", "))];
    let why = fill(ACCOUNT_REFUSED_IN_SEVERAL, &slots);
    is_refused(&run, json!([file]), (0, &why));

    let words = "What is told first.";
    let told = run.builds_parts("u", json!([part_is_for("concept", "docs/first.md", words)]));
    run.reaches_main();
    assert_eq!(read(root, &first)[0], format!("{PART_STANDS}: {words}"));
    assert_eq!(read(root, &second), none_recorded(&[]));
    assert_eq!(told_of_parts(&told, "over"), ["none"]);
}

/// The writer of the piece `u` of `run` is refused its account with `parts`, by the command and by its tool
/// alike, for `why` at the place given, and nothing is recorded.
fn is_refused(run: &Run, parts: Value, (at, why): (usize, &str)) {
    let why = fill(
        ACCOUNT_REFUSED_PART,
        &[("at", &*at.to_string()), ("why", why)],
    );
    let slots = [("id", "account-u"), ("why", &*why)];
    refuses(run, &parts, &fill(ACCOUNT_REFUSED_PARTS, &slots));
}

/// The same, in the words `refusal`.
fn refuses(run: &Run, parts: &Value, refusal: &str) {
    let account = Run::telling_parts("u/implementer#0", parts.clone());
    refuses_to_record(run, &account, refusal);
}

/// The writer of the piece `u` of `run` is refused the decision `data`, by the command and by its tool alike,
/// in the words `refusal`, and nothing is recorded.
fn refuses_to_record(run: &Run, data: &Value, refusal: &str) {
    let (root, spawn) = (run.root, "u/implementer#0");
    let envs = handed(run.whose(), spawn);
    let recorded = || read_run_events(root).len();
    let before = recorded();
    let emit = ["emit", TYPE_DECISION_MADE, &data.to_string()];
    let (_, err, ok) = run_rigger_envs(root, &emit, &envs);
    assert!(!ok && err.contains(refusal), "{data}: {err}");
    let scratch = tempfile::tempdir().unwrap();
    let session = rigger_command(root, &["mcp", "--spawn", spawn], &envs, scratch.path());
    let mut session = McpSession::from_command(session);
    let asked = json!({"type": TYPE_DECISION_MADE, "data": data});
    let answer = session.tool_call("rigger_emit", asked);
    session.finish_cleanly();
    let said = answer["error"]["message"].as_str().unwrap_or_default();
    assert!(said.contains(refusal), "{data}: {answer}");
    assert_eq!(recorded(), before, "{data}");
}

/// GIVEN a writer, WHEN what it says of the parts of the project is no list of accounts, names a member that
/// is in none, as a part's own number, a test and a file the project lacks are, or tells of one part twice, by
/// two of its members too, THEN its emit is refused, by the command as by its tool, and nothing is recorded.
#[test]
fn an_account_of_a_part_that_cannot_be_taken_is_refused() {
    let dir = project_of_parts();
    let root = dir.path();
    let test = "pub fn helper() {}\n\n#[test]\nfn rates() {\n    helper();\n}\n";
    holds(
        root,
        &[("tests/rates.rs".to_string(), test.to_string())],
        &[],
    );
    let run = Run::of(root, "r");
    let group = group_of(root, "src/rates.rs");
    let system = || json!({"of": "system", "account": "It bills people."});
    let twice = (1, ACCOUNT_REFUSED_TWICE);
    is_refused(&run, json!([system(), system()]), twice);
    let of_group = |member: &str| part_is_for("group", member, "What we charge.");
    for other in ["src/rates.rs", "src/table.rs::cell"] {
        is_refused(
            &run,
            json!([of_group("src/rates.rs"), of_group(other)]),
            twice,
        );
    }
    for member in [
        &*group,
        "rate",
        "tests/rates.rs",
        "src/gone.rs",
        "docs/rates.md",
    ] {
        let slots = [("member", member), ("of", "group")];
        let why = fill(ACCOUNT_REFUSED_IN_NONE, &slots);
        is_refused(&run, json!([system(), of_group(member)]), (1, &why));
    }

    // (what `parts` is, whether the refusal names which of them)
    let malformed = [
        (system(), false),
        (json!([{"of": "group", "account": "What we charge."}]), true),
        (
            json!([{"of": "group", "member": " ", "account": "What we charge."}]),
            true,
        ),
        (json!([{"of": "group", "member": "src/rates.rs"}]), true),
        (json!([{"of": "system", "account": " "}]), true),
        (
            json!([{"of": "file", "member": "src/rates.rs", "account": "x"}]),
            true,
        ),
    ];
    let text = fill(ACCOUNT_REFUSED_PARTS, &[("id", "account-u"), ("why", "")]);
    let entry = ACCOUNT_REFUSED_PART
        .replace("{at}", "0")
        .replace("{why}", "");
    for (parts, names_it) in malformed {
        let refusal = match names_it {
            true => format!("{text}{entry}"),
            false => text.clone(),
        };
        refuses(&run, &parts, &refusal);
    }
}

/// GIVEN a writer whose emit cannot read the graph, WHEN it says what a group, a concept and the system are
/// for, THEN it is taken, saying that the members of the first two could not be read, and the next writer's that
/// which account existed of its group could not be told; and WHEN that is on the main line and the graph can be read, THEN no
/// group and no concept has it, the one that holds the named member lists it, saying so, and it is read by its
/// address; and the system has its own.
#[test]
fn an_account_whose_members_could_not_be_read_is_taken_and_fits_no_part() {
    let dir = project_of_parts();
    let root = dir.path();
    let store = root.join(".rigger").join("store");
    assert!(!store.exists(), "premise: nothing has read the graph yet");
    std::fs::write(&store, "in the way").unwrap();
    let run = Run::of(root, "r");
    let words = ["Of the group.", "Of the concept.", "Of the system."];
    let told = run.builds_parts(
        "u",
        json!([
            part_is_for("group", "src/rates.rs", words[0]),
            part_is_for("concept", "docs/rates.md", words[1]),
            {"of": "system", "account": words[2]},
        ]),
    );
    let unread = json!("could not be read");
    assert_eq!(members(&told), [unread.clone(), unread, Value::Null]);
    assert_eq!(told_of_parts(&told, "over"), vec![json!("none"); 3]);
    run.reaches_main();
    let parts = json!([
        part_is_for("group", "src/rates.rs", "As s has it."),
        {"of": "system", "account": "As s has it."},
    ]);
    let later = Run::of(root, "s").tells_of_parts(root, "v/implementer#0", parts);
    let over = [json!(UNTOLD), that_of(["u", "r"])];
    assert_eq!(told_of_parts(&later, "over"), over);
    std::fs::remove_file(&store).unwrap();

    let parts = [
        ("group", "src/rates.rs", group_of(root, "src/rates.rs")),
        (
            "concept",
            "docs/rates.md",
            concept_of(root, "docs/rates.md"),
        ),
    ];
    for (at, (of, member, id)) in parts.iter().enumerate() {
        let address = address(["u", "r"], at + 1);
        let part = part_with(of, member);
        let slots = [
            ("account", PART_EARLIER),
            ("part", &part),
            ("address", &address),
        ];
        let listed = vec![fill(PART_BEFORE_UNREAD, &slots)];
        assert_eq!(read(root, id), none_recorded(&[listed]), "{of}");
        let mut expected = account(PART_STANDS, PART_WHOLE, words[at], &told, &[approved()]);
        expected.pop();
        expected.push(fill(PART_WRITTEN_FOR_UNREAD, &[("part", &part)]));
        assert_eq!(read(root, &address), expected, "{of}");
    }
    for other in [
        group_of(root, "src/mail.rs"),
        concept_of(root, "docs/mail.md"),
    ] {
        assert_eq!(read(root, &other), none_recorded(&[]), "{other}");
    }
    assert_eq!(read(root, ".")[0], format!("{PART_STANDS}: {}", words[2]));
}

/// GIVEN a group of two files with an account on the main line, WHEN a run whose writer confirms the account
/// of one of them changes it, and then a person the other, THEN the group's says one of two, then two of two;
/// and where its run's landing was recorded by hand, which names no commit that brought it, that it cannot
/// tell.
#[test]
fn an_account_of_a_part_says_how_many_of_its_files_changed_since_it_landed() {
    const TABLE: &str = "src/table.rs";
    for by_hand in [false, true] {
        let dir = project_of_parts();
        let root = dir.path();
        let start = git_out(root, &["rev-parse", "main"]);
        let group = group_of(root, TABLE);
        let first = Run::of(root, "r");
        let words = "It works out what we charge.";
        let told = first.builds_parts("u", json!([part_is_for("group", TABLE, words)]));
        let of_file = first.builds("v", json!([{"path": TABLE, "account": "The table."}]));
        if by_hand {
            first.is_landed_by_hand(&start);
            let mut expected = of_part(words, &told, &[approved()], Some([10, 10, 0]), [0, 2]);
            expected.pop();
            expected.push(PART_FILES_UNTOLD.to_string());
            assert_eq!(read(root, &group), expected);
            continue;
        }
        first.reaches_main();
        let stands = |changed| {
            let fits = Some([10, 10, 0]);
            of_part(words, &told, &[approved()], fits, [changed, 2])
        };
        assert_eq!(read(root, &group), stands(0));

        let adds = |on: &str, file: &str| {
            let held = git_out(root, &["show", &format!("main:{file}")]);
            commits(root, on, || put(root, file, &format!("{held}\n// more\n")))
        };
        let second = Run::of(root, "s");
        let writer = "u/implementer#0";
        let holds = second.tells(writer, json!([{"path": TABLE, "holds": true}]));
        assert_eq!(existed(&holds), [that_of(["v", "r"])]);
        second.hands_back(writer);
        second.is_approved(writer);
        let before = git_out(root, &["rev-parse", "main"]);
        let commit = adds(&second.item(), TABLE);
        second.records(landed_as("u", &commit, &before));
        second.reaches_main();
        assert_eq!(read(root, &group), stands(1));
        let confirmed = read(root, TABLE);
        assert_eq!(confirmed[0], format!("{PART_STANDS}: The table."));
        assert!(
            confirmed.contains(&said(PART_CONFIRMED, &holds, "")),
            "{confirmed:?} {of_file:?}"
        );

        adds("main", "src/rates.rs");
        assert_eq!(read(root, &group), stands(2));
    }
}

/// How the group or the concept `of` is called to a reader, by its id and its name.
pub(crate) fn part_called(of: &str, [id, name]: &[String; 2]) -> String {
    fill(PART_NAMED, &[("of", of), ("id", id), ("name", name)])
}

/// What an agent is given of the part called `part`, whose account `record` holds as `words` and fits it by
/// `members`, as [`fits`] has it, where it is of a group or a concept.
fn given_of(part: &str, words: &str, record: &Event, members: Option<[usize; 3]>) -> String {
    let mut lines = account(PART_STANDS, PART_WHOLE, words, record, &[approved()]);
    lines.pop();
    lines.extend(members.map(fits));
    let told: String = lines.iter().map(|line| format!("  {line}\n")).collect();
    fill(FILE_ON_RECORD, &[("path", part), ("told", &told)])
}

/// GIVEN a file whose group, one of whose concepts and the system have accounts on the main line, WHEN
/// `rigger run` drives a piece grounded on that file, whose writer writes no account of a part, and a second
/// that writes one of the group, THEN the first's writer is given the three as it is launched, and so are its
/// reviewers, who are told that it wrote none; its hand-back is taken; and the second's reviewers are given
/// what it wrote.
#[test]
fn a_piece_and_its_reviewers_are_given_what_the_parts_its_files_are_in_are_for() {
    let workflow = r#"defaults:
  grounder: symbols
gates:
  ok: { run: "true", kind: core }
stages:
  silent:
    agent: worker
    gates: [ok]
    on_pass: merge
    coverage: "`src/rates.rs` charges more"
    review: { lenses: [lens], adjudicator: judge }
  tells:
    needs: [silent]
    agent: worker
    gates: [ok]
    on_pass: merge
    coverage: "`src/rates.rs` charges less"
    review: { lenses: [lens], adjudicator: judge }
"#;
    let agents = [
        ("worker", "Do the unit."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    let project = project_of_agents(&agents, workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    init_event_log(root);
    holds(root, &rates_and_mail(), &[]);
    let before = Run::of(root, "before");
    let told = before.builds_parts(
        "u",
        json!([
            part_is_for("group", "src/rates.rs", "It works out what we charge."),
            part_is_for("concept", "docs/rates.md", "What a price is."),
            {"of": "system", "account": "It bills people."},
        ]),
    );
    before.reaches_main();

    let files = json!([{"path": "src/rates.rs", "account": "The rates."}]);
    let silent = emit_answers("silent", &files);
    let mut tells = piece_account("tells", "It charges less.", "");
    tells["account"]["files"] = files;
    tells["account"]["parts"] = json!([part_is_for("group", "src/rates.rs", "As it is now.")]);
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    echo "// more" >> src/rates.rs
    case "$RIGGER_SPAWN" in
    silent/*) printf '%s\n' "$first" > "$here/silent"; {silent} ;;
    *) "$RIGGER_TEST_BIN" emit DecisionMade '{tells}' >&2 ;;
    esac
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens-${{RIGGER_SPAWN%%/*}}"
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo '{{"verdict":"approve"}}'
    ;;
"#
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "both pieces land: {out}\n{err}");
    assert_eq!(
        lacked(&read_run_events(root), "infra-retry"),
        [Value::Null; 0]
    );

    let (group, concepts) = is_in(root, "src/rates.rs");
    let concept = concept_of(root, "docs/rates.md");
    let concept = concepts.into_iter().find(|[id, _]| *id == concept).unwrap();
    let sizes = members(&told);
    let size = |at: usize| sizes[at].as_array().unwrap().len();
    let on_record = |part: String, words: &str, members: Option<usize>| {
        given_of(&part, words, &told, members.map(|all| [all, all, 0]))
    };
    let parts = [
        on_record(PART_SYSTEM.to_string(), "It bills people.", None),
        on_record(
            part_called("group", &group.unwrap()),
            "It works out what we charge.",
            Some(size(0)),
        ),
        on_record(
            part_called("concept", &concept),
            "What a price is.",
            Some(size(1)),
        ),
    ]
    .concat();
    let task = |of: &str| recorded_task(&fake.path().join("bin").join(of));
    let known = fill(PARTS_KNOWN, &[("parts", &parts)]);
    let given = task("silent");
    assert!(given.contains(&known), "{known}\nin\n{given}");
    let reviewed = fill(
        REVIEW_PARTS,
        &[("written", REVIEW_PARTS_NONE), ("parts", &parts)],
    );
    let given = task("lens-silent");
    assert!(given.contains(&reviewed), "{reviewed}\nin\n{given}");
    let part = part_with("group", "src/rates.rs");
    let slots = [
        ("unit", "tells"),
        ("part", &part),
        ("words", "As it is now."),
    ];
    let written = fill(REVIEW_PART, &slots);
    let reviewed = fill(REVIEW_PARTS, &[("written", &written), ("parts", &parts)]);
    let given = task("lens-tells");
    assert!(given.contains(&reviewed), "{reviewed}\nin\n{given}");
}

/// GIVEN two runs side by side whose writers each say what one group and the system are for, the first's in
/// its second attempt, its first having told of a concept and been sent back, and a third run's writer whose
/// account of them is sent back, WHEN the first two reach the main line, THEN the later stands and says that
/// it was written without sight of the other, which it replaced, the third's is pending and says who refused
/// it, and no account of the concept is left; the same once the ended runs are off the log. WHEN a commit
/// then changes one file, adds one and deletes one, THEN each part says how many of the files it holds
/// changed.
#[test]
fn an_account_of_a_part_is_reviewed_and_replaced_as_a_files_is() {
    let dir = project_of_parts();
    let root = dir.path();
    let concept = concept_of(root, "docs/rates.md");
    let [one, two] = ["one", "two"].map(|id| Run::on(root, [id, "here"], "main", judged()));
    let both = |words: &str| {
        json!([
            part_is_for("group", "src/rates.rs", words),
            {"of": "system", "account": words},
        ])
    };

    let of_concept = json!([part_is_for("concept", "docs/rates.md", "What a price is.")]);
    let sent_back = one.tells_of_parts(root, "u/implementer#0", of_concept);
    one.hands_back("u/implementer#0");
    one.is_sent_back("u/implementer#0");
    let words = "What a price is.";
    let refused_first = account(PART_PENDING, PART_WHOLE, words, &sent_back, &[refused()]);
    assert_eq!(read(root, &concept), none_recorded(&[refused_first]));
    let earlier = one.tells_of_parts(root, "u/implementer#1", both("As one has it."));
    one.is_whole("u/implementer#1");

    let writer = "v/implementer#0";
    let later = Run::telling_parts(writer, both("As two has it."));
    let later = two.records_by_its_tool(root, writer, later);
    assert_eq!(told_of_parts(&later, "over"), ["none", "none"]);
    assert_eq!(members(&later), [json!(members_of_rates()), Value::Null]);
    two.is_whole(writer);
    one.reaches_main();
    two.reaches_main();

    let three = Run::on(root, ["three", "here"], "main", judged());
    let writer = "w/implementer#0";
    let refused_last = three.tells_of_parts(root, writer, both("As three has it."));
    assert_eq!(
        told_of_parts(&refused_last, "over"),
        vec![that_of(["v", "two"]); 2]
    );
    three.hands_back(writer);
    three.is_sent_back(writer);

    let expected = |members: Option<[usize; 3]>, files: [usize; 2]| {
        let more = [approved(), unseen(["u", "one"])];
        [
            of_part("As two has it.", &later, &more, members, files),
            account(
                PART_PENDING,
                PART_WHOLE,
                "As three has it.",
                &refused_last,
                &[refused()],
            ),
            account(
                PART_REPLACED,
                PART_WHOLE,
                "As one has it.",
                &earlier,
                &[approved()],
            ),
        ]
        .concat()
    };
    let reads = |when: &str, [in_group, in_system]: [usize; 2]| {
        let group = read(root, &group_of(root, "src/rates.rs"));
        assert_eq!(group, expected(Some([10, 10, 0]), [in_group, 2]), "{when}");
        let files = git_out(root, &["ls-files"]).lines().count();
        assert_eq!(
            read(root, "."),
            expected(None, [in_system, files]),
            "{when}"
        );
        let concept = read(root, &concept_of(root, "docs/rates.md"));
        assert_eq!(concept, none_recorded(&[]), "{when}");
    };
    reads("before the reset", [0, 0]);
    reset_runs(root, "here");
    reads("after the reset", [0, 0]);

    let rates = git_out(root, &["show", "main:src/rates.rs"]);
    let changed = ("src/rates.rs".to_string(), format!("{rates}\n// more\n"));
    let added = ("docs/new.txt".to_string(), "new\n".to_string());
    holds(root, &[changed, added], &["docs/mail.md"]);
    reads("after a change", [1, 2]);
}

/// GIVEN a run whose one piece changes no file and says what the system is, WHEN it lands, THEN that account
/// stands, and says how many files changed since its run began; and one of another such run replaces it that
/// began after it, at the commit where the main line then is, whether nothing, a commit of no run or the squash
/// of a third run's account came between.
#[test]
fn the_account_of_a_run_that_changed_no_file_stands() {
    let dir = project_of_parts();
    let root = dir.path();
    let files = || git_out(root, &["ls-files"]).lines().count();
    let system = |words: &str| json!([{"of": "system", "account": words}]);
    let changes_nothing = |run: &Run, words: &str| {
        let writer = "u/implementer#0";
        let told = run.tells_of_parts(root, writer, system(words));
        run.hands_back(writer);
        run.is_approved(writer);
        let [_, landed] = landed_as("u", "", "");
        run.records([landed]);
        told
    };
    let replaced =
        |words: &str, told: &Event| account(PART_REPLACED, PART_WHOLE, words, told, &[approved()]);
    let stands =
        |words: &str, told: &Event, files| of_part(words, told, &[approved()], None, files);

    let one = changes_nothing(&Run::of(root, "one"), "One.");
    assert_eq!(told_of_parts(&one, "over"), ["none"]);
    assert_eq!(read(root, "."), stands("One.", &one, [0, files()]));
    let two = changes_nothing(&Run::of(root, "two"), "Two.");
    assert_eq!(told_of_parts(&two, "over"), [that_of(["u", "one"])]);
    let earlier = replaced("One.", &one);
    let expected = [stands("Two.", &two, [0, files()]), earlier.clone()].concat();
    assert_eq!(read(root, "."), expected);

    holds(
        root,
        &[("docs/new.txt".to_string(), "new\n".to_string())],
        &[],
    );
    let expected = [stands("Two.", &two, [1, files()]), earlier.clone()].concat();
    assert_eq!(read(root, "."), expected);
    let third = Run::of(root, "three");
    let three = third.builds_parts("u", system("Three."));
    third.reaches_main();
    let four = changes_nothing(&Run::of(root, "four"), "Four.");
    assert_eq!(told_of_parts(&four, "over"), [that_of(["u", "three"])]);
    let expected = [
        stands("Four.", &four, [0, files()]),
        replaced("Three.", &three),
        replaced("Two.", &two),
        earlier,
    ];
    assert_eq!(read(root, "."), expected.concat());
}

/// GIVEN a project whose one piece is to say what the system is, WHEN `rigger run` drives it and its writer
/// changes no file, THEN the piece lands as the driver records it, and its account stands with nothing to
/// merge.
#[test]
fn the_account_of_a_real_run_that_only_describes_the_project_stands() {
    const ARMS: &str = r#"  *"Do the unit."*)
    own_account=1
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"The system is described.","account":{"of":"piece","unit":"solo","not_done":"","parts":[{"of":"system","account":"It bills people."}]}}' >&2
    ;;
  *"Review it."*)
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo '{"verdict":"approve"}'
    ;;
"#;
    let project = project_of_agents(&SOLO_AGENTS, SOLO);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, _fake) = run_on_arms(root, &["run"], scratch.path(), ARMS);
    assert!(ok, "the piece lands: {out}\n{err}");
    let events = read_run_events(root);
    let told = (events.iter().filter(|e| e.type_ == TYPE_DECISION_MADE))
        .find(|e| e.decode::<Value>().unwrap()["id"] == "account-solo")
        .unwrap();
    let mut stands = account(
        PART_STANDS,
        PART_WHOLE,
        "It bills people.",
        told,
        &[approved()],
    );
    stands.pop();
    let mut reads = read(root, ".");
    let files = reads.pop().unwrap();
    let (changed, _) = PART_FILES.split_once('{').unwrap();
    assert!(files.starts_with(changed), "{files}");
    assert_eq!(reads, stands);
}

/// The functions a piece adds to the group of [`members_of_rates`], in `src/levy.rs`.
const OF_LEVY: [&str; 2] = ["levy", "duty"];

/// What the files of that group hold once a piece added `src/levy.rs` to it.
fn rates_with_a_levy() -> Vec<(String, String)> {
    calling_each_other(&[
        ("src/rates.rs", &OF_RATES),
        ("src/table.rs", &OF_TABLE),
        ("src/levy.rs", &OF_LEVY),
    ])
}

/// GIVEN a piece whose own work adds to a group or a concept more than it still is mostly the same one by, or
/// makes one, WHEN its writer says in its own tree what that part is for, naming a member it found there or one
/// it added, THEN the account is recorded with every member the part has in that tree, and once the piece is on
/// the main line it is that part's, which holds those members and no others.
#[test]
fn the_account_of_a_part_its_own_piece_grew_or_made_is_that_parts() {
    let doc = |file: &str, title: &str, cites: &[&str]| {
        let cites: String = cites.iter().map(|of| format!("- [it]({of})\n")).collect();
        (file.to_string(), format!("# {title}\n\n{cites}"))
    };
    let ships = || calling_each_other(&[("src/ship.rs", &["ship", "pack", "send"])]);
    let about_ships = doc("docs/ship.md", "What we ship", &["src/ship.rs"]);
    let rates = ["src/rates.rs", "src/table.rs", "src/table.rs:2"];
    let plans: Vec<String> = (1..=4).map(|at| format!("docs/plan-{at}.md")).collect();
    let plans: Vec<&str> = plans.iter().map(String::as_str).collect();
    let plan = |at: &&str| doc(at, "A plan", &["docs/rates.md"]);
    let wider = doc(
        "docs/rates.md",
        "What we charge",
        &[&rates[..], &plans].concat(),
    );
    let wider: Vec<_> = plans.iter().map(plan).chain([wider]).collect();
    // (the part, the member named, what the piece writes, how many members the part had, none where the piece
    // made it, and has)
    let cases = [
        ("group", "src/rates.rs", rates_with_a_levy(), Some(10), 13),
        (
            "group",
            "src/levy.rs::duty",
            rates_with_a_levy(),
            Some(10),
            13,
        ),
        ("group", "src/ship.rs", ships(), None, 4),
        ("concept", "docs/rates.md", wider.clone(), Some(3), 7),
        ("concept", "docs/plan-3.md", wider, Some(3), 7),
        (
            "concept",
            "docs/ship.md",
            [ships(), vec![about_ships]].concat(),
            None,
            2,
        ),
    ];
    for (of, member, files, had, has) in cases {
        let dir = project_of_parts();
        let root = dir.path();
        let run = Run::of(root, "r");
        if let Some(had) = had {
            let found = if of == "group" {
                "src/rates.rs"
            } else {
                "docs/rates.md"
            };
            let parts = json!([part_is_for(of, found, "As it was.")]);
            let before = Run::of(root, "q").tells_of_parts(root, "p/implementer#0", parts);
            let members = members(&before)[0].as_array().unwrap().len();
            assert_eq!(members, had, "premise: {of} {member}");
        }
        let parts = json!([part_is_for(of, member, "As it is now.")]);
        let told = run.builds_in_its_tree("u", &[(files, &[])], parts);
        let written = members(&told)[0].as_array().expect(member).clone();
        assert_eq!(written.len(), has, "{of} {member}: {written:?}");
        run.reaches_main();
        let part = match of {
            "group" => group_of(root, member.split(':').next().unwrap()),
            _ => concept_of(root, member),
        };
        let files = written
            .iter()
            .map(|id| id.as_str().unwrap().split(':').next());
        let files = files.collect::<std::collections::BTreeSet<_>>().len();
        let whole = Some([has, has, 0]);
        let expected = of_part("As it is now.", &told, &[approved()], whole, [0, files]);
        assert_eq!(
            read(root, &part)[..expected.len()],
            expected,
            "{of} {member}"
        );
    }
}

/// GIVEN a piece that added to a group and said what that is for now, WHEN a later piece of its run, whose tree
/// has it, says so anew, THEN the first's is the account that existed for it, before either is on the main
/// line; and once both are, the later stands, in sight of the one it replaced.
#[test]
fn a_later_piece_of_a_run_has_the_account_an_earlier_one_wrote_of_a_part_it_grew() {
    let dir = project_of_parts();
    let root = dir.path();
    let run = Run::of(root, "r");
    let tells = |words: &str| json!([part_is_for("group", "src/levy.rs", words)]);
    let first = run.builds_in_its_tree("u", &[(rates_with_a_levy(), &[])], tells("First."));
    assert_eq!(told_of_parts(&first, "over"), ["none"]);
    let more = vec![("docs/more.txt".to_string(), "more\n".to_string())];
    let later = run.builds_in_its_tree("v", &[(more, &[])], tells("Later."));
    assert_eq!(told_of_parts(&later, "over"), [that_of(["u", "r"])]);
    assert_eq!(members(&later), members(&first));
    run.reaches_main();
    let expected = [
        of_part("Later.", &later, &[approved()], Some([13, 13, 0]), [0, 3]),
        account(PART_REPLACED, PART_WHOLE, "First.", &first, &[approved()]),
    ];
    assert_eq!(
        read(root, &group_of(root, "src/levy.rs")),
        expected.concat()
    );
}

/// GIVEN a piece that says what a group is for once it moved a file of it, or added one, or moved one and wrote
/// another where that was, WHEN its run lands, a later piece having moved the file on or not, THEN the group has
/// that account before, as one pending, and after, by the same count whether the main line takes the run by a
/// squash, a merge or a fast-forward: of the members it was written for every one is there, and no other.
#[test]
fn a_part_whose_files_a_run_moved_has_its_account_however_the_run_lands() {
    let text = |files: Vec<(String, String)>, of: &str| {
        let text = files.into_iter().find(|(file, _)| file == of);
        text.unwrap().1
    };
    let table = text(rates_and_mail(), "src/table.rs");
    let moved = vec![("src/tariff.rs".to_string(), table.clone())];
    let on = vec![("src/prices.rs".to_string(), table)];
    let replaced = calling_each_other(&[
        ("src/rates.rs", &OF_RATES),
        ("src/tariff.rs", &OF_TABLE),
        ("src/table.rs", &OF_LEVY),
    ]);
    let other = vec![(
        "src/other.rs".to_string(),
        text(replaced.clone(), "src/table.rs"),
    )];
    let levy = text(rates_with_a_levy(), "src/levy.rs");
    let duty = vec![("src/duty.rs".to_string(), levy)];
    let apart = calling_each_other(&[("src/levy.rs", &["toll", "fee"])]);
    let moves = || (moved.clone(), &["src/table.rs"][..]);
    type Case<'c> = (&'c str, Vec<Work<'c>>, Vec<Work<'c>>, usize, usize);
    // (the case, the commits of the piece that tells of the group, those of the later one, how many members the
    // group had for the first and how many of its files there are)
    let cases: [Case; 6] = [
        ("moved", vec![moves()], vec![], 10, 2),
        (
            "moved, with another in its place",
            vec![moves(), (replaced.clone(), &[])],
            vec![],
            13,
            3,
        ),
        (
            "moved, with another in its place, and that on by a later piece",
            vec![moves(), (replaced, &[])],
            vec![(other, &["src/table.rs"])],
            13,
            3,
        ),
        (
            "moved, and on by a later piece",
            vec![moves()],
            vec![(on, &["src/tariff.rs"])],
            10,
            2,
        ),
        (
            "added, and moved by a later piece",
            vec![(rates_with_a_levy(), &[])],
            vec![(duty.clone(), &["src/levy.rs"])],
            13,
            3,
        ),
        (
            "added, and moved by a later piece with another in its place",
            vec![(rates_with_a_levy(), &[])],
            vec![(duty, &["src/levy.rs"]), (apart, &[])],
            13,
            3,
        ),
    ];
    for (case, work, later, count, files) in &cases {
        for way in WAYS {
            let dir = project_of_parts();
            let root = dir.path();
            let run = Run::of(root, "r");
            let parts = json!([part_is_for("group", "src/rates.rs", "As it is now.")]);
            let told = run.builds_in_its_tree("u", work, parts);
            assert_eq!(
                members(&told)[0].as_array().unwrap().len(),
                *count,
                "{case}"
            );
            if *count == 10 {
                let pending = account(
                    PART_PENDING,
                    PART_WHOLE,
                    "As it is now.",
                    &told,
                    &[approved()],
                );
                let group = group_of(root, "src/rates.rs");
                assert_eq!(read(root, &group), none_recorded(&[pending]), "{case}");
            }
            if !later.is_empty() {
                let parts = json!([{"of": "system", "account": "It bills people."}]);
                run.builds_in_its_tree("v", later, parts);
            }
            takes(root, way, &run.item());
            let whole = Some([*count, *count, 0]);
            // By a fast-forward alone the later piece is a commit of the main line of its own.
            let since = usize::from(!later.is_empty() && way == "a fast-forward");
            let since = [since, *files];
            let expected = of_part("As it is now.", &told, &[approved()], whole, since);
            let stands = read(root, &group_of(root, "src/rates.rs"));
            assert_eq!(stands, expected, "{case}, by {way}");
        }
    }
}

/// GIVEN two groups and the system with accounts on the main line, WHEN `rigger run` drives a piece that adds a
/// file to one group and says anew what that is for, one that deletes a file the group had before the run, one
/// that deletes the file the first added and the whole of the other group, neither answering about any file, and
/// then a review of all that landed, THEN the first's reviewers are given the account the group had, and each
/// later piece's, its writer and those of the whole the one the first piece wrote, with the system's and that
/// of each other group a file they review was in.
#[test]
fn the_reviewers_of_a_deletion_are_given_what_the_parts_the_file_was_in_are_for() {
    let workflow = r#"defaults:
  grounder: symbols
gates:
  ok: { run: "true", kind: core }
stages:
  adds:
    agent: worker
    gates: [ok]
    on_pass: merge
    coverage: "`src/rates.rs` charges a levy"
    review: { lenses: [lens], adjudicator: judge }
  deletes:
    needs: [adds]
    agent: worker
    gates: [ok]
    on_pass: merge
    coverage: "`src/table.rs` is gone"
    review: { lenses: [lens], adjudicator: judge }
  drops:
    needs: [deletes]
    agent: worker
    gates: [ok]
    on_pass: merge
    coverage: "there is no levy"
    review: { lenses: [lens], adjudicator: judge }
  audits:
    needs: [drops]
    agents: [lens]
    adjudicator: judge
    gates: [ok]
"#;
    let agents = [
        ("worker", "Do the unit."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    let project = project_of_agents(&agents, workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    init_event_log(root);
    holds(root, &rates_and_mail(), &[]);
    let [group, mail] = ["src/rates.rs", "src/mail.rs"].map(|of| is_in(root, of).0.unwrap());
    let before = Run::of(root, "before");
    let parts = json!([
        part_is_for("group", "src/rates.rs", "It works out what we charge."),
        part_is_for("group", "src/mail.rs", "It posts the bill."),
        {"of": "system", "account": "It bills people."},
    ]);
    let told = before.builds_parts("u", parts);
    before.reaches_main();

    let files = ["src/rates.rs", "src/table.rs", "src/levy.rs"];
    let files: Vec<Value> = (files.iter())
        .map(|path| json!({"path": path, "account": "What we charge."}))
        .collect();
    let mut plain = piece_account("adds", "It charges a levy.", "");
    plain["account"]["files"] = json!(files);
    let mut adds = plain.clone();
    adds["account"]["parts"] = json!([part_is_for("group", "src/levy.rs", "With a levy.")]);
    let written: String = (rates_with_a_levy().iter())
        .map(|(file, text)| format!("cat > {file} <<'RS'\n{text}RS\n"))
        .collect();
    let [deletes, drops] =
        ["deletes", "drops"].map(|unit| piece_account(unit, "It does with less.", ""));
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    printf '%s\n' "$first" > "$here/${{RIGGER_SPAWN%%/*}}"
    case "$RIGGER_SPAWN" in
    adds/*)
{written}
        "$RIGGER_TEST_BIN" emit DecisionMade '{adds}' >&2 || "$RIGGER_TEST_BIN" emit DecisionMade '{plain}' >&2 ;;
    deletes/*)
        rm src/table.rs
        "$RIGGER_TEST_BIN" emit DecisionMade '{deletes}' >&2 ;;
    *)
        rm src/levy.rs src/mail.rs
        "$RIGGER_TEST_BIN" emit DecisionMade '{drops}' >&2 ;;
    esac
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens-${{RIGGER_SPAWN%%/*}}"
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo '{{"verdict":"approve"}}'
    ;;
"#
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "every piece lands: {out}\n{err}");
    assert_eq!(
        lacked(&read_run_events(root), "infra-retry"),
        [Value::Null; 0]
    );

    let events = read_run_events(root);
    let anew = (events.iter().filter(|e| e.type_ == TYPE_DECISION_MADE))
        .find(|e| e.decode::<Value>().unwrap()["id"] == "account-adds")
        .unwrap();
    let task = |of: &str| recorded_task(&fake.path().join("bin").join(of));
    let [called, mail] = [&group, &mail].map(|of| part_called("group", of));
    let system = given_of(PART_SYSTEM, "It bills people.", &told, None);
    let words = "It works out what we charge.";
    let had = system.clone() + &given_of(&called, words, &told, Some([10, 10, 0]));
    let levied = |members| given_of(&called, "With a levy.", anew, Some(members));
    let has = |members| system.clone() + &levied(members);
    let posts = given_of(&mail, "It posts the bill.", &told, Some([4, 4, 0]));
    let is_left = [&system, &posts, &levied([13, 5, 0])]
        .map(String::as_str)
        .concat();
    for (writer, parts) in [("adds", &had), ("deletes", &has([13, 13, 0]))] {
        let known = fill(PARTS_KNOWN, &[("parts", parts)]);
        let given = task(writer);
        assert!(given.contains(&known), "{writer}: {known}\nin\n{given}");
    }
    let slots = [
        ("unit", "adds"),
        ("part", &*part_with("group", "src/levy.rs")),
        ("words", "With a levy."),
    ];
    let written = fill(REVIEW_PART, &slots);
    // (what is reviewed, what was written with it, what is on record)
    let reviewed = [
        ("adds", &*written, had),
        ("deletes", REVIEW_PARTS_NONE, has([13, 8, 0])),
        ("drops", REVIEW_PARTS_NONE, is_left.clone()),
        ("audits", &written, is_left),
    ];
    for (of, written, parts) in reviewed {
        let reviewed = fill(REVIEW_PARTS, &[("written", written), ("parts", &parts)]);
        let given = task(&format!("lens-{of}"));
        assert!(given.contains(&reviewed), "{of}: {reviewed}\nin\n{given}");
    }
}

/// The owner says at a terminal in `root`, by `rigger correct`, that `part` is for `words`, or accepts the
/// account beside what he said where that is `--accept`; and is printed what `show` then says of it. The one
/// record that is.
pub(crate) fn owner_says(root: &Path, part: &str, words: &str) -> Event {
    let before = read_run_events(root).len();
    let printed = run_rigger_ok(root, &["correct", part, words]);
    let shown = run_rigger_ok(root, &["graph", "--show", part]);
    assert_eq!(printed, shown, "{part}: {words}");
    let mut events = read_run_events(root);
    assert_eq!(events.len(), before + 1, "{part}: {words}");
    events.pop().unwrap()
}

/// What the decision `record` holds.
pub(crate) fn data(record: &Event) -> Value {
    record.decode().unwrap()
}

/// The id of the decision `record`.
pub(crate) fn id_of(record: &Event) -> String {
    data(record)["id"].as_str().unwrap().to_string()
}

/// `text` of the decision `record`: when it was made, and its id.
fn decided(text: &str, record: &Event) -> String {
    let (at, id) = (utc(record.recorded_at), id_of(record));
    fill(text, &[("at", &at), ("id", &id)])
}

/// How the owner's correction of `words` reads that `record` holds: called `called`, with `more` said of it.
pub(crate) fn correction(
    called: &str,
    words: &str,
    record: &Event,
    more: &[String],
) -> Vec<String> {
    let head = fill(PART_WHOLE, &[("account", called), ("words", words)]);
    let written = decided(PART_BY_THE_OWNER, record);
    [&[head, written, PART_REVIEW_OWNER.to_string()], more].concat()
}

/// How the account of `words` reads that `record` holds where it is beside the owner's correction: `sight`
/// says whether that is the one he corrected, and `since` what became of its part since it landed.
fn beneath(words: &str, record: &Event, sight: &str, since: &[String]) -> Vec<String> {
    let more = [approved(), sight.to_string()];
    let account = account(PART_BENEATH, PART_WHOLE, words, record, &more);
    [&account, since].concat()
}

/// GIVEN a file, a group, a concept and the system, with an account on the main line and with none, WHEN the
/// owner corrects what one is for with `rigger correct`, corrects it again or accepts the account beside his
/// words, THEN it reads as he said, until the last of these, which brings back no correction he had replaced;
/// each that ended is listed with how; and what is no correction of his, or of no part, records nothing.
#[test]
fn the_owners_correction_stands_until_he_accepts_the_account_beside_it() {
    a_file_is_corrected_and_followed();
    a_file_of_no_account_is_given_one_and_what_is_refused_records_nothing();
    a_group_a_concept_and_the_system_are_corrected();
}

fn a_file_is_corrected_and_followed() {
    const MOVED: &str = "data/moved.dat";
    let (dir, first) = project_with_rates();
    let root = dir.path();
    let early = Run::on(root, ["early", "here"], "main", judged());
    let writer = "u/implementer#0";
    let words = json!([{"path": RATES, "account": "As early has it."}]);
    let late = early.tells(writer, words);
    early.hands_back(writer);
    early.is_approved(writer);

    let none = [changes([0, 0, 0])];
    let replaced = || {
        account(
            PART_REPLACED,
            PART_WHOLE,
            "The rates.",
            &first,
            &[approved()],
        )
    };
    let one = owner_says(root, RATES, "What the\nowner says.");
    let said = |id: &str, words: &str| {
        let slots = [("part", RATES), ("words", words)];
        json!({"id": id, "summary": fill(CORRECTION_SUMMARY, &slots)})
    };
    let correcting = |words: &str, over: [&str; 2], commit: &str| {
        let files = json!([{"path": RATES, "account": words, "over": that_of(over)}]);
        json!({"of": "correction", "files": files, "base": "main", "commit": commit})
    };
    let at = git_out(root, &["rev-parse", "main"]);
    let mut expected = said(&id_of(&one), "What the owner says.");
    expected["account"] = correcting("What the\nowner says.", ["u", "first"], &at);
    assert_eq!(data(&one), expected);
    let stands = correction(PART_STANDS, "What the owner says.", &one, &[]);
    let pending = account(
        PART_PENDING,
        PART_WHOLE,
        "As early has it.",
        &late,
        &[approved()],
    );
    let expected = [
        stands.clone(),
        beneath("The rates.", &first, PART_CORRECTED, &none),
        pending,
    ];
    assert_eq!(read(root, RATES), expected.concat(), "corrected");

    early.lands_writing("u", &[rates(&[(1, "one"), (2, "two")])]);
    early.reaches_main();
    let by_early = |sight: &str, since: &[String]| beneath("As early has it.", &late, sight, since);
    let expected = [stands, by_early(PART_UNSEEN_CORRECTION, &none), replaced()];
    assert_eq!(read(root, RATES), expected.concat(), "landed after it");

    let two = owner_says(root, RATES, "As he has it now.");
    let at = git_out(root, &["rev-parse", "main"]);
    let mut expected = said(&id_of(&two), "As he has it now.");
    expected["account"] = correcting("As he has it now.", ["u", "early"], &at);
    expected["supersedes"] = json!(id_of(&one));
    assert_eq!(data(&two), expected);
    let again = [decided(PART_CORRECTED_AGAIN, &two)];
    let was_one = correction(PART_REPLACED, "What the owner says.", &one, &again);
    let expected = [
        correction(PART_STANDS, "As he has it now.", &two, &[]),
        by_early(PART_CORRECTED, &none),
        was_one.clone(),
        replaced(),
    ];
    assert_eq!(read(root, RATES), expected.concat(), "corrected again");

    let accepted = owner_says(root, RATES, "--accept");
    let slots = [("id", &*id_of(&two)), ("part", RATES)];
    let summary = fill(CORRECTION_ACCEPTED, &slots);
    let expected = json!({"id": id_of(&accepted), "summary": summary, "supersedes": id_of(&two)});
    assert_eq!(data(&accepted), expected);
    let ended = [decided(PART_ACCEPTED, &accepted)];
    let was_two = correction(PART_REPLACED, "As he has it now.", &two, &ended);
    let ended = [was_two, was_one, replaced()].concat();
    let by_early_alone = |since| {
        let account = account(
            PART_STANDS,
            PART_WHOLE,
            "As early has it.",
            &late,
            &[approved()],
        );
        counted(account, since)
    };
    let expected = [by_early_alone(changes([0, 0, 0])), ended.clone()];
    assert_eq!(read(root, RATES), expected.concat(), "accepted");

    let last = owner_says(root, RATES, "As he has it last.");
    assert_eq!(data(&last).get("supersedes"), None, "none stood");
    let reads = |since: &[String]| {
        let stands = correction(PART_STANDS, "As he has it last.", &last, &[]);
        [stands, by_early(PART_CORRECTED, since), ended.clone()].concat()
    };
    assert_eq!(read(root, RATES), reads(&none), "corrected after that");
    reset_runs(root, "here");
    assert_eq!(read(root, RATES), reads(&none), "after the reset");
    let beside = clone_beside(root);
    let other = beside.path().join("ran");
    assert_eq!(read(&other, RATES), reads(&none), "in another clone");

    commits(root, "main", || {
        std::fs::create_dir_all(root.join("data")).unwrap();
        git_ok_with_identity(root, &["mv", RATES, MOVED]);
    });
    let one_more = changes([0, 1, 0]);
    let moved = reads(std::slice::from_ref(&one_more));
    assert_eq!(read(root, MOVED), moved, "by its new path");
    let gone = reads(&[one_more.clone(), PART_GONE.to_string()]);
    assert_eq!(read(root, RATES), gone, "by the path it had");
    commits(root, "main", || put(root, RATES, "another file\n"));
    assert_eq!(read(root, RATES), none_recorded(&[]), "another file there");

    let accepted = owner_says(root, MOVED, "--accept");
    assert_eq!(data(&accepted)["supersedes"], json!(id_of(&last)));
    let was_last = [decided(PART_ACCEPTED, &accepted)];
    let was_last = correction(PART_REPLACED, "As he has it last.", &last, &was_last);
    let expected = [by_early_alone(one_more), was_last, ended.clone()];
    assert_eq!(read(root, MOVED), expected.concat(), "accepted there");
}

fn a_file_of_no_account_is_given_one_and_what_is_refused_records_nothing() {
    const NOTES: &str = "notes.dat";
    let (dir, _) = project_on_main();
    let root = dir.path();
    commits(root, "main", || put(root, NOTES, "a note\n"));
    let run = Run::of(root, "r");
    let envs = handed(run.whose(), "u/implementer#0");
    let refused = |part: &str, words: &str, envs: &[(&str, &str)]| {
        let before = read_run_events(root).len();
        let (_, err, ok) = run_rigger_envs(root, &["correct", part, words], envs);
        assert!(!ok, "{part}: {words:?} is refused");
        let after = read_run_events(root).len();
        assert_eq!(after, before, "{part}: {words:?}: {err}");
    };
    refused(NOTES, "--accept", &[]);
    for blank in ["", " \n"] {
        refused(NOTES, blank, &[]);
    }
    for none in ["none.dat", ".git", "community/1/0", "concept/1/0", "u"] {
        refused(none, "What it is for.", &[]);
    }
    assert_eq!(read(root, NOTES), none_recorded(&[]));

    let one = owner_says(root, NOTES, "What we noted.");
    let of_it = json!([{"path": NOTES, "account": "What we noted.", "over": "none"}]);
    assert_eq!(data(&one)["account"]["files"], of_it);
    let stands = correction(PART_STANDS, "What we noted.", &one, &[]);
    assert_eq!(read(root, NOTES), stands);

    refused(NOTES, "As an agent has it.", &envs);
    refused(NOTES, "--accept", &envs);
    let mut anothers = data(&one);
    anothers["id"] = json!("d");
    let refusal = fill(ACCOUNT_REFUSED_OWNERS, &[("id", "d")]);
    refuses_to_record(&run, &anothers, &refusal);
    let accepts = json!({"id": "d", "summary": "s", "supersedes": id_of(&one)});
    let slots = [("id", "d"), ("correction", &*id_of(&one))];
    refuses_to_record(&run, &accepts, &fill(ACCOUNT_REFUSED_ACCEPTING, &slots));
    assert_eq!(read(root, NOTES), stands, "whatever was refused");

    let accepted = owner_says(root, NOTES, "--accept");
    let ended = [decided(PART_ACCEPTED, &accepted)];
    let was = correction(PART_REPLACED, "What we noted.", &one, &ended);
    assert_eq!(read(root, NOTES), none_recorded(&[was]));
    refused(NOTES, "--accept", &[]);
}

fn a_group_a_concept_and_the_system_are_corrected() {
    let dir = project_of_parts();
    let root = dir.path();
    let (group, concept) = (
        group_of(root, "src/rates.rs"),
        concept_of(root, "docs/rates.md"),
    );
    let run = Run::of(root, "r");
    let told = run.builds_parts(
        "u",
        json!([
            part_is_for("group", "src/rates.rs", "It works out what we charge."),
            part_is_for("concept", "docs/rates.md", "What a price is."),
            {"of": "system", "account": "It bills people."},
        ]),
    );
    run.reaches_main();
    let address = address(["u", "r"], 1);
    let (_, _, ok) = run_rigger(root, &["correct", &address, "What it is for."]);
    assert!(!ok, "an account is no part");

    let of_concept = members(&told).remove(1);
    let of_concept: Vec<&str> = (of_concept.as_array().unwrap().iter())
        .map(|member| member.as_str().unwrap())
        .collect();
    let files = of_concept.iter().map(|member| member.split(':').next());
    let files = files.collect::<std::collections::BTreeSet<_>>().len();
    let in_all = git_out(root, &["ls-files"]).lines().count();
    let parts = [
        (&*group, "It works out what we charge.", Some(10), 2),
        (&concept, "What a price is.", Some(of_concept.len()), files),
        (".", "It bills people.", None, in_all),
    ];
    let fit = |members: Option<usize>| members.map(|all| fits([all, all, 0]));
    let beside = |words: &str, members, files| {
        let since = fit(members).into_iter().chain([files_changed(files)]);
        beneath(words, &told, PART_CORRECTED, &since.collect::<Vec<_>>())
    };
    let mut corrected = Vec::new();
    for (at, (part, words, all, files)) in parts.into_iter().enumerate() {
        let one = owner_says(root, part, "As the owner has it.");
        let entry = &data(&one)["account"]["parts"][0];
        let wrote = &data(&told)["account"]["parts"][at];
        assert_eq!(entry["of"], wrote["of"], "{part}");
        assert_eq!(entry["members"], wrote["members"], "{part}");
        assert_eq!(entry["over"], that_of(["u", "r"]), "{part}");
        let share: Vec<String> = fit(all).into_iter().collect();
        let stands = correction(PART_STANDS, "As the owner has it.", &one, &share);
        let expected = [stands, beside(words, all, [0, files])].concat();
        assert_eq!(read(root, part), expected, "{part}");

        let accepted = owner_says(root, part, "--accept");
        let ended = [decided(PART_ACCEPTED, &accepted)];
        let was = correction(PART_REPLACED, "As the owner has it.", &one, &ended);
        let members = all.map(|all| [all, all, 0]);
        let alone = of_part(words, &told, &[approved()], members, [0, files]);
        assert_eq!(read(root, part), [alone, was.clone()].concat(), "{part}");

        let again = owner_says(root, part, "As he has it now.");
        let stands = correction(PART_STANDS, "As he has it now.", &again, &share);
        corrected.push((stands, was));
    }

    let adder = calling_each_other(&[("src/adder.rs", &["add", "sum", "total"])]);
    let about = "# What we add\n\nThe sums are in `src/adder.rs`.\n";
    let about = [("docs/adder.md".to_string(), about.to_string())];
    holds(root, &[adder, about.to_vec()].concat(), &[]);
    let now = [
        group_of(root, "src/rates.rs"),
        concept_of(root, "docs/rates.md"),
        ".".to_string(),
    ];
    assert_ne!(now[0], group, "premise: the group has another number");
    assert_ne!(now[1], concept, "premise: the concept has another number");
    let changed = [[0, 2], [0, files], [2, in_all + 2]];
    for (at, (stands, was)) in corrected.into_iter().enumerate() {
        let (_, words, all, _) = parts[at];
        let expected = [stands, beside(words, all, changed[at]), was].concat();
        assert_eq!(read(root, &now[at]), expected, "{}", now[at]);
    }
    let adder = group_of(root, "src/adder.rs");
    assert_eq!(read(root, &adder), none_recorded(&[]));
}

/// GIVEN a correction the owner recorded before a run began, the runs before that one reset since, WHEN an
/// agent of that run names it in `supersedes`, by a decision, by a correction of its own or by its piece's
/// account, THEN each is refused on both surfaces, nothing is recorded and the owner's words stand.
#[test]
fn an_agent_of_a_later_run_does_not_end_the_owners_correction() {
    let (dir, _) = project_with_rates();
    let root = dir.path();
    let one = owner_says(root, RATES, "As the owner has it.");
    let stands = read(root, RATES);
    reset_runs(root, "here");
    let later = Run::of(root, "later");

    let mut anothers = data(&one);
    anothers["account"]["files"][0]["account"] = json!("As an agent has it.");
    let holds = json!([{"path": RATES, "holds": true}]);
    let decisions = [
        json!({"id": "d", "summary": "s"}),
        anothers,
        Run::answering("u/implementer#0", holds),
    ];
    let slots = [("id", "d"), ("correction", &*id_of(&one))];
    let refusal = fill(ACCOUNT_REFUSED_ACCEPTING, &slots);
    for mut decision in decisions {
        decision["id"] = json!("d");
        decision["supersedes"] = json!(id_of(&one));
        refuses_to_record(&later, &decision, &refusal);
    }
    assert_eq!(read(root, RATES), stands);
}

/// The refusal of the account of the piece `u` for `entries`, each one of [`not_named`] and [`not_it`].
fn unseen_in(entries: &[String]) -> String {
    let slots = [("id", "account-u"), ("entries", &*entries.join("\n"))];
    fill(ACCOUNT_REFUSED_UNSEEN, &slots)
}

/// That an entry of `part` does not name the owner's correction `record` that exists for its writer, as `told`.
fn not_named(part: &str, record: &Event, told: &[String]) -> String {
    let slots = [
        ("part", part),
        ("correction", &*id_of(record)),
        ("told", &told.join("\n")),
    ];
    fill(ACCOUNT_UNSEEN, &slots)
}

/// That an entry of `part` names the correction `record`, where what exists for its writer is `told`.
fn not_it(part: &str, record: &Event, told: &[String]) -> String {
    let slots = [
        ("part", part),
        ("correction", &*id_of(record)),
        ("told", &told.join("\n")),
    ];
    fill(ACCOUNT_NOT_IT, &slots)
}

/// The one answer `says` of [`RATES`], under its key, that names the correction `of`, where one is given.
fn of_rates(says: (&str, Value), of: Option<&Event>) -> Value {
    let (key, words) = says;
    let mut answer = json!({"path": RATES, key: words});
    if let Some(of) = of {
        answer["correction"] = json!(id_of(of));
    }
    json!([answer])
}

/// The writer of the piece `u` of `run` is refused its account with `files`, as [`refuses_to_record`] has it.
fn refuses_files(run: &Run, files: Value, refusal: &str) {
    refuses_to_record(run, &Run::answering("u/implementer#0", files), refusal);
}

/// That the correction whose record is `of` existed for a writer.
fn that_correction(of: &Event) -> Value {
    json!({"correction": id_of(of)})
}

/// That the account of `whose`, a piece and its run, existed for a writer, which was written over the correction
/// whose record is `of`, directly or through others.
fn that_of_over(whose: [&str; 2], of: &Event) -> Value {
    let mut existed = that_of(whose);
    existed["account"]["correction"] = json!(id_of(of));
    existed
}

/// GIVEN a file the owner corrected, whose account on the main line he had read, WHEN a writer answers about it
/// without naming that correction, THEN it is refused with his words and the correction's id and nothing is
/// recorded; and WHEN it names it, THEN a `holds` leaves his words, his and dated, and says which run confirmed
/// them, a `no_longer` disputes them, an account waits beside them while its piece is not on the main line, sent
/// back or approved, and once it is there is what the file is for, his words listed as replaced by it.
#[test]
fn a_writer_answers_for_a_corrected_file_by_naming_the_correction() {
    let holds = || ("holds", json!(true));
    let disputes = || ("no_longer", json!("It went."));
    let writes = || ("account", json!("As the writer has it."));
    // (what the writer says, whether the judge sends it back, whether its run reaches the main line)
    let cases = [
        (holds(), false, true),
        (disputes(), false, true),
        (writes(), true, false),
        (writes(), false, false),
        (writes(), false, true),
    ];
    for (says, is_sent_back, is_on_main) in cases {
        let case = format!("{says:?}, sent back: {is_sent_back}, on main: {is_on_main}");
        let (dir, first) = project_with_rates();
        let root = dir.path();
        let one = owner_says(root, RATES, "As the owner has it.");
        let stands = |more: &[String]| correction(PART_STANDS, "As the owner has it.", &one, more);
        let beside = beneath("The rates.", &first, PART_CORRECTED, &[changes([0, 0, 0])]);

        let run = Run::of(root, "r");
        let refusal = unseen_in(&[not_named(RATES, &one, &stands(&[]))]);
        refuses_files(&run, of_rates(says.clone(), None), &refusal);
        let spawn = "u/implementer#0";
        let told = run.tells(spawn, of_rates(says.clone(), Some(&one)));
        assert_eq!(existed(&told), [that_correction(&one)], "{case}");
        run.hands_back(spawn);
        if is_sent_back {
            run.is_sent_back(spawn);
        } else {
            run.is_approved(spawn);
            run.lands("u");
        }
        if is_on_main {
            run.reaches_main();
        }

        let by_it = |called: &str, review: String| {
            let words = "As the writer has it.";
            account(called, PART_WHOLE, words, &told, &[review])
        };
        let expected = match (says.0, is_on_main) {
            ("holds", _) => [stands(&[said(PART_CONFIRMED, &told, "")]), beside].concat(),
            ("no_longer", _) => {
                let disputed = said(PART_DISPUTED, &told, "It went.");
                [stands(&[disputed]), beside].concat()
            }
            (_, false) => {
                let review = if is_sent_back { refused() } else { approved() };
                [stands(&[]), beside, by_it(PART_PENDING, review)].concat()
            }
            (_, true) => {
                let ended = [said(PART_REPLACED_BY, &told, "")];
                let ended = correction(PART_REPLACED, "As the owner has it.", &one, &ended);
                let was = [approved()];
                let was = account(PART_REPLACED, PART_WHOLE, "The rates.", &first, &was);
                [by_it(PART_STANDS, approved()), ended, was].concat()
            }
        };
        assert_eq!(read(root, RATES), expected, "{case}");
    }
}

/// GIVEN a run whose first piece wrote a file's account and landed it, WHEN the owner then corrects the file, or
/// that piece wrote over a correction and he then records another, THEN the writer of the second piece is refused
/// an answer that does not name what he said last, and given his words; and once it writes over those, a third
/// answers for that account alone.
#[test]
fn a_later_piece_of_a_run_answers_for_what_the_owner_said_since_the_first_landed() {
    for wrote_over_one in [false, true] {
        let (dir, _) = project_with_rates();
        let root = dir.path();
        let run = Run::of(root, "r");
        let earlier = wrote_over_one.then(|| owner_says(root, RATES, "As he had it first."));
        let says = ("account", json!("As the first piece has it."));
        let wrote = run.builds("v", of_rates(says, earlier.as_ref()));
        let over = earlier
            .as_ref()
            .map_or(that_of(["u", "first"]), that_correction);
        assert_eq!(existed(&wrote), [over], "{wrote_over_one}");

        let last = owner_says(root, RATES, "As he has it now.");
        let stands = correction(PART_STANDS, "As he has it now.", &last, &[]);
        let refusal = unseen_in(&[not_named(RATES, &last, &stands)]);
        for named in [None, earlier.as_ref()] {
            let files = of_rates(("holds", json!(true)), named);
            refuses_files(&run, files, &refusal);
        }
        let says = ("account", json!("As the second has it."));
        let second = run.builds("w", of_rates(says, Some(&last)));
        assert_eq!(
            existed(&second),
            [that_correction(&last)],
            "{wrote_over_one}"
        );

        let files = of_rates(("holds", json!(true)), None);
        let third = run.tells("x/implementer#0", files);
        let over = that_of_over(["w", "r"], &last);
        assert_eq!(existed(&third), [over], "{wrote_over_one}");
    }
}

/// GIVEN a writer that was started with the owner's correction of a file, WHEN what exists for it has changed by
/// the time it names that correction, the owner having accepted the account beside it, or another piece of its run
/// having written over it, or nothing being recorded any more, THEN it is refused with what exists for it now,
/// and its answer about that is taken.
#[test]
fn a_correction_that_is_gone_is_refused_with_what_exists_for_the_writer_now() {
    let (accepted, written_over) = ("he accepted", "another piece wrote over it");
    for since in [
        accepted,
        written_over,
        "he accepted, and none was beside it",
    ] {
        let (dir, first) = match [accepted, written_over].contains(&since) {
            true => {
                let (dir, first) = project_with_rates();
                (dir, Some(first))
            }
            false => {
                let (dir, _) = project_on_main();
                commits(dir.path(), "main", || put(dir.path(), RATES, "one\n"));
                (dir, None)
            }
        };
        let root = dir.path();
        let one = owner_says(root, RATES, "As the owner has it.");
        let run = Run::of(root, "r");
        // The account that exists now: its record, its words and whose it is.
        let exists = match since == written_over {
            true => {
                let says = ("account", json!("As another has it."));
                let wrote = run.builds("v", of_rates(says, Some(&one)));
                Some((wrote, "As another has it.", ["v", "r"]))
            }
            false => {
                owner_says(root, RATES, "--accept");
                first.map(|first| (first, "The rates.", ["u", "first"]))
            }
        };

        let told = exists.as_ref().map(|(record, words, _)| {
            let mut lines = account(PART_STANDS, PART_WHOLE, words, record, &[approved()]);
            lines.pop();
            lines
        });
        let told = told.unwrap_or_else(|| none_recorded(&[]));
        let fits = || match exists {
            Some(_) => ("holds", json!(true)),
            None => ("only", json!("It holds rates.")),
        };
        let refusal = unseen_in(&[not_it(RATES, &one, &told)]);
        refuses_files(&run, of_rates(fits(), Some(&one)), &refusal);
        let taken = run.tells("u/implementer#0", of_rates(fits(), None));
        let over = match &exists {
            Some((.., whose)) if since == written_over => that_of_over(*whose, &one),
            Some((.., whose)) => that_of(*whose),
            None => json!("none"),
        };
        assert_eq!(existed(&taken), [over], "{since}");
    }
}

/// GIVEN a file, a group and the system, each corrected by the owner, WHEN a writer's account says what the
/// three are for and names none of these corrections, THEN it is refused once, with all three; and WHEN it names
/// each, THEN each is recorded as written over that correction, and replaces it once it is on the main line.
#[test]
fn a_group_and_the_system_are_held_to_their_corrections_as_a_file_is() {
    let dir = project_of_parts();
    let root = dir.path();
    let group = group_of(root, "src/rates.rs");
    let parts = ["src/rates.rs", &*group, "."];
    let ones = parts.map(|part| owner_says(root, part, "As the owner has it."));
    let run = Run::of(root, "r");
    let telling = |named: bool| {
        let mut account = Run::telling_parts(
            "u/implementer#0",
            json!([
                part_is_for("group", "src/table.rs", "As the writer has it."),
                {"of": "system", "account": "As the writer has it."},
            ]),
        );
        let files = json!([{"path": "src/rates.rs", "account": "As the writer has it."}]);
        account["account"]["files"] = files;
        if named {
            let entries = [("files", 0), ("parts", 0), ("parts", 1)];
            for ((key, at), one) in entries.into_iter().zip(&ones) {
                account["account"][key][at]["correction"] = json!(id_of(one));
            }
        }
        account
    };
    let named = [
        "src/rates.rs".to_string(),
        part_with("group", "src/table.rs"),
        PART_SYSTEM.to_string(),
    ];
    let entries: Vec<String> = (named.iter().zip(&ones))
        .map(|(part, one)| {
            let told = correction(PART_STANDS, "As the owner has it.", one, &[]);
            not_named(part, one, &told)
        })
        .collect();
    refuses_to_record(&run, &telling(false), &unseen_in(&entries));

    let spawn = "u/implementer#0";
    let told = run.records_by_its_tool(root, spawn, telling(true));
    let of_parts = [that_correction(&ones[1]), that_correction(&ones[2])];
    assert_eq!(existed(&told), [that_correction(&ones[0])]);
    assert_eq!(told_of_parts(&told, "over"), of_parts);
    assert_eq!(members(&told), [json!(members_of_rates()), Value::Null]);
    let beside = |part: &str| read(root, part)[0].clone();
    let words = |words: &str| fill(PART_WHOLE, &[("account", PART_STANDS), ("words", words)]);
    run.is_whole(spawn);
    assert_eq!(
        parts.map(beside),
        [(); 3].map(|()| words("As the owner has it."))
    );

    run.reaches_main();
    let in_all = git_out(root, &["ls-files"]).lines().count();
    let stands = [
        account(
            PART_STANDS,
            PART_WHOLE,
            "As the writer has it.",
            &told,
            &[approved()],
        ),
        of_part(
            "As the writer has it.",
            &told,
            &[approved()],
            Some([10, 10, 0]),
            [0, 2],
        ),
        of_part(
            "As the writer has it.",
            &told,
            &[approved()],
            None,
            [0, in_all],
        ),
    ];
    for ((part, stands), one) in parts.iter().zip(stands).zip(&ones) {
        let by = [said(PART_REPLACED_BY, &told, "")];
        let ended = correction(PART_REPLACED, "As the owner has it.", one, &by);
        assert_eq!(read(root, part), [stands, ended].concat(), "{part}");
    }
}

/// GIVEN a group, a concept and the system, each corrected by the owner, WHEN what exists of them for a writer
/// has changed since, he having accepted the account beside his words or there being none, or another piece of the
/// writer's run having written over them, or he having corrected them again after that piece landed, THEN an
/// account that names what was before is refused once, each part with what exists now, and one that answers for
/// that is taken; and a writer of another run answers for the correction while it stands.
#[test]
fn a_part_is_answered_for_by_what_exists_of_it_for_the_writer_now() {
    let (accepted, bare, written_over, again) = (
        "he accepted",
        "he accepted, and none was beside it",
        "another piece wrote over it",
        "another piece wrote over it, and he corrected it again",
    );
    for since in [accepted, bare, written_over, again] {
        let dir = project_of_parts();
        let root = dir.path();
        let parts = [
            group_of(root, "src/rates.rs"),
            concept_of(root, "docs/rates.md"),
            ".".to_string(),
        ];
        let called = [
            part_with("group", "src/rates.rs"),
            part_with("concept", "docs/rates.md"),
            PART_SYSTEM.to_string(),
        ];
        let telling = |words: &str, named: Option<&[Event; 3]>| {
            let mut told = json!([
                part_is_for("group", "src/rates.rs", words),
                part_is_for("concept", "docs/rates.md", words),
                {"of": "system", "account": words},
            ]);
            for (at, one) in named.into_iter().flatten().enumerate() {
                told[at]["correction"] = json!(id_of(one));
            }
            told
        };
        let he_says = |words: &str| parts.each_ref().map(|part| owner_says(root, part, words));
        let refusal_of = |entry: &dyn Fn(usize) -> String| unseen_in(&[0, 1, 2].map(entry));
        let his = |ones: &[Event; 3], words: &str| {
            refusal_of(&|at| {
                let told = correction(PART_STANDS, words, &ones[at], &[]);
                not_named(&called[at], &ones[at], &told)
            })
        };

        let first = (since == accepted).then(|| {
            let first = Run::of(root, "first");
            let told = first.builds_parts("u", telling("As it was.", None));
            first.reaches_main();
            told
        });
        let ones = he_says("As the owner has it.");
        let run = Run::of(root, "r");
        // The account that exists for the writer, if one does: its record, its words and whose it is.
        let wrote = match since == written_over || since == again {
            true => {
                let told = run.builds_parts("v", telling("As another has it.", Some(&ones)));
                let over = ones.each_ref().map(that_correction);
                assert_eq!(told_of_parts(&told, "over"), over, "{since}");
                let (other, unnamed) = (Run::of(root, "s"), telling("As s has it.", None));
                refuses(&other, &unnamed, &his(&ones, "As the owner has it."));
                Some((told, "As another has it.", ["v", "r"]))
            }
            false => {
                he_says("--accept");
                first.map(|told| (told, "As it was.", ["u", "first"]))
            }
        };
        let anew = (since == again).then(|| he_says("As he has it now."));

        let refusal = match &anew {
            Some(anew) => his(anew, "As he has it now."),
            None => {
                let told = wrote.as_ref().map(|(record, words, _)| {
                    let review = [approved()];
                    let mut told = account(PART_STANDS, PART_WHOLE, words, record, &review);
                    told.pop();
                    told
                });
                let told = told.unwrap_or_else(|| none_recorded(&[]));
                refusal_of(&|at| not_it(&called[at], &ones[at], &told))
            }
        };
        let words = "As the writer has it.";
        refuses(&run, &telling(words, Some(&ones)), &refusal);
        if anew.is_some() {
            refuses(&run, &telling(words, None), &refusal);
        }

        let taken = telling(words, anew.as_ref());
        let taken = run.tells_of_parts(root, "u/implementer#0", taken);
        let over = match (&anew, &wrote) {
            (Some(anew), _) => anew.each_ref().map(that_correction),
            (None, Some((.., whose))) if since == written_over => {
                ones.each_ref().map(|one| that_of_over(*whose, one))
            }
            (None, Some((.., whose))) => [(); 3].map(|()| that_of(*whose)),
            (None, None) => [(); 3].map(|()| json!("none")),
        };
        assert_eq!(told_of_parts(&taken, "over"), over, "{since}");
    }
}

/// GIVEN a run whose first piece wrote over the owner's corrections of a file and of the group that is in, and whose
/// second renamed that file and confirmed what the first wrote, WHEN its check-in writes over his correction of
/// another file, THEN the check-in and its reviewers are given beside the first piece that it wrote over his words
/// on the file, by the name that has now, and on the group, with his and with its own; and the reviewers are given
/// his words on the other file beside what the check-in wrote of that.
#[test]
fn a_check_in_is_given_what_its_run_wrote_over_his_words_on_a_file_renamed_since_and_on_a_group() {
    let workflow = r#"defaults:
  grounder: symbols
gates:
  ok: { run: "true", kind: core }
stages:
  writes:
    agent: worker
    gates: [ok]
    on_pass: merge
  implement:
    needs: [writes]
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
  checkin:
    needs: [implement]
    agent: closer
    gates: [ok]
    on_pass: merge
    review: { lenses: [lens], adjudicator: judge }
"#;
    let agents = [
        ("worker", "Do the unit."),
        ("closer", "Close the run."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    let project = project_of_agents(&agents, workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    init_event_log(root);
    holds(root, &rates_and_mail(), &[]);
    let criterion = "the rates are called prices";
    let spec = format!("# Spec\n\n## Done when\n\n- [ ] {criterion}\n");
    std::fs::write(root.join("spec.md"), spec).unwrap();
    let renames = unit_slug(1, criterion);

    let (rates, mail) = ("src/rates.rs", "src/mail.rs");
    let of_rates = owner_says(root, rates, "His rates.");
    let of_group = owner_says(root, &group_of(root, rates), "His group.");
    let of_mail = owner_says(root, mail, "His mail.");
    let over = |mut entry: Value, of: &Event| {
        entry["correction"] = json!(id_of(of));
        json!([entry])
    };
    let anew = |path: &str, words: &str| json!({"path": path, "account": words});
    let mut closes = closing_account("RUN", "Done.");
    closes["account"]["files"] = over(anew(mail, "The mail anew."), &of_mail);
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    case "$RIGGER_SPAWN" in
    writes/*) echo "// more" >> {rates}; {writes} ;;
    *) git mv {rates} src/prices.rs; {renames} ;;
    esac
    ;;
  *"Close the run."*)
    own_account=1
    printf '%s\n' "$first" > "$here/closer"
    run=$(account_asked "$first" run run)
    echo "// more" >> {mail}
    "$RIGGER_TEST_BIN" emit DecisionMade '{closes}' >&2
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens"
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge"
    echo '{{"verdict":"approve"}}'
    ;;
"#,
        writes = emit_answers_and_parts(
            "writes",
            &over(anew(rates, "The rates anew."), &of_rates),
            &over(part_is_for("group", rates, "The group anew."), &of_group),
        ),
        renames = emit_answers(&renames, &json!([{"path": "src/prices.rs", "holds": true}])),
        closes = closes.to_string().replace("RUN", r#"'"$run"'"#),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
    assert!(ok, "the run lands: {out}\n{err}");

    let of_group = part_with("group", rates);
    let over_his: &[_] = &[
        ["src/prices.rs", "His rates.", "The rates anew."],
        [&of_group, "His group.", "The group anew."],
    ];
    let pieces = [(&*renames, criterion, &[][..]), ("writes", "", over_his)];
    let plan = plan_given(criterion, &pieces);
    let events = read_run_events(root);
    let start = events.iter().find(|event| event.type_ == TYPE_RUN_STARTED);
    let run = data(start.unwrap())["run"].as_str().unwrap().to_string();
    let his: String = correction(PART_STANDS, "His mail.", &of_mail, &[])
        .iter()
        .map(|line| format!("  {line}\n"))
        .collect();
    let answers = answer_given(mail, "The mail anew.") + &his;
    let answers = fill(
        REVIEW_ANSWERS,
        &[("unit", "checkin"), ("answers", &answers)],
    );
    for (who, then) in [
        ("closer", &closers_ask(&run)),
        ("lens", &answers),
        ("judge", &answers),
    ] {
        let told = recorded_task(&fake.path().join("bin").join(who));
        let given = plan.clone() + then;
        assert!(told.contains(&given), "{who}: {given}\nin\n{told}");
    }
}

/// GIVEN a file the owner corrected, WHEN a piece renames it in its own tree and answers for it by the name it has
/// there, THEN it is refused without the correction and taken with it, and a next piece that renames it again
/// answers for the first one's account; his words stand while their run is not on the main line, whatever `rigger
/// reset --runs` moved away; and once the main line takes the run, by a squash, a merge or a fast-forward alike,
/// the file has by its last name the account the run left it with, whatever name that was written of, and his words
/// are replaced by the first piece's, so that there is none to accept, and what he says next is over that account.
#[test]
fn the_correction_of_a_file_its_writers_renamed_is_replaced_however_the_run_lands() {
    const MOVED: &str = "moved.dat";
    let (anew, holds) = ("account", "holds");
    // Each piece of the run: what it says of the file, and the name it gave that.
    let runs: [&[(&str, &str)]; 3] = [
        &[(anew, MOVED)],
        &[(anew, "between.dat"), (anew, MOVED)],
        &[(anew, "between.dat"), (holds, MOVED)],
    ];
    for (way, pieces) in WAYS
        .iter()
        .flat_map(|way| runs.map(|pieces| (*way, pieces)))
    {
        let case = format!("{way}: {pieces:?}");
        let (dir, first) = project_with_rates();
        let root = dir.path();
        let one = owner_says(root, RATES, "As the owner has it.");
        let stands = correction(PART_STANDS, "As the owner has it.", &one, &[]);
        let run = Run::on(root, ["r", "here"], "main", judged());
        let beside = tempfile::tempdir().unwrap();
        // What the accounts of the run say, each with its record, the last first.
        let mut wrote: Vec<(String, Event)> = Vec::new();
        let mut confirmed = Vec::new();
        let (mut before, mut was) = (git_out(root, &["rev-parse", "main"]), RATES);
        for (unit, (key, name)) in ["u", "v"].into_iter().zip(pieces) {
            let tree = linked_worktree(root, beside.path().join(format!("r-{unit}")));
            git_ok_with_identity(&tree, &["reset", "-q", "--hard", &before]);
            git_ok_with_identity(&tree, &["mv", was, name]);
            git_ok_with_identity(&tree, &["commit", "-q", "-m", "work"]);
            let commit = git_out(&tree, &["rev-parse", "HEAD"]);

            let spawn = format!("{unit}/implementer#0");
            let words = format!("As {unit} has it.");
            let says = |named: Option<&Event>| {
                let says = if *key == holds {
                    json!(true)
                } else {
                    json!(words)
                };
                let mut files = of_rates((key, says), named);
                files[0]["path"] = json!(name);
                files
            };
            let (named, over) = match unit {
                "u" => {
                    let unnamed = Run::answering(&spawn, says(None)).to_string();
                    let emit = ["emit", TYPE_DECISION_MADE, &unnamed];
                    let (_, err, ok) = run_rigger_envs(&tree, &emit, &handed(run.whose(), &spawn));
                    let refusal = unseen_in(&[not_named(name, &one, &stands)]);
                    assert!(
                        !ok && err.contains(&refusal),
                        "{case}: {refusal}\nin\n{err}"
                    );
                    (Some(&one), that_correction(&one))
                }
                _ => (None, that_of_over(["u", "r"], &one)),
            };
            let record = run.tells_in(&tree, &spawn, says(named));
            assert_eq!(existed(&record), [over], "{case}: {unit}");
            if *key == holds {
                confirmed.push(said(PART_CONFIRMED, &record, ""));
            } else {
                wrote.insert(0, (words, record));
            }
            run.hands_back(&spawn);
            run.is_approved(&spawn);
            git_ok_with_identity(root, &["branch", "-f", &run.item(), &commit]);
            run.records(landed_as(unit, &commit, &before));
            (before, was) = (commit, name);
        }

        let pending = read(root, RATES);
        assert_eq!(pending[..stands.len()], stands, "{case}");
        reset_runs(root, "here");
        assert_eq!(read(root, RATES), pending, "{case}: after the reset");

        takes(root, way, &run.item());
        let (words, last) = &wrote[0];
        let review = [&[approved()], &confirmed[..]].concat();
        let by_it = account(PART_STANDS, PART_WHOLE, words, last, &review);
        let earlier = wrote[1..].iter().flat_map(|(words, record)| {
            account(PART_REPLACED, PART_WHOLE, words, record, &[approved()])
        });
        let (_, over_his) = wrote.last().unwrap();
        let ended = [said(PART_REPLACED_BY, over_his, "")];
        let ended = correction(PART_REPLACED, "As the owner has it.", &one, &ended);
        let was = [approved()];
        let was = account(PART_REPLACED, PART_WHOLE, "The rates.", &first, &was);
        let replaced: Vec<String> = earlier.chain(ended).chain(was).collect();
        let expected = [by_it, replaced.clone()].concat();
        assert_eq!(read(root, MOVED), expected, "{case}");

        let recorded = read_run_events(root).len();
        let (_, err, ok) = run_rigger(root, &["correct", MOVED, "--accept"]);
        assert!(!ok, "{case}: none stands: {err}");
        assert_eq!(read_run_events(root).len(), recorded, "{case}");
        let next = owner_says(root, MOVED, "As he has it now.");
        assert_eq!(data(&next).get("supersedes"), None, "{case}");
        let by = unit_of(&last.meta[META_SPAWN]).unwrap();
        assert_eq!(existed(&next), [that_of_over([by, "r"], &one)], "{case}");
        let mut beneath = account(PART_BENEATH, PART_WHOLE, words, last, &review);
        beneath.extend([PART_CORRECTED.to_string(), changes([0, 0, 0])]);
        let stands = correction(PART_STANDS, "As he has it now.", &next, &[]);
        let expected = [stands, beneath, replaced].concat();
        assert_eq!(read(root, MOVED), expected, "{case}: once more");
    }
}

/// GIVEN a writer whose run began before the main line renamed a file, WHEN the owner then corrects that file, the
/// group it is in, a concept and the system, by what the main line calls the file now, THEN the writer, whose tree
/// has the file by its old name, is refused what it says of each without naming his correction, given his words,
/// and what names each is taken as written over it; so where the run began with work the main line has not got;
/// and so where that line has another file by the old name by now, whose correction is none of the writer's.
#[test]
fn a_writer_whose_run_began_before_a_rename_is_held_to_what_the_owner_said_after_it() {
    for (is_ahead, is_taken) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("ahead: {is_ahead}, the name taken: {is_taken}");
        let dir = project_of_parts();
        let root = dir.path();
        let beside = tempfile::tempdir().unwrap();
        let tree = linked_worktree(root, beside.path().join("r-u"));
        if is_ahead {
            put(&tree, "src/ahead.rs", "pub fn ahead() {}\n");
            git_ok_with_identity(&tree, &["add", "src/ahead.rs"]);
            git_ok_with_identity(&tree, &["commit", "-q", "-m", "what main has not got"]);
        }
        let began = git_out(&tree, &["rev-parse", "HEAD"]);
        let run = Run::begun(root, ["r", "r"], ["main", &began], judged());
        commits(root, "main", || {
            git_ok_with_identity(root, &["mv", "src/table.rs", "src/tariff.rs"]);
        });
        if is_taken {
            commits(root, "main", || {
                put(root, "src/table.rs", "pub fn another() {}\n");
            });
        }

        let parts = [
            "src/tariff.rs".to_string(),
            group_of(root, "src/rates.rs"),
            concept_of(root, "docs/rates.md"),
            ".".to_string(),
        ];
        let ones = parts.map(|part| owner_says(root, &part, "As the owner has it."));
        let anothers = is_taken.then(|| owner_says(root, "src/table.rs", "Of the other one."));
        let spawn = "u/implementer#0";
        // His correction named of the file, if any, and with it his of each part.
        let telling = |named: Option<&Event>| {
            let words = "As the writer has it.";
            let mut account = Run::telling_parts(
                spawn,
                json!([
                    part_is_for("group", "src/rates.rs", words),
                    part_is_for("concept", "docs/rates.md", words),
                    {"of": "system", "account": words},
                ]),
            );
            account["account"]["files"] = json!([{"path": "src/table.rs", "account": words}]);
            if let Some(of_the_file) = named {
                account["account"]["files"][0]["correction"] = json!(id_of(of_the_file));
                for (at, one) in ones[1..].iter().enumerate() {
                    account["account"]["parts"][at]["correction"] = json!(id_of(one));
                }
            }
            account.to_string()
        };
        let called = [
            "src/table.rs".to_string(),
            part_with("group", "src/rates.rs"),
            part_with("concept", "docs/rates.md"),
            PART_SYSTEM.to_string(),
        ];
        let entries: Vec<String> = (called.iter().zip(&ones))
            .map(|(part, one)| {
                let told = correction(PART_STANDS, "As the owner has it.", one, &[]);
                not_named(part, one, &told)
            })
            .collect();
        let recorded = read_run_events(root).len();
        let envs = handed(run.whose(), spawn);
        let emit =
            |account: &str| run_rigger_envs(&tree, &["emit", TYPE_DECISION_MADE, account], &envs);
        let named_another = anothers.as_ref().map(|one| (Some(one), &entries[..1]));
        for (named, entries) in iter::once((None, &entries[..])).chain(named_another) {
            let refusal = unseen_in(entries);
            let (_, err, ok) = emit(&telling(named));
            assert!(
                !ok && err.contains(&refusal),
                "{case}: {refusal}\nin\n{err}"
            );
            assert_eq!(read_run_events(root).len(), recorded, "{case}");
        }

        let (_, err, ok) = emit(&telling(Some(&ones[0])));
        assert!(ok, "{case}: {err}");
        let told = read_run_events(root).pop().unwrap();
        let over = ones.each_ref().map(that_correction);
        assert_eq!(existed(&told), over[..1], "{case}");
        assert_eq!(told_of_parts(&told, "over"), over[1..], "{case}");
    }
}

/// GIVEN a clone that lacks the commit the owner corrected a file at, by which the main line had renamed it,
/// WHEN the file is asked for there, THEN the correction is of the path he named and of no other, until that
/// clone has the commit and reads what the first does; and WHEN an orchestrator that names itself accepts
/// there for him, THEN the first clone reads that too.
#[test]
fn a_clone_that_lacks_the_commit_reads_a_correction_by_the_path_it_names() {
    const MOVED: &str = "moved.dat";
    let (dir, first) = project_with_rates();
    let root = dir.path();
    let beside = clone_beside(root);
    let other = beside.path().join("ran");
    commits(root, "main", || {
        git_ok_with_identity(root, &["mv", RATES, MOVED]);
    });
    let one = owner_says(root, MOVED, "As the owner has it.");

    let stands = correction(PART_STANDS, "As the owner has it.", &one, &[]);
    let since = changes([0, 1, 0]);
    let whole = [
        stands.clone(),
        beneath(
            "The rates.",
            &first,
            PART_CORRECTED,
            std::slice::from_ref(&since),
        ),
    ]
    .concat();
    let account = account(PART_STANDS, PART_WHOLE, "The rates.", &first, &[approved()]);
    assert_eq!(read(root, MOVED), whole, "where he corrected it");
    assert_eq!(read(&other, MOVED), stands, "without the commit");
    assert_eq!(read(&other, RATES), account, "by the path it has there");

    git_ok_with_identity(&other, &["fetch", "-q", "origin", "main"]);
    git_ok_with_identity(&other, &["merge", "-q", "--ff-only", "origin/main"]);
    assert_eq!(read(&other, MOVED), whole, "once the commit is there");

    let accepts = ["correct", MOVED, "--accept"];
    run_rigger_envs_ok(&other, &accepts, &[("RIGGER_ORCHESTRATOR", "bo")]);
    let accepted = read_run_events(root).pop().unwrap();
    let ended = [decided(PART_ACCEPTED, &accepted)];
    let was = correction(PART_REPLACED, "As the owner has it.", &one, &ended);
    let expected = [counted(account, since), was].concat();
    assert_eq!(read(root, MOVED), expected, "accepted in the other clone");
}

/// `origin/main` of `root`, the main line a run there records where nothing else is chosen, is at `commit`.
fn origin_is_at(root: &Path, commit: &str) {
    git_ok_with_identity(root, &["update-ref", "refs/remotes/origin/main", commit]);
}

/// GIVEN a checkout that renamed a file its main line has by another name still, WHEN the owner corrects it there
/// and the main line then gets that rename, THEN the correction stands as it did, by the path he named and by
/// the one the file had, and is his to accept.
#[test]
fn a_correction_outlives_the_landing_of_the_rename_his_checkout_had() {
    const MOVED: &str = "moved.dat";
    let (dir, first) = project_with_rates();
    let root = dir.path();
    let before = git_out(root, &["rev-parse", "main"]);
    origin_is_at(root, &before);
    let renamed = commits(root, "main", || {
        git_ok_with_identity(root, &["mv", RATES, MOVED]);
    });
    let one = owner_says(root, MOVED, "As the owner has it.");
    let at = |key: &str| data(&one)["account"][key].clone();
    assert_eq!(
        (at("base"), at("commit")),
        (json!("origin/main"), json!(before))
    );
    let reads = |since: &[String]| {
        let stands = correction(PART_STANDS, "As the owner has it.", &one, &[]);
        [stands, beneath("The rates.", &first, PART_CORRECTED, since)].concat()
    };
    let since = changes([0, 1, 0]);
    let stands = reads(std::slice::from_ref(&since));
    assert_eq!(read(root, MOVED), stands, "before it lands");

    origin_is_at(root, &renamed);
    assert_eq!(read(root, MOVED), stands, "once it landed");
    let gone = reads(&[since, PART_GONE.to_string()]);
    assert_eq!(read(root, RATES), gone, "by the path it had");
    let accepted = owner_says(root, MOVED, "--accept");
    assert_eq!(data(&accepted)["supersedes"], json!(id_of(&one)));
}

/// GIVEN a file the main line renamed, WHEN the owner corrects it by the path it had, once he had corrected it
/// before and once no correction stands, or accepts by that path, THEN that is of the file by the name it has
/// now, and both paths read his newest words; so too in a checkout that has not got the rename. But WHERE his
/// checkout holds another file at that path beside the renamed one, THEN he corrects that file.
#[test]
fn a_file_corrected_by_the_path_it_had_has_the_words_by_the_one_it_has() {
    const MOVED: &str = "moved.dat";
    let (dir, first) = project_with_rates();
    let root = dir.path();
    let path_of = |record: &Event| data(record)["account"]["files"][0]["path"].clone();
    let one = owner_says(root, RATES, "One.");
    commits(root, "main", || {
        git_ok_with_identity(root, &["mv", RATES, MOVED]);
    });

    let since = changes([0, 1, 0]);
    let gone = [since.clone(), PART_GONE.to_string()];
    let both_read = |stands: &[String], ended: &[Vec<String>], when: &str| {
        for (path, since) in [(MOVED, &gone[..1]), (RATES, &gone[..])] {
            let beneath = beneath("The rates.", &first, PART_CORRECTED, since);
            let expected = [stands, &beneath, &ended.concat()].concat();
            assert_eq!(read(root, path), expected, "{when}: {path}");
        }
    };
    let two = owner_says(root, RATES, "Two.");
    assert_eq!(path_of(&two), json!(MOVED));
    assert_eq!(data(&two)["supersedes"], json!(id_of(&one)));
    let again = [decided(PART_CORRECTED_AGAIN, &two)];
    let was_one = correction(PART_REPLACED, "One.", &one, &again);
    let stands = correction(PART_STANDS, "Two.", &two, &[]);
    both_read(&stands, std::slice::from_ref(&was_one), "corrected again");

    let accepted = owner_says(root, RATES, "--accept");
    assert_eq!(data(&accepted)["supersedes"], json!(id_of(&two)));
    let ended = [decided(PART_ACCEPTED, &accepted)];
    let ended = [correction(PART_REPLACED, "Two.", &two, &ended), was_one];
    let three = owner_says(root, RATES, "Three.");
    assert_eq!(path_of(&three), json!(MOVED));
    let stands = correction(PART_STANDS, "Three.", &three, &[]);
    both_read(&stands, &ended, "corrected with none standing");

    origin_is_at(root, "main");
    commits(root, "main", || put(root, RATES, "another file\n"));
    let another = owner_says(root, RATES, "Another.");
    assert_eq!(
        path_of(&another),
        json!(RATES),
        "another file there, not landed"
    );
    let beneath_it = beneath("The rates.", &first, PART_CORRECTED, &gone[..1]);
    let keeps = [stands, beneath_it, ended.concat()].concat();
    assert_eq!(read(root, MOVED), keeps, "the renamed one keeps its own");
    origin_is_at(root, "main");
    let of_another = correction(PART_STANDS, "Another.", &another, &[]);
    assert_eq!(read(root, RATES), of_another, "another file there, landed");
}

/// GIVEN a file the owner corrected before its main line renamed it or since, WHEN a checkout holds another file
/// at the path the first had, which that line has not got, THEN that path is there the other file's, of which no
/// correction stands to accept; and once he corrects the other there, each checkout has that by this path, the
/// one that holds no file at it too, while the renamed file keeps his words, whatever becomes of the other.
#[test]
fn another_file_where_a_corrected_one_was_has_none_of_its_words() {
    const MOVED: &str = "moved.dat";
    // (the path the renamed file was corrected by, whether the other one is in the main checkout)
    for (by, is_in_main) in [(MOVED, true), (RATES, true), (MOVED, false)] {
        let case = format!("corrected as {by}, the other in the main checkout: {is_in_main}");
        let (dir, first) = project_with_rates_on("origin/main");
        let root = dir.path();
        let before = (by == RATES).then(|| owner_says(root, by, "Of the renamed."));
        let renamed = commits(root, "main", || {
            git_ok_with_identity(root, &["mv", RATES, MOVED]);
        });
        origin_is_at(root, &renamed);
        let one = before.unwrap_or_else(|| owner_says(root, by, "Of the renamed."));
        let beside = tempfile::tempdir().unwrap();
        let linked = linked_worktree(root, beside.path().join("linked"));
        let (with, without) = match is_in_main {
            true => (root, &*linked),
            false => (&*linked, root),
        };
        put(with, RATES, "another file\n");
        git_ok_with_identity(with, &["commit", "-q", "-m", "work"]);

        let since = changes([0, 1, 0]);
        let gone = [since.clone(), PART_GONE.to_string()];
        let beside_his = |since: &[String]| beneath("The rates.", &first, PART_CORRECTED, since);
        let of_renamed = correction(PART_STANDS, "Of the renamed.", &one, &[]);
        let keeps = |when: &str| {
            let expected = [&of_renamed[..], &beside_his(&gone[..1])].concat();
            for tree in [with, without] {
                assert_eq!(read(tree, MOVED), expected, "{case}: {when}");
            }
        };
        let account = account(PART_STANDS, PART_WHOLE, "The rates.", &first, &[approved()]);
        let account = [counted(account, since), gone[1..].to_vec()].concat();
        assert_eq!(read(with, RATES), account, "{case}: another file there");
        let expected = [&of_renamed[..], &beside_his(&gone)].concat();
        assert_eq!(read(without, RATES), expected, "{case}: none there");
        keeps("once another is where it was");

        let recorded = read_run_events(root);
        let (_, err, ok) = run_rigger(with, &["correct", RATES, "--accept"]);
        assert!(!ok, "{case}: no correction of the other stands");
        assert_eq!(read_run_events(root), recorded, "{case}: {err}");

        let says = |words: &str| {
            run_rigger_ok(with, &["correct", RATES, words]);
            read_run_events(root).pop().unwrap()
        };
        let another = says("Of the other.");
        let of_it = &data(&another)["account"]["files"][0]["path"];
        assert_eq!(of_it, &json!(RATES), "{case}");
        assert_eq!(data(&another).get("supersedes"), None, "{case}");
        let of_another = correction(PART_STANDS, "Of the other.", &another, &[]);
        let expected = [&of_another[..], &beside_his(&gone)].concat();
        for tree in [with, without] {
            assert_eq!(read(tree, RATES), expected, "{case}: the other corrected");
        }
        keeps("once the other is corrected");

        origin_is_at(root, &git_out(with, &["rev-parse", "HEAD"]));
        for tree in [with, without] {
            assert_eq!(read(tree, RATES), of_another, "{case}: the other landed");
        }
        keeps("once the other landed");
        let accepted = says("--accept");
        assert_eq!(
            data(&accepted)["supersedes"],
            json!(id_of(&another)),
            "{case}"
        );
        keeps("once the account of the other is accepted");
    }
}

/// GIVEN a checkout that has not got the rename its main line gave a file, WHEN the owner corrects the file there
/// by the path that checkout has it at, THEN the file has his words by its new name, there and on the main line.
#[test]
fn a_file_corrected_in_a_checkout_behind_its_main_line_has_the_words_by_its_new_name() {
    const MOVED: &str = "moved.dat";
    let (dir, first) = project_with_rates_on("origin/main");
    let root = dir.path();
    let renamed = commits(root, "theirs", || {
        git_ok_with_identity(root, &["mv", RATES, MOVED]);
    });
    origin_is_at(root, &renamed);

    let one = owner_says(root, RATES, "From behind.");
    assert_eq!(data(&one)["account"]["files"][0]["path"], json!(MOVED));
    let stands = correction(PART_STANDS, "From behind.", &one, &[]);
    let since = changes([0, 1, 0]);
    let beneath = beneath("The rates.", &first, PART_CORRECTED, &[since]);
    let expected = [stands, beneath].concat();
    assert_eq!(read(root, MOVED), expected, "before he has the rename");
    git_ok_with_identity(root, &["merge", "-q", "--ff-only", "origin/main"]);
    assert_eq!(read(root, MOVED), expected, "once he has it");
}

/// GIVEN a correction a person recorded by `rigger emit`, which says neither which account existed nor where
/// the main line was, WHEN its file is asked for, THEN it has his words, by the path he named alone once the
/// main line renamed the file; and WHEN he records so one of two files, THEN it is refused.
#[test]
fn a_correction_recorded_by_hand_is_of_the_path_it_names() {
    const MOVED: &str = "moved.dat";
    let (dir, _) = project_on_main();
    let root = dir.path();
    commits(root, "main", || put(root, RATES, &rates(&[])));
    let by_hand = |files: Value| {
        let account = json!({"of": "correction", "files": files});
        let data = json!({"id": "by-hand", "summary": "s", "account": account}).to_string();
        run_rigger(root, &["emit", TYPE_DECISION_MADE, &data])
    };
    let entry = |path: &str| json!({"path": path, "account": "By hand."});

    let (_, err, ok) = by_hand(json!([entry(RATES), entry(MOVED)]));
    let refusal = fill(
        ACCOUNT_REFUSED_CORRECTION,
        &[("id", "by-hand"), ("why", "")],
    );
    assert!(!ok && err.contains(&refusal), "{err}");
    assert_eq!(read_run_events(root), [], "nothing is recorded");

    let (_, err, ok) = by_hand(json!([entry(RATES)]));
    assert!(ok, "{err}");
    let [one] = &read_run_events(root)[..] else {
        panic!("one is recorded");
    };
    let stands = correction(PART_STANDS, "By hand.", one, &[]);
    assert_eq!(read(root, RATES), stands);
    commits(root, "main", || {
        git_ok_with_identity(root, &["mv", RATES, MOVED]);
    });
    assert_eq!(read(root, RATES), stands, "by the path it names");
    assert_eq!(read(root, MOVED), none_recorded(&[]), "by its new path");
}

/// GIVEN two groups the owner corrected, WHEN the code moves so that one has another number and the other
/// splits with no part that is mostly it, THEN the first is corrected again and accepted by its new number,
/// each of his decisions ending the one that stood; and each half of the other lists what he said by the id of
/// its record, by which that is read.
#[test]
fn a_corrected_group_is_corrected_again_by_its_new_number_and_listed_once_it_split() {
    let dir = project_of_parts();
    let root = dir.path();
    let mail = group_of(root, "src/mail.rs");
    let one = owner_says(root, &mail, "What we post.");
    let split = owner_says(root, &group_of(root, "src/rates.rs"), "What we {part}.");
    let recorded = |record: &Event, member: &str, members: Vec<String>, words: &str| {
        let of_it = json!([{
            "of": "group", "member": member, "members": members, "account": words, "over": "none",
        }]);
        assert_eq!(data(record)["account"]["parts"], of_it);
        let slots = [("part", &*part_with("group", member)), ("words", words)];
        let summary = fill(CORRECTION_SUMMARY, &slots);
        assert_eq!(data(record)["summary"], json!(summary));
    };
    let of_mail = ["", "::letter", "::post", "::stamp"].map(|at| format!("src/mail.rs{at}"));
    recorded(&one, "src/mail.rs", of_mail.to_vec(), "What we post.");
    recorded(
        &split,
        "src/rates.rs",
        members_of_rates(),
        "What we {part}.",
    );

    let now = [
        calling_each_other(&[("src/adder.rs", &["add", "sum", "total"])]),
        calling_each_other(&[("src/rates.rs", &OF_RATES)]),
        calling_each_other(&[("src/table.rs", &OF_TABLE)]),
    ];
    holds(root, &now.concat(), &[]);
    let now = group_of(root, "src/mail.rs");
    assert_ne!(now, mail, "premise: the group has another number");

    let two = owner_says(root, &now, "What we send.");
    assert_eq!(data(&two)["supersedes"], json!(id_of(&one)));
    let again = [decided(PART_CORRECTED_AGAIN, &two)];
    let was_one = correction(PART_REPLACED, "What we post.", &one, &again);
    let stands = correction(PART_STANDS, "What we send.", &two, &[fits([4, 4, 0])]);
    assert_eq!(read(root, &now), [stands, was_one.clone()].concat());
    let accepted = owner_says(root, &now, "--accept");
    assert_eq!(data(&accepted)["supersedes"], json!(id_of(&two)));
    let ended = [decided(PART_ACCEPTED, &accepted)];
    let was_two = correction(PART_REPLACED, "What we send.", &two, &ended);
    assert_eq!(read(root, &now), none_recorded(&[was_two, was_one]));

    let slots = [
        ("account", PART_EARLIER_CORRECTION),
        ("part", &*part_with("group", "src/rates.rs")),
        ("here", "5"),
        ("written", "10"),
        ("address", &id_of(&split)),
    ];
    let listed = none_recorded(&[vec![fill(PART_BEFORE, &slots)]]);
    for file in ["src/rates.rs", "src/table.rs"] {
        assert_eq!(read(root, &group_of(root, file)), listed, "{file}");
    }
    let shown = run_rigger_ok(root, &["graph", "--show", &id_of(&split)]);
    let summary = data(&split)["summary"].as_str().unwrap().to_string();
    assert!(shown.contains(&summary), "{shown}");
}

/// GIVEN a corrected file, WHEN `rigger correct` is given what is neither one part with one quoted argument of
/// words nor one with `--accept`, or a definition, which has no purpose of its own on record, THEN it fails,
/// prints no account and records nothing, so a mistyped flag is never taken as the owner's words.
#[test]
fn what_is_no_one_act_of_the_owners_records_nothing() {
    let dir = project_of_parts();
    let root = dir.path();
    const PART: &str = "src/rates.rs";
    owner_says(root, PART, "As the owner has it.");
    let (stands, before) = (read(root, PART), read_run_events(root).len());
    let cases: [&[&str]; 7] = [
        &[],
        &[PART],
        &[PART, "--acept"],
        &["--accept", PART],
        &[PART, "two", "words"],
        &[PART, "words", "--accept"],
        &["src/rates.rs::rate", "What one function is for."],
    ];
    for args in cases {
        let (out, err, ok) = run_rigger(root, &[&["correct"], args].concat());
        assert!(!ok && !err.is_empty(), "{args:?}: {out}{err}");
        assert_eq!(out, "", "{args:?}");
        assert_eq!(read_run_events(root).len(), before, "{args:?}");
    }
    assert_eq!(read(root, PART), stands);
}
