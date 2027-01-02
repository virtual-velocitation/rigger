//! WHAT A GROUP OF THE CODE, A CONCEPT OR THE SYSTEM IS FOR (spec 221), by the same rules of landing, review
//! and replacement as what a file is for ([`super`]), over what the writers of any run told of such a part
//! ([`PartAnswer`]). The graph numbers its groups and concepts anew as the code moves, so an account is of
//! the one that is mostly what it was written for: at least four fifths of its members that still exist are
//! in it, and they are at least four fifths of its own ([`are_mostly`]). Nothing is kept in the graph for
//! that: each read compares the members recorded with the account, by the names their files were given since
//! the tree its piece left ([`PartAccounts::names`]), with those the graph holds now ([`Parts`]). A part of
//! no account lists those that had a member of it, each read by its address ([`show`], which reads what a
//! file is for too). By the same rule it answers what is recorded with an account of a part as it is emitted
//! ([`recorded`]) and what the writer of a piece and its reviewers are given ([`PartAccounts::known`]), both
//! by the groups and the concepts of that writer's own tree, what its work added and deleted included
//! ([`Tree`]), since the graph's are of the commit it was last brought to. The owner's correction of a part is
//! that part's by the same rule on members, and is what exists of it for a writer as one of a file is
//! ([`PartAccounts::exists`]); whether an id ever was one is told by the same rule ([`was_corrected_by`]); and
//! what he does to it, or to a file's, is made here as the command records it ([`owner_says`], spec 249). So is
//! what an agent that writes no account is given of them as it starts from a file, those of that file among them
//! ([`corrected_for`]). Git is the caller's to ask ([`MainLine`]), and the graph the caller's to open.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::iter;

use serde_json::Value;

use super::count::FileLine;
use super::{
    after, ask_after, corrections, ended_by, existing, pairs, renamed_by, renamed_to, which_stands,
    Accounts, After, Ending, FileAccount, MainLine, OnLine, OnRecord, Place, Renames, Run, Said,
};
use super::{is_a_main_line, Standing, StandingCorrection, Touched, Writer};
use crate::code_facts::Half;
use crate::code_view::{Cluster, CodeView, Group, Groupings, Head};
use crate::contextgraph::query::{entity_id, file_named, referenced_id, sans_anchor, split_id};
use crate::eventstore::{Error, Event, EventStore};
use crate::groupings::ProductionGroupings;
use crate::prompt_surface::{
    fill, ACCOUNT_REFUSED_IN_NONE, ACCOUNT_REFUSED_IN_SEVERAL, ACCOUNT_REFUSED_PART,
    ACCOUNT_REFUSED_TWICE, PART_BEFORE, PART_BEFORE_UNREAD, PART_CALLED, PART_EARLIER,
    PART_EARLIER_CORRECTION, PART_FILES, PART_FILES_UNTOLD, PART_MEMBERS, PART_NAMED, PART_PENDING,
    PART_STANDS, PART_SYSTEM, PART_UNORDERED, PART_WRITTEN_FOR, PART_WRITTEN_FOR_UNREAD,
};
use crate::run::accounts::{
    accepting, correcting, parts_of, refused_at, Answer, Corrected, Correction, HandedBack,
    PartAnswer, PartKind, Says, Whose,
};
use crate::run::live::said_run;
use crate::run::{current_run_base_tip, read_decisions};

/// What a reader asks for the system by.
const THE_SYSTEM: &str = ".";

/// What the address of an account of a part begins with. Its run, its piece and its place among the parts
/// that piece told of, the first being 1, follow, a slash between each two.
const ADDRESS: &str = "account:";

/// What the parts are that a tree has many of, in the order they are told in.
const NUMBERED: [PartKind; 2] = [PartKind::Group, PartKind::Concept];

/// The tree of a writer or a reviewer, as the head it reads describes it.
pub struct Tree<'h> {
    view: &'h dyn CodeView,
    /// Its groups and concepts, where it differs from the commit whose own the head holds.
    own: Option<Groupings>,
}

impl<'h> Tree<'h> {
    /// The tree a reader of `head` is in; none where the head does not describe it.
    pub fn of(head: &'h Head) -> Option<Self> {
        (!head.compared.withholds_code()).then(|| Tree::of_view(&*head.view))
    }

    fn of_view(view: &'h dyn CodeView) -> Self {
        let own = view.stamped().map(|_| ProductionGroupings.group(view));
        Tree { view, own }
    }

    /// THE PARTS OF THE TREE ITSELF, what its work added, changed and deleted included.
    pub fn parts(&self) -> Parts<'_> {
        match &self.own {
            Some(own) => Parts::grouped(self.view, own),
            None => Parts::of(self.view),
        }
    }
}

/// The groups and the concepts of one tree, and what that tree holds.
pub struct Parts<'v> {
    view: &'v dyn CodeView,
    groupings: &'v Groupings,
    files: HashSet<&'v str>,
    /// Each node that is in a group, and each that is in a concept, with that.
    grouped: HashMap<&'v str, &'v Cluster>,
    conceived: HashMap<&'v str, &'v Cluster>,
    /// The ids of the concepts that cite each file, or a line of it, once asked for.
    cited: OnceCell<HashMap<String, HashSet<&'v str>>>,
}

/// A part of the project.
#[derive(Clone, Copy)]
pub struct Part<'v> {
    pub of: PartKind,
    /// The group or the concept it is, none for the system.
    pub cluster: Option<&'v Cluster>,
}

impl Part<'_> {
    const SYSTEM: Self = Part {
        of: PartKind::System,
        cluster: None,
    };

    /// How it is called to a reader, who can ask for it by the id the graph gives it.
    pub fn named(&self) -> String {
        let Some(Cluster { id, label, .. }) = self.cluster else {
            return PART_SYSTEM.to_string();
        };
        let slots = [("of", self.of.word()), ("id", id), ("name", label)];
        fill(PART_NAMED, &slots)
    }

    /// How it is called where it is of a tree the graph is not of, which has no id for it.
    fn called(&self) -> String {
        let name = self.cluster.map_or("", |cluster| &cluster.label);
        fill(PART_CALLED, &[("of", self.of.word()), ("name", name)])
    }
}

impl<'v> Parts<'v> {
    /// Those the graph of `view` has, each by the id a reader can ask for it by, and what the commit they are
    /// of holds, whatever a worktree changes.
    pub fn of(view: &'v dyn CodeView) -> Self {
        let view = view.stamped().unwrap_or(view);
        Parts::grouped(view, view.groupings())
    }

    /// Those of the tree `view` shows, which are `groupings`.
    fn grouped(view: &'v dyn CodeView, groupings: &'v Groupings) -> Self {
        let of_each = |clusters: &'v [Cluster]| {
            let members = |of: &'v Cluster| of.members.iter().map(move |id| (&**id, of));
            clusters.iter().flat_map(members).collect()
        };
        Parts {
            view,
            groupings,
            files: view.files().map(|file| file.path).collect(),
            grouped: of_each(&groupings.communities),
            conceived: of_each(&groupings.concepts),
            cited: OnceCell::new(),
        }
    }

    /// The groups, or the concepts, in the order they are numbered; the system is neither.
    fn each(&self, of: PartKind) -> &'v [Cluster] {
        match of {
            PartKind::Group => &self.groupings.communities,
            PartKind::Concept => &self.groupings.concepts,
            PartKind::System => &[],
        }
    }

    /// The group or the concept whose id is `id`.
    fn part(&self, id: &str) -> Option<Part<'v>> {
        NUMBERED.into_iter().find_map(|of| {
            let cluster = self.each(of).iter().find(|cluster| cluster.id == id)?;
            Some(Part {
                of,
                cluster: Some(cluster),
            })
        })
    }

    /// The group, or the concept, that holds the node `id`, with that node's id.
    fn holder(&self, of: PartKind, id: &str) -> Option<(&'v str, &'v Cluster)> {
        let held = match of {
            PartKind::Group => &self.grouped,
            PartKind::Concept => &self.conceived,
            PartKind::System => return None,
        };
        held.get_key_value(id).map(|(id, cluster)| (*id, *cluster))
    }

    /// THE PARTS `ids` ARE IN, each once, the groups before the concepts ([`Parts::with`]).
    pub fn around(&self, ids: &[&str]) -> Vec<Part<'v>> {
        let parts = |of| self.with(of, ids);
        NUMBERED.into_iter().flat_map(parts).collect()
    }

    /// The parts that are `of` in which one of `ids` is, in the order they are numbered: the one that
    /// holds it, or, of a file of code, every concept that cites it or a line of it.
    fn with(&self, of: PartKind, ids: &[&str]) -> Vec<Part<'v>> {
        let is_code = |id: &str| {
            let facts = self.view.intent_facts(id);
            facts.is_some_and(|facts| facts.half == Half::Code)
        };
        let mut found: HashSet<&str> = HashSet::new();
        for id in ids {
            if of == PartKind::Concept && is_code(id) {
                let cited = self.cited.get_or_init(|| self.cited());
                found.extend(cited.get(*id).into_iter().flatten());
            } else {
                found.extend(self.holder(of, id).map(|(_, cluster)| &*cluster.id));
            }
        }
        let clusters = self.each(of).iter();
        let found = clusters.filter(|cluster| found.contains(&*cluster.id));
        found
            .map(|cluster| Part {
                of,
                cluster: Some(cluster),
            })
            .collect()
    }

    /// For each file that a document or a comment of a concept cites, or a line of it, the ids of those
    /// concepts. What the graph took into no concept, as a test, is cited by none.
    fn cited(&self) -> HashMap<String, HashSet<&'v str>> {
        let mut cited: HashMap<String, HashSet<&str>> = HashMap::new();
        for file in self.view.files().filter(|file| file.intent) {
            let Some(facts) = self.view.intent_facts(file.path) else {
                continue;
            };
            let links = facts.doc_links.iter();
            for link in links.filter(|link| self.conceived.contains_key(&*link.to)) {
                if let Some(by) = self.conceived.get(&*link.from) {
                    let of = cited.entry(referenced_id(&link.to).to_string());
                    of.or_default().insert(&by.id);
                }
            }
        }
        cited
    }

    /// The part the account `told` is of: the one its member is in; or why it is of none.
    fn named(&self, told: &PartAnswer) -> Result<Part<'v>, String> {
        match &self.with(told.of, &[&told.member])[..] {
            [part] => Ok(*part),
            [] => {
                let slots = [("member", &*told.member), ("of", told.of.word())];
                Err(fill(ACCOUNT_REFUSED_IN_NONE, &slots))
            }
            several => {
                let several = several.iter().filter_map(|part| part.cluster);
                let several: Vec<&str> = several.map(|cluster| &*cluster.label).collect();
                let slots = [("member", &*told.member), ("parts", &several.join(", "))];
                Err(fill(ACCOUNT_REFUSED_IN_SEVERAL, &slots))
            }
        }
    }

    /// The file the node `id` is, or is in, of those the tree holds.
    fn file_of(&self, id: &str) -> Option<&'v str> {
        let whole = referenced_id(split_id(id).0);
        let named = [whole, sans_anchor(whole)].into_iter();
        { named }.find_map(|file| self.files.get(file).copied())
    }

    /// THE PARTS THE FILES `paths` OF `writer`'s TREE ARE IN ([`Parts::with`]), each once, the groups before the
    /// concepts, by any name they had in that tree; and, of a file this one does not hold, those that hold
    /// what else one of `accounts`, or a correction of the owner's, was written for with it.
    fn of_files(&self, accounts: &Accounts, writer: &Writer, paths: &[&str]) -> Vec<Part<'v>> {
        let (mut ids, mut gone) = (Vec::new(), HashSet::new());
        for path in paths {
            let names = writer.names(path);
            if !names.iter().any(|name| self.file_of(name).is_some()) {
                gone.extend(names.iter().filter_map(|name| file_in(name)));
            }
            ids.extend(names);
        }
        let handed_back = accounts.runs.iter().flat_map(|run| &run.handed_back);
        let told = handed_back.flat_map(|of| &of.parts);
        let corrected = accounts.corrected_parts().map(|(_, told)| told);
        let told: Vec<&PartAnswer> = told.chain(corrected).collect();
        let parts = |of: PartKind| {
            let told = told.iter().filter(|told| told.of == of);
            let members = told.filter_map(|told| told.members.as_deref());
            let is_gone = |id: &String| file_in(id).is_some_and(|file| gone.contains(file));
            let with = members.filter(|members| members.iter().any(is_gone));
            let with = with.flatten().map(String::as_str);
            self.with(of, &ids.iter().copied().chain(with).collect::<Vec<_>>())
        };
        NUMBERED.into_iter().flat_map(parts).collect()
    }

    /// The files in `part`.
    fn files_in(&self, part: Part) -> HashSet<&'v str> {
        match part.cluster {
            Some(cluster) => {
                let files = cluster.members.iter().filter_map(|id| self.file_of(id));
                files.collect()
            }
            None => self.files.clone(),
        }
    }

    /// How many of `members`, each by the names it has had, the tree holds by one of them.
    fn held(&self, members: &[Vec<Cow<str>>]) -> usize {
        let mut ids: HashMap<&str, HashSet<String>> = HashMap::new();
        let mut is_held = |id: &Cow<str>| {
            let file = self.file_of(id);
            file.is_some_and(|file| {
                let ids = ids.entry(file).or_insert_with(|| self.ids_in(file));
                ids.contains(&**id)
            })
        };
        let held = members
            .iter()
            .filter(|names| names.iter().any(&mut is_held));
        held.count()
    }

    /// The ids of the file `file` and of each definition, document and comment in it.
    fn ids_in(&self, file: &str) -> HashSet<String> {
        let facts = self.view.file(file);
        let inside = facts.iter().flat_map(|facts| {
            let defs = facts.defs.iter().map(|def| entity_id(file, &def.local));
            defs.chain(facts.doc_concepts.iter().map(|told| told.id.clone()))
        });
        iter::once(file.to_string()).chain(inside).collect()
    }
}

/// The file the node `id` is, or is in, whether any tree holds that or not.
fn file_in(id: &str) -> Option<&str> {
    file_named(referenced_id(id))
}

/// What one step renamed: each file's path before it, and after.
type Step<'s> = Vec<(&'s str, &'s str)>;

/// The names the node `id` has had as `steps`, one after another, renamed its file, the first being `id`.
fn names_by<'n>(id: &'n str, steps: &[Step]) -> Vec<Cow<'n, str>> {
    let mut names = vec![Cow::Borrowed(id)];
    for step in steps {
        let last = names.last().map_or(id, |name| &**name);
        let renamed = step.iter().find_map(|(was, now)| {
            let rest = last.strip_prefix(was)?;
            let is_of_it = rest.is_empty() || rest.starts_with([':', '#']);
            is_of_it.then(|| format!("{now}{rest}"))
        });
        names.extend(renamed.map(Cow::Owned));
    }
    names
}

/// Whether `some` of `all` are mostly those: at least four fifths.
fn are_mostly(some: usize, all: usize) -> bool {
    some * 5 >= all * 4
}

/// What every run on the log that told what a part of the project is for says of such parts, and the owner.
pub struct PartAccounts<'l> {
    accounts: Accounts<'l>,
    /// What came onto the main lines since those runs began and he recorded his corrections.
    since: Vec<After>,
}

impl Accounts<'_> {
    /// Which of `own`, the corrections of one part, stands, and those that ended ([`which_stands`]), each replaced by
    /// the first of `said` on the main line that was written over it, whichever part that fits by now.
    fn which_by<'r>(
        &self,
        own: &[&'r OnRecord],
        said: &[&Said],
    ) -> (Option<&'r OnRecord>, Vec<(Correction, Ending)>) {
        which_stands(own, |one| {
            let over_it = said.iter().filter(|said| said.is_over(&one.correction));
            self.first(over_it.copied())
        })
    }

    /// The owner's corrections of parts, in the order of the log, each with what it says.
    fn corrected_parts(&self) -> impl Iterator<Item = (&OnRecord, &PartAnswer)> {
        (self.corrections.iter()).filter_map(|one| match &one.correction.of {
            Corrected::Part(told) => Some((one, told)),
            Corrected::File(_) => None,
        })
    }
}

/// What is on record of one part.
struct OfPart<'a> {
    /// What the pieces that told of it say, and how each of these fits it.
    own: Vec<Said<'a>>,
    shares: Vec<Option<Share>>,
    /// The owner's correction of it that stands, with how that fits it, and those that ended.
    corrected: Option<(&'a OnRecord, Option<Share>)>,
    ended: Vec<(Correction, Ending)>,
    /// Those of parts that were, as each is listed, the newest told first.
    before: Vec<String>,
}

impl OfPart<'_> {
    /// How the account that is `whose` fits it.
    fn share_of(&self, whose: &Whose) -> Option<Share> {
        let at = self.own.iter().position(|said| said.whose() == *whose);
        at.and_then(|at| self.shares[at])
    }
}

/// What one piece tells of one part, `nth` of those it told of, the first being 1.
struct Entry<'a> {
    said: Said<'a>,
    told: &'a PartAnswer,
    nth: usize,
}

/// What exists of one part for a writer ([`PartAccounts::known`]).
struct Exists {
    of: PartKind,
    /// The name of the part.
    called: String,
    standing: Standing,
    /// How the account that stands, or the owner's correction, fits it.
    share: Option<Share>,
}

impl Exists {
    fn lines(&self) -> Vec<String> {
        let lines = self.standing.lines().into_iter();
        lines.chain(self.share.map(Share::line)).collect()
    }
}

/// What an account of a part is to a part there is now.
enum Fit {
    /// Its own, of whose members so many are there, the system having none.
    Own(Option<Share>),
    /// One of a part that was, of whose members it has some.
    Before(Share),
    /// One whose members could not be read, and that names a member of it.
    Unread,
    Apart,
}

/// How many members an account was written for, how many of them are in a part now, and how many others
/// are.
#[derive(Clone, Copy)]
struct Share {
    written: usize,
    here: usize,
    others: usize,
}

impl Share {
    fn line(self) -> String {
        let slots = [
            ("written", &*self.written.to_string()),
            ("here", &self.here.to_string()),
            ("others", &self.others.to_string()),
        ];
        fill(PART_MEMBERS, &slots)
    }
}

/// What `steps` to a writer's tree renamed, one after another.
fn in_tree(steps: &[Renames]) -> Vec<Step<'_>> {
    let steps = steps.iter().rev();
    steps.map(|step| pairs(&step.files).collect()).collect()
}

/// What a reader asks for.
pub enum Asked<'v, 'a> {
    /// What a part of the project is for.
    Part(Part<'v>),
    /// The one account of a part at an address, less [`ADDRESS`].
    At(&'a str),
    /// What the file at a path is for.
    File(&'a str),
}

impl<'v, 'a> Asked<'v, 'a> {
    /// What `text` asks for that is no file: the system by `.`, a group or a concept of `graph` by its id, or
    /// an account by its address; none where it is none of these. `graph` is none where it cannot be read.
    pub fn of(graph: Option<&Parts<'v>>, text: &'a str) -> Option<Self> {
        if text == THE_SYSTEM {
            return Some(Asked::Part(Part::SYSTEM));
        }
        let at = text.strip_prefix(ADDRESS).map(Asked::At);
        at.or_else(|| graph?.part(text).map(Asked::Part))
    }
}

/// WHAT A PERSON OR AN AGENT IS TOLD WHERE THEY ASK FOR `asked`, line by line; none for an address no account
/// has, and for a file nothing was told of ([`Accounts::show`]). `graph` is none where that cannot be read.
/// Of a part the decisions of the whole log are read, and only where one of them tells of a part the rest of
/// the records from the first run that did.
pub fn show(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn FileLine,
    graph: Option<&Parts>,
    asked: &Asked,
) -> Result<Option<Vec<String>>, Error> {
    let accounts = || PartAccounts::read(store, stream, line);
    Ok(match asked {
        Asked::File(path) => Accounts::show(store, stream, line, path)?.map(|told| told.lines()),
        Asked::At(address) => accounts()?.and_then(|accounts| accounts.at(address)),
        Asked::Part(part) => Some(match accounts()? {
            Some(accounts) => accounts.of(graph, *part),
            None => Standing::NotRecorded.lines(),
        }),
    })
}

/// What the owner does to what a file or a part of the project is for (spec 249).
#[derive(Clone, Copy)]
pub enum Act<'a> {
    /// He says what it is for, with the main line `base` at `commit`, where that is known.
    Corrects {
        words: &'a str,
        base: &'a str,
        commit: Option<&'a str>,
    },
    /// He accepts the account beside his correction.
    Accepts,
}

/// WHAT THE DECISION `id` HOLDS by which the owner does `act` to `asked`, with what rigger records of it: the
/// account that stood on the main line, the members a group or a concept has in `graph`, by one of which that
/// is known, and his correction that this ends, if one stands; a file he corrects by a path the main line renamed
/// it away from, by the name it has there now ([`renamed_to`]). None where he accepts and none does, and for an
/// account by its address, which is no part.
pub fn owner_says(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    graph: Option<&Parts>,
    asked: &Asked,
    act: Act,
    id: &str,
) -> Result<Option<Value>, Error> {
    let renamed = match (asked, act) {
        (Asked::File(path), Act::Corrects { base, .. }) => {
            renamed_to(store, stream, line, base, path)?
        }
        _ => None,
    };
    let renamed = renamed.as_deref().map(Asked::File);
    let asked = renamed.as_ref().unwrap_or(asked);
    let told = match asked {
        Asked::File(path) => Accounts::read(store, stream, line, &[path])?.map(|of| of.of(path)),
        Asked::Part(part) => {
            let accounts = PartAccounts::read(store, stream, line)?;
            accounts.map(|of| of.told(&of.on_record(graph, *part, None)))
        }
        Asked::At(_) => return Ok(None),
    };
    let FileAccount {
        correction,
        standing,
        ..
    } = told.unwrap_or_default();
    let correction = correction.map(|stands| stands.correction);
    let (words, at) = match act {
        Act::Accepts => return Ok(correction.map(|correction| accepting(id, &correction))),
        Act::Corrects {
            words,
            base,
            commit,
        } => (words.to_string(), (base, commit)),
    };
    let (says, over) = (Says::Account(words), standing.existed());
    let of = match asked {
        Asked::Part(Part { of, cluster }) => {
            let members = cluster.map(|cluster| cluster.members.clone());
            // A file several concepts cite is no name of one.
            let is_its_alone = |id: &&String| {
                graph.is_some_and(|graph| graph.with(*of, &[id.as_str()]).len() == 1)
            };
            let all = members.iter().flatten();
            let member = all.clone().find(is_its_alone).or(all.clone().next());
            Corrected::Part(PartAnswer {
                of: *of,
                member: member.cloned().unwrap_or_default(),
                says,
                over,
                correction: None,
                members,
            })
        }
        Asked::File(path) | Asked::At(path) => Corrected::File(Answer {
            path: path.to_string(),
            says,
            over,
            correction: None,
        }),
    };
    let before = correction.as_ref().map(|correction| &*correction.id);
    Ok(Some(correcting(id, &of, at, before)))
}

/// The members a part has for the writer of an account of it, and what exists of it for that writer.
pub type Recorded = (Option<Vec<String>>, Standing);

/// WHAT RIGGER RECORDS WITH EACH OF `told`, what `writer` says parts of the project are for: the members the
/// part has among `parts`, those of its tree as that stands ([`Tree::parts`]), what its work added included,
/// none of the system, and what exists of it for that writer, an account or the owner's correction, by the rules
/// of what does of a file ([`super::existing`]), of which [`Standing::existed`] is recorded. Where the graph cannot
/// be read, `parts` being none, the members of a group or a concept are none, and what exists can be told only
/// where nothing is on record of any part of that kind. One that names no one part, or the part of another
/// before it, is refused, in the words answered.
pub fn recorded(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    writer: &Writer,
    parts: Option<&Parts>,
    told: &[PartAnswer],
) -> Result<Result<Vec<Recorded>, String>, Error> {
    let accounts = PartAccounts::read(store, stream, line)?;
    let mut named: Vec<&str> = Vec::new();
    let mut each = Vec::new();
    for (at, one) in told.iter().enumerate() {
        let part = match parts {
            _ if one.of == PartKind::System => Ok(Some(Part::SYSTEM)),
            Some(parts) => parts.named(one).map(Some),
            None => Ok(None),
        };
        let part = match part {
            Ok(part) => part,
            Err(why) => return Ok(Err(refused_at(ACCOUNT_REFUSED_PART, at, &why))),
        };
        let cluster = part.and_then(|part| part.cluster);
        if let Some(Cluster { id, .. }) = cluster {
            if named.contains(&&**id) {
                let twice = refused_at(ACCOUNT_REFUSED_PART, at, ACCOUNT_REFUSED_TWICE);
                return Ok(Err(twice));
            }
            named.push(id);
        }
        let exists = match (&accounts, part) {
            (None, _) => Standing::NotRecorded,
            (Some(accounts), Some(part)) => accounts.exists(parts, part, writer).0,
            (Some(accounts), None) if !accounts.tell_of(one.of) => Standing::NotRecorded,
            (Some(_), None) => Standing::CannotTell(Vec::new()),
        };
        each.push((cluster.map(|cluster| cluster.members.clone()), exists));
    }
    Ok(Ok(each))
}

/// THE OWNER'S CORRECTIONS THAT EXIST FOR THE RUN whose records are `run`, as for a writer of it in the tree `line`
/// shows: those of the files `paths` ([`super::existing`]), then of the system and of the groups and concepts those
/// are in ([`PartAccounts::known`]), each by its name and line by line. Git is asked, and the graph opened by `head`,
/// only where he corrected any.
pub fn corrected_for(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    run: &[Event],
    head: impl FnOnce() -> Option<Head>,
    paths: &[&str],
) -> Result<Vec<(String, Vec<String>)>, Error> {
    let corrected = corrections(&read_decisions(store, stream)?);
    if corrected.is_empty() {
        return Ok(Vec::new());
    }
    let is_of_a_file = |one: &OnRecord| matches!(one.correction.of, Corrected::File(_));
    let is_his = |standing: &Standing| matches!(standing, Standing::Corrected(_));
    let writer = Writer::of(line, run);
    let mut told = Vec::new();
    if corrected.iter().any(is_of_a_file) {
        let files = existing(store, stream, line, &writer, paths)?;
        let files = paths.iter().zip(files).filter(|(_, of)| is_his(of));
        told.extend(files.map(|(path, of)| (path.to_string(), of.lines())));
    }
    if !corrected.iter().all(is_of_a_file) {
        let head = head();
        let tree = head.as_ref().and_then(Tree::of);
        if let Some(accounts) = PartAccounts::read(store, stream, line)? {
            let parts = accounts.exist(tree.as_ref(), &writer, paths).into_iter();
            let parts = parts.filter(|of| is_his(&of.standing));
            told.extend(parts.map(|of| (of.called.clone(), of.lines())));
        }
    }
    Ok(told)
}

impl Corrected {
    /// The files it is of: its own, or those its group or concept had a member in as it was recorded; none of the
    /// system.
    pub fn files(&self) -> Vec<String> {
        match self {
            Corrected::File(Answer { path, .. }) => vec![path.clone()],
            Corrected::Part(PartAnswer { members, .. }) => {
                let files = members.iter().flatten().filter_map(|id| file_in(id));
                let files: BTreeSet<&str> = files.collect();
                files.into_iter().map(str::to_string).collect()
            }
        }
    }
}

/// WHAT ENDED EACH OF THE OWNER'S CORRECTIONS OF PARTS among `decisions`, those of the whole log, as
/// [`super::endings`] has it, `over` being the runs that recorded an account over one of them, whether or not he ended
/// that since. Two are of one part where both are of the system, or each has mostly the members of the other and they
/// were made together ([`OnRecord::is_made_with`]).
pub(super) fn endings(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    decisions: &[Event],
    over: &HashSet<&str>,
) -> Result<HashMap<String, Option<Ending>>, Error> {
    let tells = |_: &Event, id: &str| over.contains(id);
    let accounts = match over.is_empty() {
        true => None,
        false => Accounts::of_runs(store, stream, line, decisions, tells)?,
    };
    let accounts = Accounts::with_corrections(accounts, line, corrections(decisions));
    let Some(accounts) = accounts else {
        return Ok(HashMap::new());
    };
    let since = Vec::new();
    let told = PartAccounts { accounts, since };
    let of_parts: Vec<_> = told.accounts.corrected_parts().collect();
    let ending = |(one, part): &(&OnRecord, &PartAnswer)| {
        let entries: Vec<Said> = told
            .entries(part.of)
            .into_iter()
            .map(|of| of.said)
            .collect();
        let own = of_parts.iter().filter(|(other, its)| {
            let is_same = part.of == PartKind::System || other.is_made_with(one);
            is_same && are_of_one(part, its)
        });
        let own: Vec<&OnRecord> = own.map(|(other, _)| *other).collect();
        let (_, ended) = told
            .accounts
            .which_by(&own, &entries.iter().collect::<Vec<_>>());
        ended_by(one, ended)
    };
    Ok(of_parts.iter().map(ending).collect())
}

/// Whether `one` and `other`, each of a part as it was when that was told of, are of the same: each had mostly the
/// members of the other, or both are of the system.
pub(super) fn are_of_one(one: &PartAnswer, other: &PartAnswer) -> bool {
    let members =
        |of: &'_ PartAnswer| -> HashSet<String> { of.members.iter().flatten().cloned().collect() };
    let (its, others) = (members(one), members(other));
    let both = its.intersection(&others).count();
    one.of == other.of && are_mostly(both, its.len()) && are_mostly(both, others.len())
}

/// WHETHER `id` IS OR WAS THE OWNER'S CORRECTION of the part that `told`, one [`recorded`] takes, is of among
/// `parts`, standing or ended: of that part, or of one that was and of whose members it has some. None was where
/// `parts` is none, but of the system.
pub fn was_corrected_by(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    writer: &Writer,
    parts: Option<&Parts>,
    told: &PartAnswer,
    id: &str,
) -> Result<bool, Error> {
    let part = match told.of {
        PartKind::System => Some(Part::SYSTEM),
        _ => parts.and_then(|parts| parts.named(told).ok()),
    };
    let accounts = PartAccounts::read(store, stream, line)?;
    let Some((accounts, part)) = accounts.zip(part) else {
        return Ok(false);
    };
    let is_of_it = |one: &OnRecord, says: &PartAnswer| {
        let fit = accounts.fit_of_correction(parts, part, one, says, Some(writer));
        !matches!(fit, Fit::Apart)
    };
    let mut corrected = accounts.accounts.corrected_parts();
    Ok(corrected.any(|(one, says)| one.correction.id == id && is_of_it(one, says)))
}

impl<'l> PartAccounts<'l> {
    /// What the runs on `stream` of `store` tell of parts of the project, and the owner, `line` answering what
    /// git shows; `None` where no decision tells of any, by which alone that is read.
    pub fn read(
        store: &dyn EventStore,
        stream: &str,
        line: &'l dyn MainLine,
    ) -> Result<Option<Self>, Error> {
        let decisions = read_decisions(store, stream)?;
        let tell = decisions.iter().filter(|event| !parts_of(event).is_empty());
        let runs: BTreeSet<&str> = tell.filter_map(|event| said_run(event).flatten()).collect();
        let mut corrections = corrections(&decisions);
        corrections.retain(|one| matches!(one.correction.of, Corrected::Part(_)));
        let tells = |_: &Event, id: &str| runs.contains(id);
        let accounts = match runs.is_empty() {
            true => None,
            false => Accounts::of_runs(store, stream, line, &decisions, tells)?,
        };
        let accounts = Accounts::with_corrections(accounts, line, corrections);
        let Some(accounts) = accounts else {
            return Ok(None);
        };
        let mut since: Vec<After> = Vec::new();
        // What came after an earlier run began, which is asked first, holds what came after a later one.
        for run in &accounts.runs {
            if let Some(commit) = current_run_base_tip(&run.records) {
                ask_after(&mut since, line, &run.base, &commit);
            }
        }
        for one in &accounts.corrections {
            if let Some((base, commit)) = &one.correction.made_at {
                ask_after(&mut since, line, base, commit);
            }
        }
        Ok(Some(PartAccounts { accounts, since }))
    }

    /// Whether anything is on record of the parts that are `of`, by a piece or by the owner.
    fn tell_of(&self, of: PartKind) -> bool {
        let handed_back = self.accounts.runs.iter().flat_map(|run| &run.handed_back);
        let told = handed_back.flat_map(|of| &of.parts);
        let corrected = self.accounts.corrected_parts().map(|(_, told)| told);
        told.chain(corrected).any(|told| told.of == of)
    }

    /// What the pieces of every run tell of the parts that are `of`.
    fn entries(&self, of: PartKind) -> Vec<Entry<'_>> {
        let mut entries = Vec::new();
        for run in &self.accounts.runs {
            for handed_back in &run.handed_back {
                let told = handed_back.parts.iter().zip(1..);
                let told = told.filter(|(told, _)| told.of == of);
                entries.extend(told.map(|(told, nth)| self.entry(run, handed_back, told, nth)));
            }
        }
        entries
    }

    /// `told`, the `nth` of what `handed_back`, a hand-back of a piece of `run`, tells of parts.
    fn entry<'a>(
        &self,
        run: &'a Run,
        handed_back: &'a HandedBack,
        told: &'a PartAnswer,
        nth: usize,
    ) -> Entry<'a> {
        let said = Said {
            run,
            handed_back,
            says: &told.says,
            over: &told.over,
            on_line: run.on_line(self.accounts.line, &handed_back.unit),
        };
        Entry { said, told, nth }
    }

    /// The account at `address`, less [`ADDRESS`], with what it was written for, line by line.
    fn at(&self, address: &str) -> Option<Vec<String>> {
        let (run, rest) = address.split_once('/')?;
        let (unit, nth) = rest.rsplit_once('/')?;
        let run = self.accounts.runs.iter().find(|of| of.id == run)?;
        let mut handed_back = run.handed_back.iter();
        let handed_back = handed_back.find(|of| of.unit == unit)?;
        let nth: usize = nth.parse().ok()?;
        let told = handed_back.parts.get(nth.checked_sub(1)?)?;
        let Entry { said, .. } = self.entry(run, handed_back, told, nth);
        let called = match &said.on_line {
            None => PART_PENDING,
            Some(OnLine {
                place: Place::Untold,
                ..
            }) => PART_UNORDERED,
            Some(_) => PART_STANDS,
        };
        let mut lines = said.account()?.lines(called);
        let part = told.named();
        match &told.members {
            _ if told.of == PartKind::System => {}
            Some(members) => {
                let slots = [("part", &*part), ("written", &members.len().to_string())];
                lines.push(fill(PART_WRITTEN_FOR, &slots));
            }
            None => lines.push(fill(PART_WRITTEN_FOR_UNREAD, &[("part", &part)])),
        }
        Some(lines)
    }

    /// WHAT `part` OF `graph` IS FOR, line by line: the owner's correction of it that stands, if any, with how
    /// that fits it; the account that stands, or would without that, of those that are its own, as
    /// [`Accounts::of`] has it of a file's, with how many of the members it was written for are there, and how
    /// many of the files in it changed since; those pending and replaced; and, where it has neither, those of
    /// the parts that were, the newest told first.
    fn of(&self, graph: Option<&Parts>, part: Part) -> Vec<String> {
        let of = self.on_record(graph, part, None);
        let told = self.told(&of);
        let mut lines = told.by_the_owner();
        let fits = of.corrected.and_then(|(_, share)| share);
        lines.extend(fits.map(Share::line));
        lines.extend(told.stood());
        if let Standing::Stands(stands) = &told.standing {
            let whose = &stands.account.told.whose;
            lines.extend(of.share_of(whose).map(Share::line));
            let its = of.own.iter().filter(|said| said.whose() == *whose);
            lines.extend(its.map(|said| self.changed(graph, part, said)));
        }
        lines.extend(told.others());
        if told.standing == Standing::NotRecorded && told.correction.is_none() {
            lines.extend(of.before);
        }
        lines
    }

    /// What a part is for of which `of` is on record, by the rules of what is of a file.
    fn told(&self, of: &OfPart) -> FileAccount {
        let correction = of
            .corrected
            .map(|(one, _)| StandingCorrection::of(&one.correction, &of.own, None));
        let told = self.accounts.told_of(&of.own);
        told.corrected_by(correction, of.ended.clone())
    }

    /// What is on record of `part` of `graph`, for `writer` where one reads: what is its own ([`Self::fit`]), and
    /// what was of parts that it holds members of. A correction of the owner's that an account on the main line was
    /// recorded over ended by that whether or not the account is the part's own by now.
    fn on_record(&self, graph: Option<&Parts>, part: Part, writer: Option<&Writer>) -> OfPart<'_> {
        let (mut own, mut shares) = (Vec::new(), Vec::new());
        let (mut others, mut before) = (Vec::new(), Vec::new());
        for entry in self.entries(part.of) {
            let at = entry.said.handed_back.at;
            match self.fit(graph, part, &entry, writer) {
                Fit::Own(share) => {
                    own.push(entry.said);
                    shares.push(share);
                    continue;
                }
                Fit::Before(share) => before.push((at, entry.before(Some(share)))),
                Fit::Unread => before.push((at, entry.before(None))),
                Fit::Apart => {}
            }
            others.push(entry.said);
        }
        let (mut corrected, mut fits) = (Vec::new(), None);
        for (one, told) in self.accounts.corrected_parts() {
            match self.fit_of_correction(graph, part, one, told, writer) {
                Fit::Own(share) => {
                    corrected.push(one);
                    // The last is the one that stands, if any does.
                    fits = share;
                }
                Fit::Before(share) => {
                    let (called, id) = (PART_EARLIER_CORRECTION, &one.correction.id);
                    before.push((one.correction.at, listed(called, told, share, id)));
                }
                Fit::Unread | Fit::Apart => {}
            }
        }
        before.sort_by_key(|(at, _)| Reverse(*at));
        let said: Vec<&Said> = own.iter().chain(&others).collect();
        let (stands, ended) = self.accounts.which_by(&corrected, &said);
        OfPart {
            corrected: stands.map(|one| (one, fits)),
            ended,
            own,
            shares,
            before: before.into_iter().map(|(_, line)| line).collect(),
        }
    }

    /// WHAT IS GIVEN TO `writer`, whose files are `paths`, and to its reviewers: of the system, and of each
    /// group and concept those files are in ([`Parts::of_files`]), the account that exists for it, or the owner's
    /// correction, by the name of the part and line by line; those of which neither does left out. A part is one
    /// the graph has, which they can ask for by its id, or one of `tree`, where that differs from what the graph
    /// is of, as a file the work added is in none of the graph's and one it deleted in none of the tree's. An
    /// account, or a correction, that is of a part of each is given once, by the graph's name and how it fits the
    /// tree's. Of a tree the graph does not describe, `tree` being none, every group and concept is left out.
    pub fn known(
        &self,
        tree: Option<&Tree>,
        writer: &Writer,
        paths: &[&str],
    ) -> Vec<(String, Vec<String>)> {
        let known = self.exist(tree, writer, paths).into_iter();
        known.map(|one| (one.called.clone(), one.lines())).collect()
    }

    /// What exists of each of these parts, as [`Self::known`] gives it.
    fn exist(&self, tree: Option<&Tree>, writer: &Writer, paths: &[&str]) -> Vec<Exists> {
        let exists = |parts: Option<&Parts>, part: Part, called: String| {
            let (standing, share) = self.exists(parts, part, writer);
            Exists {
                of: part.of,
                called,
                standing,
                share,
            }
        };
        let mut known = vec![exists(None, Part::SYSTEM, Part::SYSTEM.named())];
        if let Some(tree) = tree {
            let graph = Parts::of(tree.view);
            let parts = graph.of_files(&self.accounts, writer, paths).into_iter();
            known.extend(parts.map(|part| exists(Some(&graph), part, part.named())));
        }
        if let Some(tree) = tree.filter(|tree| tree.own.is_some()) {
            let own = tree.parts();
            for part in own.of_files(&self.accounts, writer, paths) {
                let one = exists(Some(&own), part, part.called());
                let is_it = |known: &&mut Exists| {
                    known.of == one.of && known.standing.which() == one.standing.which()
                };
                match known.iter_mut().find(is_it) {
                    Some(known) => known.share = one.share,
                    None => known.push(one),
                }
            }
        }
        let none = Standing::NotRecorded;
        known.retain(|known| known.standing.which() != none.which());
        known
    }

    /// What exists of `part` of `graph` for `writer`, as [`Accounts::exists`] has it of a file, and how the account
    /// that stands, or the owner's correction, fits that part.
    fn exists(
        &self,
        graph: Option<&Parts>,
        part: Part,
        writer: &Writer,
    ) -> (Standing, Option<Share>) {
        if !self.tell_of(part.of) {
            return (Standing::NotRecorded, None);
        }
        let of = self.on_record(graph, part, Some(writer));
        let correction = of.corrected.map(|(one, _)| &one.correction);
        let on_main = || self.told(&of).standing;
        let standing = self.accounts.exists(writer, &of.own, correction, on_main);
        let share = match &standing {
            Standing::Stands(stands) => of.share_of(&stands.account.told.whose),
            Standing::Corrected(_) => of.corrected.and_then(|(_, share)| share),
            Standing::NotRecorded | Standing::CannotTell(_) => None,
        };
        (standing, share)
    }

    /// The owner's correction whose record is `id`, line by line, as he made it; none where no part has it.
    pub fn his_words(&self, id: &str) -> Option<Vec<String>> {
        let mut corrections = self.accounts.corrections.iter().map(|one| &one.correction);
        let correction = corrections.find(|one| one.id == id)?;
        Some(correction.lines(PART_STANDS))
    }

    /// What came onto the main line `base` after its commit `commit`, where git can tell.
    fn came_after(&self, base: &str, commit: &str) -> Option<Cow<'_, [Touched]>> {
        let known = after(&self.since, base, commit).map(Cow::Borrowed);
        known.or_else(|| self.accounts.line.touched(base, commit).map(Cow::Owned))
    }

    /// What was renamed, one step after another, between the tree the piece of `said` left and the commit that
    /// brought it onto the main line, and by that line since; or, while none did, between that tree and the
    /// line. None where git cannot tell.
    fn off_main(&self, said: &Said) -> Vec<Vec<(String, String)>> {
        let base = &said.run.base;
        let by = said.on_line.as_ref().and_then(OnLine::by);
        let left = said.run.left(&said.handed_back.unit);
        let left = left.filter(|_| is_a_main_line(base));
        let moved = left.and_then(|left| self.accounts.line.moved(left, by.unwrap_or(base)));
        let since = by.and_then(|by| self.came_after(base, by));
        let since = since.iter().flat_map(|since| since.iter());
        let since = since.map(|step| {
            let files = renamed_by(step).map(|(was, now)| (was.to_string(), now.to_string()));
            files.collect()
        });
        moved.map_or(Vec::new(), |moved| iter::once(moved).chain(since).collect())
    }

    /// THE NAMES `graph` MAY HOLD A MEMBER OF THE ACCOUNT `entry` BY, the likeliest last. It is recorded by the
    /// name the tree of its piece had for it, so first by what was renamed since that tree: by the steps to the
    /// tree of `writer`, where one reads, after that piece landed in it, or else by the commits of the main
    /// line that tree does not hold, of the one that brought it by the commits its run made after it
    /// ([`Run::since`]), and then by every step to the writer's. Where the graph has its file by none of those,
    /// by what was renamed since its run began, as a piece that landed beside it may have renamed the file
    /// before that tree was left and after it was told of; and then by what was renamed off the main line
    /// ([`Self::off_main`]).
    fn names<'s, 'v>(
        &'s self,
        graph: &'s Parts<'v>,
        entry: &'s Entry,
        writer: Option<&'s Writer>,
    ) -> impl Fn(&'s str) -> Vec<Cow<'s, str>> + use<'s, 'v, 'l> {
        let (said, line) = (&entry.said, self.accounts.line);
        let (run, unit) = (said.run, &said.handed_back.unit);
        let began = current_run_base_tip(&run.records);
        let since = began.and_then(|began| after(&self.since, &run.base, &began));
        let on_main = since.unwrap_or_default().iter();
        let on_main = on_main.map(|step| (&*step.by, renamed_by(step).collect::<Step>()));
        let brought = said.on_line.as_ref().and_then(OnLine::at);
        let on_main = on_main.filter(|(by, step)| !step.is_empty() || brought == Some(*by));
        let on_main: Vec<_> = on_main.collect();
        let left = run.left(unit);
        let has = |by: &str| left.is_some_and(|left| line.holds(left, by) == Some(true));
        let had = on_main.partition_point(|(by, _)| has(by));
        // A commit the tree of its piece has not, the one that brought its run as what that did since.
        let new = |(by, step): &(&str, Step<'s>)| -> Vec<Step<'s>> {
            let its = (brought == Some(*by)).then(|| run.since(line, unit));
            match its.flatten() {
                Some(its) => its.iter().map(|step| renamed_by(step).collect()).collect(),
                None => vec![step.clone()],
            }
        };

        let whole = writer.map_or(&[][..], Writer::steps);
        let landed = writer.filter(|writer| writer.run == run.id);
        let landed = landed.and_then(|writer| writer.landing_of(unit));
        let since_it = match landed {
            Some(landed) => in_tree(&whole[..landed]),
            None => (on_main[had..].iter().flat_map(new))
                .chain(in_tree(whole))
                .collect(),
        };
        let since_its_run = [
            on_main.into_iter().map(|(_, step)| step).collect(),
            in_tree(whole),
        ]
        .concat();
        let off_main = OnceCell::new();
        let is_held = |names: &[Cow<str>]| names.iter().any(|name| graph.file_of(name).is_some());
        move |id| {
            let mut names = names_by(id, &since_it);
            if !is_held(&names) {
                names = [names_by(id, &since_its_run), names].concat();
            }
            if !is_held(&names) {
                let steps = off_main.get_or_init(|| self.off_main(said)).iter();
                let steps: Vec<Step> = steps.map(|files| pairs(files).collect()).collect();
                names = [names_by(id, &steps), names].concat();
            }
            names
        }
    }

    /// What the account `entry` is to `part` of `graph`, its members by the names [`Self::names`] has for them,
    /// for `writer` where one reads.
    fn fit(
        &self,
        graph: Option<&Parts>,
        part: Part,
        entry: &Entry,
        writer: Option<&Writer>,
    ) -> Fit {
        let Some((graph, cluster)) = graph.zip(part.cluster) else {
            return Fit::Own(None);
        };
        let names_of = self.names(graph, entry, writer);
        Self::fitted(graph, cluster, entry.told, names_of)
    }

    /// What the correction `one`, which says `told`, is to `part` of `graph`, its members by the names the main
    /// line gave their files since it was recorded, or, where git cannot tell, by those recorded; and, where
    /// `writer` reads, by the one each had where its run left that line ([`Writer::then`]), and by those the steps to
    /// its tree gave each of these. A file that was not there yet is no member to it, unless its tree has one by that
    /// name that was not there either, or of a concept, whose documents cite a path whichever file has it.
    fn fit_of_correction(
        &self,
        graph: Option<&Parts>,
        part: Part,
        one: &OnRecord,
        told: &PartAnswer,
        writer: Option<&Writer>,
    ) -> Fit {
        if told.of != part.of {
            return Fit::Apart;
        }
        let Some((graph, cluster)) = graph.zip(part.cluster) else {
            return Fit::Own(None);
        };
        let made_at = one.correction.made_at.as_ref();
        let since =
            made_at.and_then(|(base, commit)| Some((base, after(&self.since, base, commit)?)));
        let steps = since.iter().flat_map(|(_, since)| since.iter());
        let steps: Vec<Step> = steps.map(|step| renamed_by(step).collect()).collect();
        let in_tree = in_tree(writer.map_or(&[][..], Writer::steps));
        Self::fitted(graph, cluster, told, |id| {
            let mut names = names_by(id, &steps);
            let now = names.last().map_or(id, |name| &**name).to_string();
            if let Some(((writer, (base, _)), file)) = writer.zip(since).zip(file_in(&now)) {
                match writer.then(self.accounts.line, base, file) {
                    Some(then) => names.push(Cow::Owned(format!("{then}{}", &now[file.len()..]))),
                    None if told.of == PartKind::Concept => {}
                    None if writer.on_main(&writer.names(file)).is_none() => return names,
                    None => return Vec::new(),
                }
            }
            let in_tree = |name: &Cow<str>| -> Vec<Cow<str>> {
                let names = names_by(name, &in_tree).into_iter();
                names.map(|name| Cow::Owned(name.into_owned())).collect()
            };
            names.iter().flat_map(in_tree).collect()
        })
    }

    /// What an account, or a correction, that says `told` is to `cluster` of `graph`: each of its members counts
    /// by the likeliest of `names_of` it that is in a part of that kind, the last being that.
    fn fitted<'s>(
        graph: &Parts,
        cluster: &Cluster,
        told: &'s PartAnswer,
        names_of: impl Fn(&'s str) -> Vec<Cow<'s, str>>,
    ) -> Fit {
        let Some(members) = &told.members else {
            let names = names_of(&told.member);
            let found = names.iter().rev().map(|name| graph.with(told.of, &[name]));
            let found = { found }.find(|found| !found.is_empty());
            let mut found = found.into_iter().flatten();
            let is_there = |of: Part| of.cluster.is_some_and(|of| of.id == cluster.id);
            return match found.any(is_there) {
                true => Fit::Unread,
                false => Fit::Apart,
            };
        };
        let (mut here, mut apart, mut in_none) = (HashSet::new(), HashSet::new(), Vec::new());
        for id in members {
            let names = names_of(id);
            let holder = names
                .iter()
                .rev()
                .find_map(|name| graph.holder(told.of, name));
            match holder {
                Some((id, of)) if of.id == cluster.id => drop(here.insert(id)),
                Some((id, _)) => drop(apart.insert(id)),
                None => in_none.push(names),
            }
        }
        let share = Share {
            written: members.len(),
            here: here.len(),
            others: cluster.members.len() - here.len(),
        };
        let here = here.len();
        let still_there = || here + apart.len() + graph.held(&in_none);
        if here == 0 {
            Fit::Apart
        } else if are_mostly(here, cluster.members.len()) && are_mostly(here, still_there()) {
            Fit::Own(Some(share))
        } else {
            Fit::Before(share)
        }
    }

    /// How many of the files in `part` of `graph` the main line changed since the piece of `said` came onto
    /// it.
    fn changed(&self, graph: Option<&Parts>, part: Part, said: &Said) -> String {
        let place = said.on_line.as_ref().and_then(OnLine::at);
        let base = &said.run.base;
        let touched = place.and_then(|commit| self.came_after(base, commit));
        let Some((graph, touched)) = graph.zip(touched) else {
            return PART_FILES_UNTOLD.to_string();
        };
        let files = touched.iter().flat_map(|step| &step.files);
        let named = files.flat_map(|(was, now)| was.iter().chain([now]));
        let named: HashSet<&str> = named.map(String::as_str).collect();
        let files = graph.files_in(part);
        let slots = [
            ("changed", &*files.intersection(&named).count().to_string()),
            ("files", &files.len().to_string()),
        ];
        fill(PART_FILES, &slots)
    }
}

impl Entry<'_> {
    /// How it is listed for a part that is not the one it was written of: with how many of its members are
    /// there, none where they could not be read, and the address that reads it.
    fn before(&self, share: Option<Share>) -> String {
        let called = match self.said.on_line {
            Some(_) => PART_EARLIER,
            None => PART_PENDING,
        };
        let (run, unit) = (&self.said.run.id, &self.said.handed_back.unit);
        let address = format!("{ADDRESS}{run}/{unit}/{}", self.nth);
        let Some(share) = share else {
            let part = self.told.named();
            let slots = [("account", called), ("part", &part), ("address", &address)];
            return fill(PART_BEFORE_UNREAD, &slots);
        };
        listed(called, self.told, share, &address)
    }
}

/// How what says `told` is listed for a part that has `share` of its members and is not the one it was written
/// of: called `called`, and read by `address`.
fn listed(called: &str, told: &PartAnswer, share: Share, address: &str) -> String {
    let slots = [
        ("account", called),
        ("part", &*told.named()),
        ("here", &share.here.to_string()),
        ("written", &share.written.to_string()),
        ("address", address),
    ];
    fill(PART_BEFORE, &slots)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{
        began, ended_each, landing, log, of, over, over_through, owned, telling, tells,
    };
    use super::super::{revised, Revised, LIFE_TYPES};
    use super::*;
    use crate::code_facts::{FileFacts, Stamp};
    use crate::code_view::{Compared, DefRef, FactsView, FileRef, MentionRef};
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::prompt_surface::{
        PART_ACCEPTED, PART_BENEATH, PART_CALLED, PART_CANNOT_TELL, PART_CORRECTED_AGAIN,
        PART_EARLIER_CORRECTION, PART_NOT_RECORDED, PART_REPLACED, PART_REPLACED_BY,
        PART_REVIEW_ENDED, PART_REVIEW_OWNER, PART_REVIEW_TO_COME, PART_UNSEEN,
        PART_UNSEEN_CORRECTION, PART_WHOLE, PART_WITH, PART_WRITTEN,
    };
    use crate::run::accounts::Existed;
    use crate::run::accounts::Says;
    use crate::run::live::records_of;
    use crate::run::{RunStarted, STREAM, TYPE_RUN_STARTED};
    use crate::test_support::{
        ev_value, facts_view, planted_file, view_of_parts, AskedLine, CountedRead, LineSeen,
        ReadCountingStore,
    };
    use serde_json::{json, Value};

    /// What a piece tells of a part that is `of`, in its own name, `named`, as its writer's graph gave it
    /// `members`, the first of which it names; the system has none.
    fn entry(of: &str, named: &str, members: &[&str]) -> Value {
        match members {
            [] => json!({"of": of, "account": named, "over": "none"}),
            [member, ..] => {
                json!({"of": of, "member": member, "account": named, "members": members, "over": "none"})
            }
        }
    }

    /// The piece `named` tells of the one part that is `of` and had `members`, and lands as `tip`, where it
    /// does.
    fn tells_of(of: &str, named: &str, members: &[&str], tip: Option<&str>) -> Vec<Event> {
        telling(named, ("parts", json!([entry(of, named, members)])), tip)
    }

    /// What is told where `asked` is asked for over `events`, line by line, less who wrote each account and
    /// who reviewed it.
    fn read(
        events: Vec<Event>,
        line: &LineSeen,
        graph: Option<&FactsView>,
        asked: &str,
    ) -> Option<Vec<String>> {
        let parts = graph.map(|view| Parts::of(view));
        let asked = Asked::of(parts.as_ref(), asked)?;
        let told = show(&log(events), STREAM, line, parts.as_ref(), &asked).unwrap();
        told.map(brief)
    }

    /// `lines` less who wrote each account and who reviewed it.
    fn brief(mut lines: Vec<String>) -> Vec<String> {
        let (written, _) = PART_WRITTEN.split_once('{').unwrap();
        let said = [written, PART_REVIEW_TO_COME, PART_REVIEW_ENDED];
        lines.retain(|line| !said.iter().any(|said| line.starts_with(said)));
        lines
    }

    /// The account the piece `named` tells in its own name, called `called`.
    fn account(called: &str, named: &str) -> String {
        fill(PART_WHOLE, &[("account", called), ("words", named)])
    }

    /// That an account was written for so many members, how many of them are there, and how many others.
    fn fits(each: [usize; 3]) -> String {
        let [written, here, others] = each.map(|many| many.to_string());
        let slots = [("written", &*written), ("here", &here), ("others", &others)];
        fill(PART_MEMBERS, &slots)
    }

    /// That so many of so many files changed.
    fn changed(each: [usize; 2]) -> String {
        let [changed, files] = each.map(|many| many.to_string());
        fill(PART_FILES, &[("changed", &changed), ("files", &files)])
    }

    fn with(of: &str, member: &str) -> String {
        fill(PART_WITH, &[("of", of), ("member", member)])
    }

    /// The account at `address` as one of a part that was, `part`, listed as `called`: `here` of its members
    /// `written` are in the part that lists it.
    fn before(called: &str, part: &str, [here, written]: [usize; 2], address: &str) -> String {
        let slots = [
            ("account", called),
            ("part", part),
            ("here", &here.to_string()),
            ("written", &written.to_string()),
            ("address", address),
        ];
        fill(PART_BEFORE, &slots)
    }

    /// The run `r` began at `m0` and its piece `u` came onto the main line by `m1`.
    fn line() -> LineSeen {
        LineSeen {
            brought: vec![("a", "m1")],
            history: vec!["m0", "a", "m1", "m2", "m3", "m4"],
            ..LineSeen::default()
        }
    }

    /// An account is a part's own while at least four fifths of its members that still exist are in that part
    /// and are at least four fifths of that part's members: so for a group and for a concept, whether the
    /// others are in another part or in none, and whatever no longer exists.
    #[test]
    fn an_account_is_a_parts_own_at_four_fifths_both_ways() {
        // (how many of its members are in the part, in another part, in none and gone, how many others the part
        // has, whether it is that part's own)
        let cases = [
            ([10, 0, 0, 0], 0, true),
            ([8, 2, 0, 0], 0, true),
            ([8, 0, 2, 0], 0, true),
            ([7, 2, 0, 0], 0, false),
            ([7, 0, 2, 0], 0, false),
            ([7, 0, 0, 3], 0, true),
            ([1, 0, 0, 9], 0, true),
            ([8, 0, 0, 0], 2, true),
            ([7, 0, 0, 0], 2, false),
            ([4, 1, 0, 0], 1, true),
            ([4, 1, 0, 0], 2, false),
            ([3, 2, 0, 0], 0, false),
            ([3, 0, 0, 0], 3, false),
        ];
        for (shape, others, is_its_own) in cases {
            let named = |kind: &str, many: usize| -> Vec<String> {
                (0..many).map(|n| format!("src/{kind}{n}.rs")).collect()
            };
            let [here, apart, loose, gone] = shape;
            let each = [
                named("here", here),
                named("apart", apart),
                named("loose", loose),
                named("gone", gone),
                named("other", others),
            ];
            let each: Vec<Vec<&str>> = (each.iter())
                .map(|ids| ids.iter().map(String::as_str).collect())
                .collect();
            let now = [&each[0][..], &each[4]].concat();
            let parts: [&[&str]; 2] = [&now, &each[1]];
            let parts = &parts[..if apart == 0 { 1 } else { 2 }];
            let members = each[..4].concat();
            for (of, graph) in [
                ("group", view_of_parts(parts, &[], &[], &each[2])),
                ("concept", view_of_parts(&[], parts, &[], &each[2])),
            ] {
                let events = [began("r", "m0")].into_iter();
                let events = events.chain(tells_of(of, "r/u", &members, Some("a")));
                let id = match of {
                    "group" => "community/1/0",
                    _ => "concept/1/0",
                };
                let expected = match is_its_own {
                    true => vec![
                        account(PART_STANDS, "r/u"),
                        fits([members.len(), here, others]),
                        changed([0, here + others]),
                    ],
                    false => vec![
                        PART_NOT_RECORDED.to_string(),
                        before(
                            PART_EARLIER,
                            &with(of, members[0]),
                            [here, members.len()],
                            "account:r/u/1",
                        ),
                    ],
                };
                let told = read(events.collect(), &line(), Some(&graph), id);
                assert_eq!(told, Some(expected), "{of}: {shape:?}, {others} others");
            }
        }
    }

    /// The members of a file the main line renamed since their account's run began count under its new name,
    /// through each name it had; a file that only shares the name's beginning, one renamed before that and one
    /// written where it stood do not.
    #[test]
    fn a_renamed_files_members_count_under_its_new_name() {
        let had = [
            "docs/d.md",
            "src/a",
            "src/a:3",
            "src/a#L4",
            "src/a::f",
            "src/ab",
        ];
        let named = |name: &'static str| -> Vec<&'static str> {
            let rest = |id: &str| id.strip_prefix("src/a").map(|rest| rest.to_string());
            let now = had.iter().map(|id| match rest(id) {
                Some(rest) if rest != "b" => &*format!("{name}{rest}").leak(),
                _ => *id,
            });
            now.collect()
        };
        let (a, c, d) = ("src/a", "src/c", "src/d");
        // (the case, what the main line renamed since by which commit, the members of the part now and of
        // another, how many of the members are there, where the account is its own)
        let cases = [
            (
                "renamed",
                vec![("m2", vec![(a, c)])],
                [named(c), vec![]],
                Some(6),
            ),
            (
                "renamed twice",
                vec![("m2", vec![(a, d)]), ("m3", vec![(d, c)])],
                [named(c), vec![]],
                Some(6),
            ),
            (
                "renamed, and the graph is of the tree before it",
                vec![("m2", vec![(a, c)])],
                [named(a), vec![]],
                Some(6),
            ),
            (
                "another file written in its place",
                vec![("m2", vec![(a, c)]), ("m3", vec![("", a)])],
                [named(c), vec![a, "src/a::f"]],
                Some(6),
            ),
            (
                "the other's part",
                vec![("m2", vec![(a, c)]), ("m3", vec![("", a)])],
                [vec![a, "src/a::f"], named(c)],
                None,
            ),
            (
                "another file named as one that shares its beginning would be",
                vec![("m2", vec![(a, c)])],
                [named(c), vec!["src/cb"]],
                Some(6),
            ),
            (
                "changed places with another",
                vec![("m2", vec![(a, c), (c, a)])],
                [named(c), vec![a]],
                Some(6),
            ),
            (
                "renamed by the commit its run began at",
                vec![("m0", vec![(a, c)])],
                [named(a), vec![c, "src/c::f"]],
                Some(6),
            ),
            (
                "another file renamed",
                vec![("m2", vec![(d, c)])],
                [named(a), vec![c]],
                Some(6),
            ),
            ("not renamed", vec![], [named(c), vec![]], None),
            (
                "renamed by a commit its piece's tree held, another file written in its place",
                vec![("a", vec![(a, c)])],
                [named(a), vec![c, "src/c::f"]],
                Some(6),
            ),
            (
                "renamed by such a commit, which the piece had not when it told of it",
                vec![("a", vec![(a, c)])],
                [named(c), vec![]],
                Some(6),
            ),
        ];
        for (case, touched, [now, other], here) in cases {
            let line = LineSeen { touched, ..line() };
            let parts: Vec<&[&str]> = [&now[..], &other]
                .into_iter()
                .filter(|ids| !ids.is_empty())
                .collect();
            let graph = view_of_parts(&[], &parts, &[], &[]);
            let told = tells_of("concept", "r/u", &had, Some("a"));
            let events = [vec![began("r", "m0")], told].concat();
            let told = read(events, &line, Some(&graph), "concept/1/0").unwrap();
            let expected = here.map(|here| fits([had.len(), here, now.len() - here]));
            let fitted = told.get(1).filter(|_| told[0] != PART_NOT_RECORDED);
            assert_eq!(fitted, expected.as_ref(), "{case}: {told:?}");
        }
    }

    /// A member whose file is there by the name it was recorded by, and in no part, is one that still exists, and is not
    /// taken for what its piece had moved away from that path.
    #[test]
    fn a_member_in_no_part_is_not_taken_for_what_stood_there_before() {
        let here = [
            "src/b", "src/b::f", "src/b::g", "src/b::h", "src/c", "src/c::f",
        ];
        let out = ["src/a", "src/a::f"];
        let line = LineSeen {
            touched: vec![("a", vec![("src/a", "src/c")])],
            ..line()
        };
        let had = [&here[..], &out].concat();
        let events = [
            vec![began("r", "m0")],
            tells_of("group", "r/u", &had, Some("a")),
        ]
        .concat();
        let graph = view_of_parts(&[&here], &[], &[], &out);
        let told = read(events, &line, Some(&graph), "community/1/0").unwrap();
        let earlier = before(
            PART_EARLIER,
            &with("group", "src/b"),
            [6, 8],
            "account:r/u/1",
        );
        assert_eq!(told, [PART_NOT_RECORDED, &earlier]);
    }

    /// A member whose file git shows renamed by no commit of the main line counts by what was renamed between the tree
    /// its piece left and the commit that brought it there, and since; or, while none did, and the main line.
    #[test]
    fn a_file_renamed_off_the_main_line_is_found_there() {
        let had = ["src/a", "src/a::f", "src/b"];
        let named = |name: &str| [name.to_string(), format!("{name}::f"), "src/b".to_string()];
        let (a, c, d) = ("src/a", "src/c", "src/d");
        let met = ["a", "m1"];
        // (the case, whether the piece reached the main line, the two commits with what was renamed between them,
        // what the main line renamed since, the name of the file now, how many of the members are there)
        let cases = [
            (
                "by a later piece of its run",
                true,
                (met, vec![(a, c)]),
                vec![],
                c,
                3,
            ),
            (
                "and again on the main line",
                true,
                (met, vec![(a, c)]),
                vec![("m2", vec![(c, d)])],
                d,
                3,
            ),
            (
                "by the piece itself, which is not there yet",
                false,
                (["a", "main"], vec![(a, c)]),
                vec![],
                c,
                3,
            ),
            (
                "where git cannot tell",
                true,
                (["a", "m4"], vec![(a, c)]),
                vec![],
                c,
                1,
            ),
        ];
        for (case, is_there, moved, touched, now, here) in cases {
            let line = LineSeen {
                brought: is_there.then_some(("a", "m1")).into_iter().collect(),
                moved: vec![moved],
                touched,
                ..line()
            };
            let now = named(now);
            let now: Vec<&str> = now.iter().map(String::as_str).collect();
            let graph = view_of_parts(&[&now], &[], &[], &[]);
            let told = tells_of("group", "r/u", &had, Some("a"));
            let events = [vec![began("r", "m0")], told].concat();
            let told = read(events, &line, Some(&graph), "community/1/0").unwrap();
            let words = account(if is_there { PART_STANDS } else { PART_PENDING }, "r/u");
            let address = "account:r/u/1";
            let expected = match (here, is_there) {
                (3, true) => vec![
                    words,
                    fits([3, 3, 0]),
                    changed([usize::from(now[0] == d), 2]),
                ],
                (3, false) => vec![PART_NOT_RECORDED.to_string(), words],
                _ => vec![
                    PART_NOT_RECORDED.to_string(),
                    before(PART_EARLIER, &with("group", had[0]), [here, 3], address),
                ],
            };
            assert_eq!(told, expected, "{case}");
        }
    }

    /// The commit that brought a run onto the main line is read for a piece of it as the commits that run made after
    /// the piece, which had made the others before it told of the part: what it moved itself is not moved again. What
    /// reached the main line from elsewhere is read as it came there.
    #[test]
    fn what_a_piece_moved_is_not_moved_again_by_the_commit_that_brought_it() {
        let [a, c, d] =
            ["src/a", "src/c", "src/d"].map(|file| vec![file, &*format!("{file}::f").leak()]);
        let had = [&a[..], &c].concat();
        let own = ("src/a", "src/c");
        // (the case, what commits renamed, `u` being the piece's, `t` that of one its run landed before it, `v` and
        // `w` those the run made after it, `m1` the one that brought them, `x` and `m2` those of others on the main
        // line before and after that, the members there are now, those of another group)
        let cases = [
            (
                "a later piece moved on what stood at the old path",
                vec![
                    ("u", vec![own]),
                    ("v", vec![("src/a", "src/d")]),
                    ("m1", vec![own]),
                ],
                [&d[..], &c].concat(),
                vec![],
            ),
            (
                "and wrote another there by a commit after it",
                vec![
                    ("v", vec![("src/a", "src/d")]),
                    ("w", vec![("", "src/a")]),
                    ("m1", vec![("", "src/d")]),
                ],
                [&d[..], &c].concat(),
                a.clone(),
            ),
            (
                "no later piece moved anything",
                vec![("u", vec![own]), ("m1", vec![own])],
                had.clone(),
                vec![],
            ),
            (
                "another moved one before the main line took the run, and wrote another there",
                vec![
                    ("x", vec![("src/c", "src/d"), ("", "src/c")]),
                    ("m1", vec![own]),
                ],
                [&a[..], &d].concat(),
                c.clone(),
            ),
            (
                "another moved one since",
                vec![("m1", vec![own]), ("m2", vec![("src/c", "src/d")])],
                [&a[..], &d].concat(),
                vec![],
            ),
        ];
        for (case, touched, now, other) in cases {
            let line = LineSeen {
                brought: vec![("t", "m1"), ("u", "m1"), ("w", "m1")],
                history: vec!["m0", "t", "u", "v", "w", "x", "m1", "m2"],
                beside: vec!["t", "u", "v", "w"],
                touched,
                ..LineSeen::default()
            };
            let events = [
                vec![began("r", "m0")],
                telling("r/t", ("parts", json!([])), Some("t")),
                tells_of("group", "r/u", &had, Some("u")),
                telling("r/w", ("parts", json!([])), Some("w")),
            ]
            .concat();
            let groups: Vec<&[&str]> = [&now[..], &other]
                .into_iter()
                .filter(|ids| !ids.is_empty())
                .collect();
            let graph = view_of_parts(&groups, &[], &[], &[]);
            let told = read(events, &line, Some(&graph), "community/1/0").unwrap();
            assert_eq!(told.get(1), Some(&fits([4, 4, 0])), "{case}: {told:?}");
        }
    }

    /// The writer of the run `run` whose tree holds `landed`, pieces of it with what each renamed, the latest first, and
    /// that renamed nothing itself.
    fn after_pieces(run: &str, landed: &[(&str, &[(&str, &str)])]) -> Writer {
        let renames = |by: Option<&str>, files: &[(&str, &str)]| {
            let files = files.iter();
            Renames {
                by: by.map(str::to_string),
                files: files
                    .map(|(was, now)| (was.to_string(), now.to_string()))
                    .collect(),
            }
        };
        let landed = landed.iter().map(|(by, files)| renames(Some(by), files));
        let steps = iter::once(renames(None, &[])).chain(landed);
        Writer {
            run: run.to_string(),
            renamed: Some(steps.chain([renames(None, &[])]).collect()),
            ..Writer::default()
        }
    }

    /// A piece of another run that only shares its name with one of the writer's own is not that one: a file the
    /// writer's run moved counts for its account by its new name, whatever stands at the old path.
    #[test]
    fn a_piece_of_another_run_is_none_of_the_writers_own() {
        let was: &[&str] = &["src/a.rs", "src/a.rs::f", "src/b.rs", "src/b.rs::g"];
        let now = [
            "src/c.rs",
            "src/c.rs::f",
            "src/b.rs",
            "src/b.rs::g",
            "src/b.rs::h",
        ];
        let over = Over {
            stamped: view_of_parts(&[was], &[], &[], &[]),
            now: view_of_parts(&[&now], &[], &[], &["src/a.rs", "src/a.rs::f"]),
        };
        let tree = Tree {
            view: &over,
            own: Some(over.now.groupings().clone()),
        };
        let events = [
            vec![began("r", "m0")],
            tells_of("group", "r/u", was, Some("a")),
        ]
        .concat();
        let (log, line) = (log(events), line());
        let accounts = PartAccounts::read(&log, STREAM, &line).unwrap().unwrap();
        let writer = after_pieces("s", &[("u", &[("src/a.rs", "src/c.rs")])]);
        let given = accounts.known(Some(&tree), &writer, &["src/b.rs"]);
        let given: Vec<_> = given.into_iter().map(|(_, lines)| brief(lines)).collect();
        assert_eq!(given, [[account(PART_STANDS, "r/u"), fits([4, 4, 1])]]);
    }

    /// A writer of a run is given what an earlier piece of it told of a group once it had moved one of its files, by
    /// that piece's names for it, whatever stands at the old path; and once alone, by the number the graph has for
    /// the group as it was before the run, not with the account that one replaced.
    #[test]
    fn a_writer_is_given_the_account_of_a_group_whose_file_its_run_moved() {
        let was: &[&str] = &["src/a.rs", "src/a.rs::f", "src/b.rs", "src/b.rs::g"];
        let moved: &[&str] = &["src/c.rs", "src/c.rs::f", "src/b.rs", "src/b.rs::g"];
        let replaced = [moved, &["src/a.rs", "src/a.rs::f"]].concat();
        let on = ["src/d.rs", "src/d.rs::f", "src/b.rs", "src/b.rs::g"];
        let (a, c, d) = ("src/a.rs", "src/c.rs", "src/d.rs");
        // (the case, the members the piece told of, what each step to the writer's tree renamed since, the group in
        // that tree, the file the writer has, how the account fits)
        type Ids<'i> = &'i [&'i str];
        type Case<'c> = (
            &'c str,
            Ids<'c>,
            &'c [(&'c str, &'c str)],
            Ids<'c>,
            &'c str,
            [usize; 3],
        );
        let cases: [Case; 3] = [
            ("moved", moved, &[], moved, c, [4, 4, 0]),
            (
                "moved, another in its place",
                &replaced,
                &[],
                &replaced,
                a,
                [6, 6, 0],
            ),
            ("moved, and on since", moved, &[(c, d)], &on, d, [4, 4, 0]),
        ];
        for (case, members, since, now, file, fit) in cases {
            let writer = after_pieces("s", &[("v", since), ("u", &[(a, c)])]);
            let events = [
                vec![began("r", "m0"), began("s", "m1")],
                tells_of("group", "r/before", was, Some("a")),
                tells_of("group", "s/u", members, Some("b")),
            ]
            .concat();
            let line = LineSeen {
                moved: vec![(["b", "main"], vec![(c, a)])],
                ..line()
            };
            let log = log(events);
            let accounts = PartAccounts::read(&log, STREAM, &line).unwrap().unwrap();
            let over = Over {
                stamped: view_of_parts(&[was], &[], &[], &[]),
                now: view_of_parts(&[now], &[], &[], &[]),
            };
            let tree = Tree {
                view: &over,
                own: Some(over.now.groupings().clone()),
            };
            let given = accounts.known(Some(&tree), &writer, &[file]);
            let given: Vec<_> = (given.into_iter())
                .map(|(part, lines)| (part, brief(lines)))
                .collect();
            let slots = [("of", "group"), ("id", "community/1/0"), ("name", a)];
            let lines = vec![account(PART_STANDS, "s/u"), fits(fit)];
            assert_eq!(given, [(fill(PART_NAMED, &slots), lines)], "{case}");
        }
    }

    /// Of the accounts that are one part's own, the latest on the main line stands, as a file's does: one
    /// that is not there is pending, one before it is replaced, and where nothing tells the order each may
    /// be the latest; so for the system, every account of which is its own.
    #[test]
    fn the_latest_account_of_a_part_on_the_main_line_stands() {
        let members = ["src/a.rs", "src/a.rs::f"];
        let none = || PART_NOT_RECORDED.to_string();
        let unseen = || fill(PART_UNSEEN, &[("unit", "u"), ("run", "r")]);
        let untold = || PART_FILES_UNTOLD.to_string();
        // (the case, the commits that brought the two, the runs whose landing is on record with no commit that
        // brought its piece, what is told first, how many files changed where one stands, what is told then)
        let cases = [
            (
                "neither landed",
                vec![],
                vec![],
                vec![none()],
                None,
                vec![account(PART_PENDING, "s/w"), account(PART_PENDING, "r/u")],
            ),
            (
                "the first landed",
                vec![("a", "m1")],
                vec![],
                vec![account(PART_STANDS, "r/u")],
                Some(changed([0, 1])),
                vec![account(PART_PENDING, "s/w")],
            ),
            (
                "both landed, the second later",
                vec![("a", "m1"), ("b", "m2")],
                vec![],
                vec![account(PART_STANDS, "s/w"), unseen()],
                Some(changed([0, 1])),
                vec![account(PART_REPLACED, "r/u")],
            ),
            (
                "the first was there by a commit that may not have brought it",
                vec![],
                vec!["r"],
                vec![account(PART_STANDS, "r/u")],
                Some(untold()),
                vec![account(PART_PENDING, "s/w")],
            ),
            (
                "nothing tells which is the later",
                vec![],
                vec!["r", "s"],
                vec![
                    PART_CANNOT_TELL.to_string(),
                    account(PART_UNORDERED, "s/w"),
                    account(PART_UNORDERED, "r/u"),
                ],
                None,
                vec![],
            ),
        ];
        let graph = view_of_parts(&[&members], &[&members], &[], &[]);
        for (case, brought, by_hand, first, files, then) in cases {
            for (of, id, members) in [
                ("group", "community/1/0", &members[..]),
                ("concept", "concept/1/0", &members),
                ("system", ".", &[]),
            ] {
                let mut events = [
                    vec![began("r", "m0"), began("s", "m0")],
                    tells_of(of, "r/u", members, Some("a")),
                    tells_of(of, "s/w", members, Some("b")),
                ]
                .concat();
                events.extend(by_hand.iter().map(|run| landing(run, "m3", &[])));
                let line = LineSeen {
                    brought: brought.clone(),
                    ..line()
                };
                let fits = (of != "system" && files.is_some()).then(|| fits([2, 2, 0]));
                let stands = fits.into_iter().chain(files.clone()).collect();
                let expected = [first.clone(), stands, then.clone()].concat();
                let told = read(events, &line, Some(&graph), id);
                assert_eq!(told, Some(expected), "{of}: {case}");
            }
        }
    }

    /// A piece that landed having changed nothing is where the work it landed on is: the last before it in its
    /// run that stands, or, where there is none, what its run began with; and so is its account. It is later
    /// than what the commit its run began at brought, and than that of another such piece of a run that began
    /// there where its writer was given that one.
    #[test]
    fn the_account_of_a_piece_that_changed_nothing_is_where_what_it_landed_on_is() {
        let tells = |named: &str, given: Option<&str>, tip: &str| {
            let given = given.map_or(json!("none"), over);
            let told = json!([{"of": "system", "account": named, "over": given}]);
            telling(named, ("parts", told), Some(tip))
        };
        let on_an_item = RunStarted {
            run: "r".to_string(),
            base: "rigger/item/x".to_string(),
            base_tip: "m0".to_string(),
            ..RunStarted::default()
        };
        let on_an_item = of("r", on_an_item.to_event().unwrap());
        let (not_recorded, cannot_tell) = (PART_NOT_RECORDED, PART_CANNOT_TELL);
        // (the case, the runs that began, the commits that brought work, what each piece tells, the landings on
        // record, what is told: that none stands, or each account as it is called and whose it is)
        let cases = [
            (
                "after work that is there",
                vec![began("r", "m0")],
                vec![("a", "m1")],
                vec![tells("r/u", None, "a"), tells("r/w", Some("r/u"), "")],
                vec![],
                (None, vec![(PART_STANDS, "r/w"), (PART_REPLACED, "r/u")]),
            ),
            (
                "after work that is not",
                vec![began("r", "m0")],
                vec![],
                vec![tells("r/u", None, "a"), tells("r/w", Some("r/u"), "")],
                vec![],
                (
                    Some(not_recorded),
                    vec![(PART_PENDING, "r/w"), (PART_PENDING, "r/u")],
                ),
            ),
            (
                "after work that is there and other work that is not",
                vec![began("r", "m0")],
                vec![("a", "m1")],
                vec![
                    tells("r/u", None, "a"),
                    tells("r/v", Some("r/u"), "b"),
                    tells("r/w", Some("r/v"), ""),
                ],
                vec![],
                (
                    None,
                    vec![
                        (PART_STANDS, "r/u"),
                        (PART_PENDING, "r/w"),
                        (PART_PENDING, "r/v"),
                    ],
                ),
            ),
            (
                "after work a landing on record names",
                vec![began("r", "m0")],
                vec![],
                vec![tells("r/u", None, "a"), tells("r/w", Some("r/u"), "")],
                vec![landing("r", "m3", &[["u", "m2"]])],
                (None, vec![(PART_STANDS, "r/w"), (PART_REPLACED, "r/u")]),
            ),
            (
                "after another that changed nothing",
                vec![began("r", "m0")],
                vec![("a", "m1")],
                vec![
                    tells("r/u", None, "a"),
                    tells("r/v", None, ""),
                    tells("r/w", None, ""),
                ],
                vec![],
                (
                    None,
                    vec![
                        (PART_STANDS, "r/w"),
                        (PART_REPLACED, "r/v"),
                        (PART_REPLACED, "r/u"),
                    ],
                ),
            ),
            (
                "alone in its run",
                vec![began("r", "m0")],
                vec![],
                vec![tells("r/w", None, "")],
                vec![],
                (None, vec![(PART_STANDS, "r/w")]),
            ),
            (
                "before work that is there",
                vec![began("r", "m0")],
                vec![("a", "m1")],
                vec![tells("r/w", None, ""), tells("r/u", None, "a")],
                vec![],
                (None, vec![(PART_STANDS, "r/u"), (PART_REPLACED, "r/w")]),
            ),
            (
                "of a run that began at the squash or the merge that brought another's",
                vec![began("r", "m0"), began("s", "m1")],
                vec![("a", "m1")],
                vec![tells("r/u", None, "a"), tells("s/w", None, "")],
                vec![],
                (None, vec![(PART_STANDS, "s/w"), (PART_REPLACED, "r/u")]),
            ),
            (
                "of a run that began at the very commit another's landed as",
                vec![began("r", "m0"), began("s", "m1")],
                vec![("m1", "m1")],
                vec![tells("r/u", None, "m1"), tells("s/w", None, "")],
                vec![],
                (None, vec![(PART_STANDS, "s/w"), (PART_REPLACED, "r/u")]),
            ),
            (
                "of two runs that began at one commit, the second given the first's",
                vec![began("r", "m1"), began("s", "m1")],
                vec![],
                vec![tells("r/u", None, ""), tells("s/w", Some("r/u"), "")],
                vec![],
                (None, vec![(PART_STANDS, "s/w"), (PART_REPLACED, "r/u")]),
            ),
            (
                "of two runs that began at one commit, neither given the other's",
                vec![began("r", "m1"), began("s", "m1")],
                vec![],
                vec![tells("r/u", None, ""), tells("s/w", None, "")],
                vec![],
                (
                    Some(cannot_tell),
                    vec![(PART_UNORDERED, "s/w"), (PART_UNORDERED, "r/u")],
                ),
            ),
            (
                "of a run that began with what the main line does not hold",
                vec![began("r", "ahead")],
                vec![],
                vec![tells("r/w", None, "")],
                vec![],
                (Some(not_recorded), vec![(PART_PENDING, "r/w")]),
            ),
            (
                "of such a run, whose landing is on record",
                vec![began("r", "ahead")],
                vec![],
                vec![tells("r/w", None, "")],
                vec![landing("r", "m3", &[])],
                (None, vec![(PART_STANDS, "r/w")]),
            ),
            (
                "of a run that began at a commit this clone lacks",
                vec![began("r", "gone")],
                vec![],
                vec![tells("r/w", None, "")],
                vec![],
                (Some(cannot_tell), vec![(PART_UNORDERED, "r/w")]),
            ),
            (
                "of a run on an item",
                vec![on_an_item],
                vec![],
                vec![tells("r/w", None, "")],
                vec![],
                (Some(not_recorded), vec![(PART_PENDING, "r/w")]),
            ),
        ];
        for (case, runs, brought, pieces, landings, (none, each)) in cases {
            let line = LineSeen {
                brought,
                history: vec![
                    "m0",
                    "a",
                    "m1",
                    "m2",
                    "m3",
                    "main",
                    "rigger/item/x",
                    "ahead",
                ],
                ..LineSeen::default()
            };
            let events = [runs, pieces.concat(), landings].concat();
            let mut told = read(events, &line, None, ".").unwrap();
            told.retain(|line| !line.starts_with(' '));
            let each = each.iter().map(|(called, whose)| account(called, whose));
            let expected: Vec<String> = none.map(str::to_string).into_iter().chain(each).collect();
            assert_eq!(told, expected, "{case}");
        }
    }

    /// A part no account is the own of reads "not recorded" and lists each that had one of its members, the
    /// newest told first: as an earlier one, or as pending where it is not on the main line, by how many of
    /// its members are here; and one whose members could not be read for the part that holds the member it
    /// names, by the name that has now. One that has an account lists none of them.
    #[test]
    fn a_part_of_no_account_lists_those_that_had_a_member_of_it() {
        let many = |file: &str| -> Vec<String> {
            let mut ids = vec![file.to_string()];
            ids.extend((1..5).map(|n| format!("{file}::f{n}")));
            ids
        };
        let (one, two, far) = (many("src/one.rs"), many("src/two.rs"), many("src/far.rs"));
        let ids = |each: &[&[String]]| -> Vec<&'static str> {
            let ids = each.concat().into_iter().map(|id| &*id.leak());
            ids.collect()
        };
        let halves = entry("group", "x", &ids(&[&one, &two]));
        let unread = |of: &str, member: &str| json!({"of": of, "member": member, "account": "x", "members": "could not be read"});
        let first = json!([
            halves,
            unread("group", "src/old.rs::f2"),
            unread("concept", "src/one.rs"),
            entry("group", "x", &["src/new.rs"]),
        ]);
        let second = [ids(&[&two, &far]), vec!["src/new.rs"]].concat();
        let second = entry("group", "x", &second);
        let events = [
            vec![began("r", "m0"), began("s", "m0")],
            telling("r/u", ("parts", first), Some("a")),
            telling("s/w", ("parts", json!([second])), None),
        ]
        .concat();
        let line = LineSeen {
            touched: vec![("m2", vec![("src/old.rs", "src/two.rs")])],
            ..line()
        };
        let (ones, twos, fars) = (ids(&[&one]), ids(&[&two]), ids(&[&far]));
        let (doc, other) = (["docs/one.md", "src/one.rs"], ["docs/two.md"]);
        let old = ["src/old.rs", "src/old.rs::f2"];
        let groups = [&ones[..], &twos, &fars, &old, &["src/new.rs"]];
        let graph = view_of_parts(
            &groups,
            &[&doc, &other],
            &[("docs/one.md", "src/one.rs")],
            &[],
        );
        let unread = |of: &str, member: &str, address: &str| {
            let slots = [
                ("account", PART_EARLIER),
                ("part", &*with(of, member)),
                ("address", address),
            ];
            fill(PART_BEFORE_UNREAD, &slots)
        };
        let split = || {
            let part = with("group", "src/one.rs");
            before(PART_EARLIER, &part, [5, 10], "account:r/u/1")
        };
        let pending = || {
            let part = with("group", "src/two.rs");
            before(PART_PENDING, &part, [5, 11], "account:s/w/1")
        };
        // (the part asked for, what it lists)
        let cases = [
            ("community/1/0", vec![split()]),
            (
                "community/1/1",
                vec![
                    pending(),
                    split(),
                    unread("group", "src/old.rs::f2", "account:r/u/2"),
                ],
            ),
            ("community/1/2", vec![pending()]),
            ("community/1/3", vec![]),
            (
                "concept/1/0",
                vec![unread("concept", "src/one.rs", "account:r/u/3")],
            ),
            ("concept/1/1", vec![]),
            (".", vec![]),
        ];
        for (id, listed) in cases {
            let expected = [vec![PART_NOT_RECORDED.to_string()], listed].concat();
            let told = read(events.clone(), &line, Some(&graph), id);
            assert_eq!(told, Some(expected), "{id}");
        }
        let its_own = vec![account(PART_STANDS, "x"), fits([1, 1, 0]), changed([0, 1])];
        let told = read(events, &line, Some(&graph), "community/1/4");
        assert_eq!(told, Some(its_own), "one that has an account");
    }

    /// What is asked for is a part by its id, the system by `.`, or an account by its address, which reads
    /// whole with what it was written for, whether or not the graph can be read; and nothing by any other
    /// name.
    #[test]
    fn a_part_is_asked_for_by_its_id_and_an_account_by_its_address() {
        let members = ["src/a.rs", "src/b.rs", "src/c.rs"];
        let parts = json!([
            entry("group", "the group's", &members),
            {"of": "concept", "member": "docs/a.md", "account": "the concept's", "members": "could not be read"},
            entry("system", "the system's", &[]),
        ]);
        let events = [
            vec![began("r", "m0"), began("s", "m0"), began("lost", "m0")],
            telling("r/u", ("parts", parts), Some("a")),
            tells_of("system", "s/w", &[], None),
            tells_of("system", "lost/v", &[], Some("b")),
        ]
        .concat();
        let line = LineSeen {
            fails_on: vec!["lost"],
            ..line()
        };
        let graph = view_of_parts(&[&["src/z.rs"]], &[], &[], &[]);
        let part = with("group", "src/a.rs");
        let written = fill(PART_WRITTEN_FOR, &[("part", &part), ("written", "3")]);
        let part = with("concept", "docs/a.md");
        let unread = fill(PART_WRITTEN_FOR_UNREAD, &[("part", &part)]);
        let of = |called: &str, words: &str, more: Vec<String>| {
            Some([vec![account(called, words)], more].concat())
        };
        // (what is asked for, what is told of it)
        let cases = [
            (
                "account:r/u/1",
                of(PART_STANDS, "the group's", vec![written]),
            ),
            (
                "account:r/u/2",
                of(PART_STANDS, "the concept's", vec![unread]),
            ),
            ("account:r/u/3", of(PART_STANDS, "the system's", vec![])),
            ("account:s/w/1", of(PART_PENDING, "s/w", vec![])),
            ("account:lost/v/1", of(PART_UNORDERED, "lost/v", vec![])),
            ("account:r/u/0", None),
            ("account:r/u/4", None),
            ("account:r/w/1", None),
            ("account:s/u/1", None),
            ("account:r/u/one", None),
            ("account:r/u", None),
            ("account:r", None),
            ("r/u/1", None),
            ("community/1/1", None),
            ("src/z.rs", None),
        ];
        for (asked, told) in cases {
            for graph in [Some(&graph), None] {
                assert_eq!(read(events.clone(), &line, graph, asked), told, "{asked}");
            }
        }
        let none = vec![PART_NOT_RECORDED.to_string()];
        let of_the_group = |graph| read(events.clone(), &line, graph, "community/1/0");
        assert_eq!(of_the_group(Some(&graph)), Some(none));
        assert_eq!(of_the_group(None), None, "no graph has a group of that id");
        let alone = tells_of("system", "r/u", &[], Some("a"));
        let alone = [vec![began("r", "m0")], alone].concat();
        let of_the_system = |graph| read(alone.clone(), &line, graph, ".").unwrap();
        assert_eq!(of_the_system(Some(&graph))[1], changed([0, 1]));
        assert_eq!(of_the_system(None)[1], PART_FILES_UNTOLD);
    }

    /// How many files of a part changed are those of it that a commit of the main line changed after the one
    /// that brought the account: each once, by the name it has, and a renamed one too.
    #[test]
    fn the_files_of_a_part_that_changed_since_are_counted_once_each() {
        let members = [
            "src/a.rs",
            "src/a.rs::f",
            "src/b.rs",
            "docs/c.md",
            "docs/c.md#why",
        ];
        let (a, b, c) = (("", "src/a.rs"), ("", "src/b.rs"), ("", "docs/c.md"));
        // (the case, what each commit changed, how many files of the part, and of the system)
        let cases = [
            ("nothing", vec![], 0, 0),
            (
                "before it, and with it",
                vec![("a", vec![a]), ("m1", vec![b])],
                0,
                0,
            ),
            ("the commit right after", vec![("m2", vec![a])], 1, 1),
            ("one twice", vec![("m2", vec![a]), ("m4", vec![a])], 1, 1),
            ("each", vec![("m2", vec![a, b]), ("m3", vec![c])], 3, 3),
            (
                "one of another part",
                vec![("m2", vec![("", "src/z.rs")])],
                0,
                1,
            ),
            (
                "one that is gone",
                vec![("m2", vec![("", "src/gone.rs")])],
                0,
                0,
            ),
            (
                "one renamed, by either name",
                vec![
                    ("m2", vec![("src/old.rs", "src/b.rs")]),
                    ("m3", vec![("src/a.rs", "src/new.rs")]),
                ],
                2,
                2,
            ),
        ];
        let graph = view_of_parts(&[&["src/z.rs"]], &[&members], &[], &["src/y.rs"]);
        for (case, touched, of_it, of_all) in cases {
            let line = LineSeen { touched, ..line() };
            for (of, id, members, expected) in [
                ("concept", "concept/1/0", &members[..], changed([of_it, 3])),
                ("system", ".", &[], changed([of_all, 5])),
            ] {
                let told = tells_of(of, "r/u", members, Some("a"));
                let events = [vec![began("r", "m0")], told].concat();
                let told = read(events, &line, Some(&graph), id).unwrap();
                assert_eq!(told.last(), Some(&expected), "{of}: {case}");
            }
        }
    }

    /// A member is in the part that holds it; a file of code is in every concept that cites it or a line of
    /// it, and a document, a comment or a definition in the one that holds it. What the graph holds in no
    /// part, and a test, which it puts in none, is in none.
    #[test]
    fn a_file_of_code_is_in_each_concept_that_cites_it() {
        let groups: [&[&str]; 2] = [&["src/a.rs", "src/a.rs::f"], &["src/b.rs"]];
        let concepts: [&[&str]; 3] = [
            &["docs/a.md", "src/a.rs", "src/a.rs::f"],
            &["docs/b.md", "src/a.rs:3", "src/b.rs"],
            &["docs/c.md", "src/c.rs#L2"],
        ];
        let cites = [
            ("docs/a.md", "src/a.rs"),
            ("docs/a.md", "src/a.rs::f"),
            ("docs/b.md", "src/a.rs:3"),
            ("docs/b.md", "src/b.rs"),
            ("docs/b.md", "docs/a.md"),
            ("docs/b.md", "tests/a.rs"),
            ("src/c.rs#L2", "src/b.rs"),
        ];
        let others = ["tests/a.rs", "src/c.rs", "src/c.rs::h"];
        let view = view_of_parts(&groups, &concepts, &cites, &others);
        let graph = Parts::of(&view);
        // (the ids, the parts they are in)
        let cases = [
            (
                vec!["src/a.rs"],
                vec!["community/1/0", "concept/1/0", "concept/1/1"],
            ),
            (vec!["src/a.rs::f"], vec!["community/1/0", "concept/1/0"]),
            (vec!["src/a.rs:3"], vec!["concept/1/1"]),
            (
                vec!["src/b.rs"],
                vec!["community/1/1", "concept/1/1", "concept/1/2"],
            ),
            (
                vec!["src/b.rs", "src/a.rs::f", "src/a.rs"],
                vec![
                    "community/1/0",
                    "community/1/1",
                    "concept/1/0",
                    "concept/1/1",
                    "concept/1/2",
                ],
            ),
            (vec!["docs/a.md"], vec!["concept/1/0"]),
            (vec!["src/c.rs#L2"], vec!["concept/1/2"]),
            (vec!["src/c.rs"], vec![]),
            (vec!["tests/a.rs"], vec![]),
            (vec!["src/gone.rs"], vec![]),
            (vec![], vec![]),
        ];
        for (ids, parts) in cases {
            let around = graph.around(&ids);
            let around: Vec<&str> = (around.iter())
                .map(|part| &*part.cluster.expect("a group or a concept").id)
                .collect();
            assert_eq!(around, parts, "{ids:?}");
        }
        let part = graph.around(&["src/b.rs"]).remove(0);
        let slots = [
            ("of", "group"),
            ("id", "community/1/1"),
            ("name", "src/b.rs"),
        ];
        assert_eq!(part.named(), fill(PART_NAMED, &slots));
    }

    /// A writer of the run `run` whose tree renamed `files` by its own work, each its path before and after.
    fn writer(run: &str, files: &[(&str, &str)]) -> Writer {
        let files = files.iter();
        let files = files.map(|(was, now)| (was.to_string(), now.to_string()));
        let own = Renames {
            by: None,
            files: files.collect(),
        };
        let began = Renames {
            by: None,
            files: Vec::new(),
        };
        Writer {
            run: run.to_string(),
            renamed: Some(vec![own, began]),
            ..Writer::default()
        }
    }

    /// The same of a run that began at the commit `at`, on `main`, and whose tree renamed nothing.
    fn writer_since(at: &str) -> Writer {
        Writer {
            began: Some(("main".to_string(), at.to_string())),
            ..writer("another", &[])
        }
    }

    /// WHAT IS RECORDED with each account of a part: the members the writer's graph has in the part that holds
    /// the member it names, by the name its tree has for that alone, and which account
    /// of that part exists for it, or the owner's correction; where the graph cannot be read, that they could not
    /// be, and which existed only where there is none of any part of that kind. One that names a member of none, or of several, and
    /// two of one part are refused.
    #[test]
    fn the_members_and_the_account_that_existed_are_told_for_each_part_named() {
        let groups: [&[&str]; 2] = [&["src/a.rs", "src/a.rs::f"], &["src/b.rs"]];
        let concepts: [&[&str]; 2] = [&["docs/a.md", "src/a.rs"], &["docs/b.md", "src/a.rs:3"]];
        let cites = [("docs/a.md", "src/a.rs"), ("docs/b.md", "src/a.rs:3")];
        let view = view_of_parts(&groups, &concepts, &cites, &["src/loose.rs"]);
        let graph = Parts::of(&view);
        let said = |of: PartKind, member: &str| PartAnswer {
            of,
            member: member.to_string(),
            says: Says::Account("x".to_string()),
            over: Existed::Untold,
            correction: None,
            members: None,
        };
        let group = |member: &str| said(PartKind::Group, member);
        let concept = |member: &str| said(PartKind::Concept, member);
        let system = || said(PartKind::System, "");
        let told = |ids: &[&str], over: Existed| {
            let ids = ids.iter().map(|id| id.to_string()).collect();
            (Some(ids), over)
        };
        let of = |named: &str| serde_json::from_value::<Existed>(over(named)).unwrap();
        let his = |id: &str| Existed::Correction(id.to_string());
        let earlier = [
            vec![began("r", "m0")],
            telling(
                "r/u",
                (
                    "parts",
                    json!([entry("group", "x", groups[0]), entry("system", "x", &[])]),
                ),
                Some("a"),
            ),
        ]
        .concat();
        let another = || writer("another", &[("src/a.rs", "src/new.rs")]);
        let untold = || Writer {
            run: "another".to_string(),
            ..Writer::default()
        };
        let none = Vec::new;
        let refused =
            |at: &str, why: &str| Err(fill(ACCOUNT_REFUSED_PART, &[("at", at), ("why", why)]));
        let in_none = |member: &str, of: &str| {
            fill(ACCOUNT_REFUSED_IN_NONE, &[("member", member), ("of", of)])
        };
        let several = [("member", "src/a.rs"), ("parts", "docs/a.md, docs/b.md")];
        let several = fill(ACCOUNT_REFUSED_IN_SEVERAL, &several);
        let of_a = || told(groups[0], of("r/u"));
        // (the case, what was told before, the writer, whether the graph can be read, what the writer tells of,
        // what is recorded with each or why it is refused)
        let cases = [
            ("none told of", none(), another(), true, vec![], Ok(vec![])),
            (
                "each, where none was",
                none(),
                another(),
                true,
                vec![system(), group("src/b.rs"), concept("docs/b.md")],
                Ok(vec![
                    (None, Existed::None),
                    told(groups[1], Existed::None),
                    told(concepts[1], Existed::None),
                ]),
            ),
            (
                "each, where a group and the system had one",
                earlier.clone(),
                another(),
                true,
                vec![
                    group("src/a.rs::f"),
                    group("src/b.rs"),
                    concept("docs/a.md"),
                    system(),
                ],
                Ok(vec![
                    of_a(),
                    told(groups[1], Existed::None),
                    told(concepts[0], Existed::None),
                    (None, of("r/u")),
                ]),
            ),
            (
                "by a name the writer's tree has no more",
                earlier.clone(),
                writer("another", &[("src/was.rs", "src/a.rs")]),
                true,
                vec![group("src/was.rs::f")],
                refused("0", &in_none("src/was.rs::f", "group")),
            ),
            (
                "the renames of the writer's tree cannot be told",
                earlier.clone(),
                untold(),
                true,
                vec![
                    group("src/a.rs"),
                    group("src/b.rs"),
                    concept("docs/a.md"),
                    system(),
                ],
                Ok(vec![
                    of_a(),
                    told(groups[1], Existed::Untold),
                    told(concepts[0], Existed::None),
                    (None, of("r/u")),
                ]),
            ),
            (
                "the graph cannot be read",
                earlier.clone(),
                another(),
                false,
                vec![group("src/a.rs"), concept("anything"), system()],
                Ok(vec![
                    (None, Existed::Untold),
                    (None, Existed::None),
                    (None, of("r/u")),
                ]),
            ),
            (
                "each, where the owner corrected a group and the system",
                [
                    earlier.clone(),
                    vec![
                        corrects("one", "group", groups[0], "m1"),
                        corrects("two", "system", &[], "m1"),
                    ],
                ]
                .concat(),
                another(),
                true,
                vec![group("src/a.rs::f"), group("src/b.rs"), system()],
                Ok(vec![
                    told(groups[0], his("one")),
                    told(groups[1], Existed::None),
                    (None, his("two")),
                ]),
            ),
            (
                "the graph cannot be read, where the owner corrected a group",
                vec![corrects("one", "group", groups[0], "m1")],
                another(),
                false,
                vec![group("src/a.rs"), concept("anything"), system()],
                Ok(vec![
                    (None, Existed::Untold),
                    (None, Existed::None),
                    (None, Existed::None),
                ]),
            ),
            (
                "a member of no group",
                none(),
                another(),
                true,
                vec![system(), group("src/loose.rs")],
                refused("1", &in_none("src/loose.rs", "group")),
            ),
            (
                "a part's own id",
                none(),
                another(),
                true,
                vec![concept("concept/1/0")],
                refused("0", &in_none("concept/1/0", "concept")),
            ),
            (
                "a file several concepts cite",
                none(),
                another(),
                true,
                vec![concept("src/a.rs")],
                refused("0", &several),
            ),
            (
                "two members of one group",
                none(),
                another(),
                true,
                vec![group("src/a.rs"), group("src/b.rs"), group("src/a.rs::f")],
                refused("2", ACCOUNT_REFUSED_TWICE),
            ),
        ];
        for (case, before, writer, can_be_read, tells, expected) in cases {
            let log = log(before);
            let graph = can_be_read.then_some(&graph);
            let told = recorded(&log, STREAM, &line(), &writer, graph, &tells).unwrap();
            let told = told.map(|each| -> Vec<(Option<Vec<String>>, Existed)> {
                let each = each.into_iter();
                each.map(|(members, exists)| (members, exists.existed()))
                    .collect()
            });
            assert_eq!(told, expected, "{case}");
        }
    }

    /// WHAT A WRITER IS GIVEN of the parts its files are in: of the system, each group and each concept, in
    /// that order, the account that exists for it, its own run's last before the one on the main line, with
    /// how many members it was written for; those that have none left out, and the system's alone where the
    /// graph cannot be read.
    #[test]
    fn a_writer_is_given_the_accounts_of_the_parts_its_files_are_in() {
        let groups: [&[&str]; 2] = [&["src/a.rs", "src/a.rs::f"], &["src/b.rs"]];
        let concepts: [&[&str]; 2] = [&["docs/a.md", "src/a.rs"], &["docs/b.md", "src/a.rs:3"]];
        let cites = [("docs/a.md", "src/a.rs"), ("docs/b.md", "src/a.rs:3")];
        let view = view_of_parts(&groups, &concepts, &cites, &[]);
        let tree = Tree::of_view(&view);
        let parts = json!([
            entry("concept", "the concept's", concepts[1]),
            entry("group", "the group's", groups[0]),
            entry("system", "the system's", &[]),
            entry("group", "the other's", &["src/was.rs"]),
        ]);
        let events = [
            vec![began("r", "m0"), began("s", "m0")],
            telling("r/u", ("parts", parts), Some("a")),
            tells_of("group", "s/w", groups[0], Some("b")),
        ]
        .concat();
        let line = line();
        let named = |of: &str, id: &str, name: &str| {
            fill(PART_NAMED, &[("of", of), ("id", id), ("name", name)])
        };
        let given = |words: &str, members: Option<[usize; 3]>| {
            let members = members.map(fits);
            Vec::from_iter([account(PART_STANDS, words)].into_iter().chain(members))
        };
        let system = (PART_SYSTEM.to_string(), given("the system's", None));
        let of_a = |words: &str| {
            let name = named("group", "community/1/0", "src/a.rs");
            (name, given(words, Some([2, 2, 0])))
        };
        let concept = (
            named("concept", "concept/1/1", "docs/b.md"),
            given("the concept's", Some([2, 2, 0])),
        );
        let other = (
            named("group", "community/1/1", "src/b.rs"),
            given("the other's", Some([1, 1, 0])),
        );
        let (known, a) = (["src/a.rs"], "src/a.rs");
        // (the case, the writer, whether the graph can be read, its files, what it is given)
        let cases = [
            (
                "another run's",
                writer("another", &[]),
                true,
                known.to_vec(),
                vec![system.clone(), of_a("the group's"), concept.clone()],
            ),
            (
                "one of the run whose piece wrote of the group since",
                writer("s", &[]),
                true,
                known.to_vec(),
                vec![system.clone(), of_a("s/w"), concept.clone()],
            ),
            (
                "the name its own work gave the file",
                writer("another", &[(a, "src/new.rs")]),
                true,
                vec!["src/new.rs"],
                vec![system.clone(), of_a("the group's"), concept],
            ),
            (
                "the name its own work gave a member of the group",
                writer("another", &[("src/was.rs", "src/b.rs")]),
                true,
                vec!["src/b.rs"],
                vec![system.clone(), other],
            ),
            (
                "a file in no part",
                writer("another", &[]),
                true,
                vec!["src/new.rs"],
                vec![system.clone()],
            ),
            (
                "the graph cannot be read",
                writer("another", &[]),
                false,
                known.to_vec(),
                vec![system],
            ),
        ];
        let log = log(events);
        let accounts = PartAccounts::read(&log, STREAM, &line).unwrap();
        let accounts = accounts.expect("some record tells of a part");
        for (case, writer, can_be_read, files, expected) in cases {
            let tree = can_be_read.then_some(&tree);
            let given = accounts.known(tree, &writer, &files).into_iter();
            let given: Vec<_> = given.map(|(part, lines)| (part, brief(lines))).collect();
            assert_eq!(given, expected, "{case}");
        }
    }

    /// The view of a writer's tree, `now`, over that of the commit its graph's groupings are of.
    struct Over {
        stamped: FactsView,
        now: FactsView,
    }

    impl CodeView for Over {
        fn stamp(&self) -> &Stamp {
            self.now.stamp()
        }
        fn files(&self) -> Box<dyn Iterator<Item = FileRef<'_>> + '_> {
            self.now.files()
        }
        fn file(&self, path: &str) -> Option<Cow<'_, FileFacts>> {
            self.now.file(path)
        }
        fn defs_named(&self, leaf: &str) -> Box<dyn Iterator<Item = DefRef<'_>> + '_> {
            self.now.defs_named(leaf)
        }
        fn mentions_named(&self, leaf: &str) -> Box<dyn Iterator<Item = MentionRef<'_>> + '_> {
            self.now.mentions_named(leaf)
        }
        fn groupings(&self) -> &Groupings {
            self.stamped.groupings()
        }
        fn stamped(&self) -> Option<&dyn CodeView> {
            Some(&self.stamped)
        }
    }

    /// WHAT A WRITER WHOSE TREE IS NOT THE COMMIT ITS GRAPH DESCRIBES IS GIVEN: the accounts of the parts its files
    /// are in by either, each once, called by the graph's own id where that has the part, and told of by how it
    /// fits the writer's tree where that has it; and of a file one of them lacks, those of the parts that hold
    /// what else an account was written for with it.
    #[test]
    fn a_writer_is_given_the_accounts_of_parts_its_own_tree_grew_made_and_cut() {
        let had: &[&str] = &["src/a.rs", "src/a.rs::f", "src/b.rs", "src/b.rs::g"];
        let more: &[&str] = &["src/new.rs", "src/new.rs::h"];
        let made: &[&str] = &["src/made.rs", "src/made.rs::m"];
        let gone: &[&str] = &["src/gone.rs", "src/gone.rs::i", "src/loose.rs"];
        let concept: &[&str] = &["docs/a.md", "src/a.rs"];
        let grown = [had, more].concat();
        let (with_gone, cut) = ([&grown, gone].concat(), [&had[..2], more].concat());
        let cites = [("docs/a.md", "src/a.rs")];
        let view =
            |groups: &[&[&str]]| view_of_parts(groups, &[concept], &cites, &["src/loose.rs"]);
        let stamped = || view(&[had]);
        let events = [
            vec![began("r", "m0"), began("s", "m0"), began("t", "m0")],
            tells_of("group", "r/u", had, Some("a")),
            tells_of("group", "s/grew", &grown, Some("b")),
            tells_of("group", "s/made", made, Some("c")),
            tells_of("group", "t/had", &with_gone, Some("d")),
            tells_of("concept", "t/doc", concept, Some("e")),
        ]
        .concat();
        let by_id = |words: &str, members| {
            let slots = [
                ("of", "group"),
                ("id", "community/1/0"),
                ("name", "src/a.rs"),
            ];
            let lines = vec![account(PART_STANDS, words), fits(members)];
            (fill(PART_NAMED, &slots), lines)
        };
        let by_name = |name: &str, words: &str, members| {
            let called = fill(PART_CALLED, &[("of", "group"), ("name", name)]);
            (called, vec![account(PART_STANDS, words), fits(members)])
        };
        // (the case, the groups of the writer's tree, its run, its files, what it is given)
        let cases = [
            (
                "its own work grew the group past what was written of",
                vec![&*grown],
                "q",
                vec!["src/a.rs"],
                vec![by_id("r/u", [4, 4, 0])],
            ),
            (
                "an earlier piece of its run did, and wrote of it",
                vec![&*grown, made],
                "s",
                vec!["src/a.rs"],
                vec![by_id("s/grew", [6, 6, 0])],
            ),
            (
                "by the file that piece added",
                vec![&*grown, made],
                "s",
                vec!["src/new.rs::h"],
                vec![by_id("s/grew", [6, 6, 0])],
            ),
            (
                "an earlier piece of its run made the group",
                vec![&*grown, made],
                "s",
                vec!["src/made.rs"],
                vec![by_name("src/made.rs", "s/made", [2, 2, 0])],
            ),
            (
                "its work deleted a file the graph has",
                vec![&cut],
                "s",
                vec!["src/b.rs"],
                vec![by_id("s/grew", [6, 4, 0])],
            ),
            (
                "its work deleted one neither has, which was in a group and not in the concept",
                vec![&*grown],
                "t",
                vec!["src/gone.rs"],
                vec![by_id("t/had", [9, 6, 0])],
            ),
            (
                "a file that is there and no more in the group, and one on no record",
                vec![&*grown],
                "t",
                vec!["src/loose.rs", "src/never.rs"],
                vec![],
            ),
        ];
        let (log, line) = (log(events), line());
        let accounts = PartAccounts::read(&log, STREAM, &line).unwrap();
        let accounts = accounts.expect("some record tells of a part");
        for (case, groups, run, files, expected) in cases {
            let over = Over {
                stamped: stamped(),
                now: view(&groups),
            };
            let tree = Tree {
                view: &over,
                own: Some(over.now.groupings().clone()),
            };
            let given = accounts.known(Some(&tree), &writer(run, &[]), &files);
            let given = given.into_iter();
            let given: Vec<_> = given.map(|(part, lines)| (part, brief(lines))).collect();
            assert_eq!(given, expected, "{case}");
        }
    }

    /// A group and a concept that one piece told of in the same words are each given, by how each fits the writer's
    /// own tree.
    #[test]
    fn a_group_and_a_concept_of_the_same_words_are_each_given() {
        let group: &[&str] = &["src/a.rs", "src/a.rs::f", "src/a.rs::g", "src/a.rs::h"];
        let concept: &[&str] = &[
            "docs/a.md",
            "src/a.rs",
            "src/a.rs:1",
            "src/a.rs:2",
            "src/a.rs:3",
        ];
        let cites = [("docs/a.md", "src/a.rs")];
        let view = |more: [&[&str]; 2]| {
            let [group, concept] = [[group, more[0]].concat(), [concept, more[1]].concat()];
            view_of_parts(&[&group], &[&concept], &cites, &[])
        };
        let over = Over {
            stamped: view([&[], &[]]),
            now: view([&["src/a.rs::i"], &["src/a.rs:4"]]),
        };
        let tree = Tree {
            view: &over,
            own: Some(over.now.groupings().clone()),
        };
        let parts = json!([
            entry("group", "both", group),
            entry("concept", "both", concept)
        ]);
        let events = [
            vec![began("r", "m0")],
            telling("r/u", ("parts", parts), Some("a")),
        ]
        .concat();
        let (log, line) = (log(events), line());
        let accounts = PartAccounts::read(&log, STREAM, &line).unwrap().unwrap();
        let given = accounts.known(Some(&tree), &writer("q", &[]), &["src/a.rs"]);
        let given = given.into_iter().map(|(_, lines)| brief(lines));
        let of_each = [[4, 4, 1], [5, 5, 1]];
        let expected = of_each.map(|members| vec![account(PART_STANDS, "both"), fits(members)]);
        assert_eq!(given.collect::<Vec<_>>(), expected);
    }

    /// THE PARTS OF A TREE are those its own code and documents make, whatever the graph it is read from holds;
    /// those a reader asks for by id are the graph's, of the commit it describes, by what that commit held.
    #[test]
    fn a_tree_has_its_own_parts_and_the_graph_those_of_its_commit() {
        let calls = |file: &str, each: [&str; 2]| {
            let defs = each.map(|name| (name, "function"));
            let [one, other] = each;
            planted_file(file, &defs, &[(one, other), (other, one)], &[])
        };
        let (kept, added) = (calls("src/a.rs", ["f", "g"]), calls("src/b.rs", ["h", "i"]));
        let of_a = ["src/a.rs", "src/a.rs::f", "src/a.rs::g"];
        let held = view_of_parts(&[&of_a], &[], &[], &[]).groupings().clone();
        let stamped = facts_view(vec![kept.clone()]).with_groupings(held);
        let same = Tree::of_view(&stamped).parts().around(&["src/a.rs"]).len();
        assert_eq!(same, 1, "the graph's own, of a tree that does not differ");
        let over = Over {
            stamped,
            now: facts_view(vec![kept, added]),
        };
        let tree = Tree::of_view(&over);
        // (the parts, the file, the members of the part that is in)
        let of_b = ["src/b.rs", "src/b.rs::h", "src/b.rs::i"];
        let cases: [(Parts, &str, &[&str]); 4] = [
            (tree.parts(), "src/a.rs", &of_a),
            (tree.parts(), "src/b.rs", &of_b),
            (Parts::of(&over), "src/a.rs", &of_a),
            (Parts::of(&over), "src/b.rs", &[]),
        ];
        for (parts, file, members) in cases {
            let around = parts.around(&[file]);
            let found = around.iter().filter_map(|part| part.cluster);
            let found: Vec<&String> = found.flat_map(|cluster| &cluster.members).collect();
            assert_eq!(found, members, "{file}");
        }
        assert_eq!(tree.parts().files_in(Part::SYSTEM).len(), 2);
        assert_eq!(Parts::of(&over).files_in(Part::SYSTEM).len(), 1);
    }

    /// Where no record tells of a part only the decisions are read for it, whatever they say of files.
    #[test]
    fn the_rest_of_the_record_is_read_only_where_a_decision_tells_of_a_part() {
        let typed = |types: &[&str], from, materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only: true,
            types: types.iter().map(|type_| type_.to_string()).collect(),
            materialized,
        };
        let of_files = [vec![began("q", "m0"), began("r", "m0")], tells("r/u", "a")].concat();
        let of_parts = [of_files.clone(), tells_of("system", "r/v", &[], Some("b"))].concat();
        let decisions = |many| typed(&[TYPE_DECISION_MADE], 0, many);
        // (the records, the reads that took)
        let cases = [
            (of_files, vec![decisions(1)]),
            (
                of_parts,
                vec![
                    decisions(2),
                    typed(&[TYPE_RUN_STARTED], 0, 2),
                    typed(&LIFE_TYPES, 1, 5),
                ],
            ),
        ];
        for (events, reads) in cases {
            let log = log(events);
            let counted = ReadCountingStore::new(&log);
            let line = line();
            let told = PartAccounts::read(&counted, STREAM, &line).unwrap();
            assert_eq!(told.is_some(), reads.len() > 1);
            assert_eq!(counted.reads(), reads);
        }
    }

    /// The owner's correction `id` of the part that is `of` and had `members`, its words its id, recorded with
    /// `main` at the commit `at`, where one is.
    fn corrects(id: &str, of: &str, members: &[&str], at: &str) -> Event {
        let mut account = json!({"of": "correction", "parts": [entry(of, id, members)]});
        if !at.is_empty() {
            account["base"] = json!("main");
            account["commit"] = json!(at);
        }
        let data = json!({"id": id, "summary": "s", "account": account});
        ev_value(TYPE_DECISION_MADE, data)
    }

    /// WHAT A RUN WROTE OVER THE OWNER'S WORDS on a part is told by what its writer called that, whichever part
    /// its members are in by now, unless he corrected that part again: one that had mostly the members the other
    /// had, each way, or the system.
    #[test]
    fn what_a_run_wrote_over_the_owners_words_on_a_part_is_told_till_he_corrects_that_again() {
        let had = ["src/a", "src/b", "src/c", "src/d", "src/e"];
        let others = ["src/a", "src/b", "src/c", "src/d", "src/f", "src/g"];
        // (the case, the part, the members it had, the part corrected since and those of that, whether it is told)
        let cases = [
            ("none since", "group", &had[..], None, true),
            ("itself", "group", &had, Some(("group", &had[..])), false),
            (
                "four of its five",
                "group",
                &had,
                Some(("group", &had[..4])),
                false,
            ),
            (
                "three of its five",
                "group",
                &had,
                Some(("group", &had[..3])),
                true,
            ),
            (
                "four and one more",
                "group",
                &had,
                Some(("group", &others[..5])),
                false,
            ),
            (
                "four and two more",
                "group",
                &had,
                Some(("group", &others)),
                true,
            ),
            (
                "a concept of its members",
                "group",
                &had,
                Some(("concept", &had)),
                true,
            ),
            (
                "a concept itself",
                "concept",
                &had,
                Some(("concept", &had)),
                false,
            ),
            ("the system", "group", &had, Some(("system", &[])), true),
            (
                "the system itself",
                "system",
                &[],
                Some(("system", &[])),
                false,
            ),
        ];
        for (case, kind, members, since, is_told) in cases {
            let mut wrote = entry(kind, "anew", members);
            wrote["over"] = json!({"correction": "one"});
            let wrote = telling("r/u", ("parts", json!([wrote])), Some("a"));
            let mut events = vec![corrects("one", kind, members, "m0"), began("r", "m0")];
            events.extend(wrote);
            events.extend(since.map(|(kind, members)| corrects("two", kind, members, "m0")));
            let run = records_of(&events, "r");
            let told = revised(&log(events), STREAM, &line(), &run).unwrap();
            let called = match members {
                [] => PART_SYSTEM.to_string(),
                [member, ..] => with(kind, member),
            };
            let expected = Revised {
                unit: "u".to_string(),
                part: called,
                owners: "one".to_string(),
                words: "anew".to_string(),
            };
            let expected: Vec<Revised> = is_told.then_some(expected).into_iter().collect();
            assert_eq!(told, expected, "{case}");
        }
    }

    /// THE OWNER'S CORRECTION OF A PART is that part's by the rule an account's members go by, under the names the
    /// main line gave their files since the commit it was recorded at; where git cannot tell, by those recorded;
    /// and one that fits no part is listed with the earlier accounts, by the id of its record. The system has
    /// its own, whatever it holds.
    #[test]
    fn a_correction_of_a_part_is_of_what_is_mostly_that() {
        let had = ["src/a", "src/a::f", "src/b", "src/b::g", "src/b::h"];
        let moved = ["src/c", "src/c::f", "src/b", "src/b::g", "src/b::h"];
        let renamed = || LineSeen {
            touched: vec![("m2", vec![("src/a", "src/c")])],
            ..line()
        };
        let stands = |fitted: Option<[usize; 3]>| {
            let owners = [account(PART_STANDS, "one"), PART_REVIEW_OWNER.to_string()];
            owners.into_iter().chain(fitted.map(fits)).collect()
        };
        let listed = |of: &str, here: usize| {
            let part = with(of, had[0]);
            let listed = before(PART_EARLIER_CORRECTION, &part, [here, had.len()], "one");
            vec![PART_NOT_RECORDED.to_string(), listed]
        };
        // (the case, the commit it was recorded at, what the main line did since, the members there are now,
        // what is told of the group or the concept that has them)
        type Told<'t> = &'t dyn Fn(&str) -> Vec<String>;
        let cases: [(&str, &str, LineSeen, &[&str], Told); 7] = [
            ("as it was", "m1", line(), &had, &|_| {
                stands(Some([5, 5, 0]))
            }),
            (
                "grown",
                "m1",
                line(),
                &[&had[..], &["src/d"]].concat(),
                &|_| stands(Some([5, 5, 1])),
            ),
            ("a file of it renamed", "m1", renamed(), &moved, &|_| {
                stands(Some([5, 5, 0]))
            }),
            (
                "renamed by the commit it was recorded at",
                "m2",
                renamed(),
                &moved,
                &|of| listed(of, 3),
            ),
            (
                "where git does not know that commit",
                "gone",
                renamed(),
                &moved,
                &|of| listed(of, 3),
            ),
            ("recorded at none", "", renamed(), &had, &|_| {
                stands(Some([5, 5, 0]))
            }),
            (
                "grown to another",
                "m1",
                line(),
                &[&had[..], &["src/d", "src/d::i"]].concat(),
                &|of| listed(of, 5),
            ),
        ];
        for (case, at, line, now, told) in cases {
            for (of, graph, id) in [
                (
                    "group",
                    view_of_parts(&[now], &[], &[], &[]),
                    "community/1/0",
                ),
                (
                    "concept",
                    view_of_parts(&[], &[now], &[], &[]),
                    "concept/1/0",
                ),
            ] {
                let events = vec![corrects("one", of, &had, at)];
                let read = read(events, &line, Some(&graph), id);
                assert_eq!(read, Some(told(of)), "{case}: {of}");
            }
        }
        let system = vec![corrects("one", "system", &[], "m1")];
        assert_eq!(read(system, &line(), None, "."), Some(stands(None)));
    }

    /// AN ID WAS A CORRECTION OF A PART where that was of one the part is or was, whether it stands or ended; one
    /// of a part it has nothing of, of a part of another kind or of a file never was, and neither was any where
    /// the graph does not say which part is meant.
    #[test]
    fn an_id_was_a_correction_of_a_part_it_was_ever_of() {
        let groups: [&[&str]; 2] = [&["src/a", "src/a::f"], &["src/b"]];
        let graph = view_of_parts(&groups, &[&["docs/a.md", "src/a"]], &[], &[]);
        let graph = Parts::of(&graph);
        let of_a_file = json!({"of": "correction", "files": [{"path": "src/a", "account": "x"}]});
        let of_a_file = json!({"id": "file", "summary": "s", "account": of_a_file});
        let events = vec![
            corrects("ended", "group", groups[0], ""),
            corrects("group", "group", groups[0], ""),
            corrects("split", "group", &["src/a", "src/c", "src/d"], ""),
            corrects("other", "group", groups[1], ""),
            corrects("concept", "concept", &["docs/a.md", "src/a"], ""),
            corrects("system", "system", &[], ""),
            ev_value(TYPE_DECISION_MADE, of_a_file),
        ];
        let ids = [
            "ended", "group", "split", "other", "concept", "system", "file", "none", "",
        ];
        // (the kind, its member, whether the graph can be read, the ids that were corrections of that part)
        let cases: [(&str, &str, bool, &[&str]); 5] = [
            ("group", "src/a::f", true, &["ended", "group", "split"]),
            ("group", "src/b", true, &["other"]),
            ("concept", "docs/a.md", true, &["concept"]),
            ("system", "", false, &["system"]),
            ("group", "src/a::f", false, &[]),
        ];
        let (log, line) = (log(events), line());
        let writer = Writer::of(&line, &[]);
        for (of, member, can_be_read, his) in cases {
            let told = json!([{"of": of, "member": member, "account": "x"}]);
            let told = &parts_of(&telling("r/u", ("parts", told), None)[0])[0];
            let graph = can_be_read.then_some(&graph);
            let was = |id: &&str| {
                was_corrected_by(&log, STREAM, &line, &writer, graph, told, id).unwrap()
            };
            let mut were = ids.to_vec();
            were.retain(was);
            assert_eq!(were, his, "{of} {member}: {can_be_read}");
        }
    }

    /// The account beside the correction of a part says how it fits that part, as one that stands does; a later
    /// correction and an acceptance end the one before as they do a file's; and a writer is given the correction
    /// and not the account.
    #[test]
    fn the_account_beside_the_correction_of_a_part_reads_as_one_that_stands() {
        let members = ["src/a", "src/a::f"];
        let graph = view_of_parts(&[&members], &[], &[], &[]);
        let run = [
            vec![began("r", "m0")],
            tells_of("group", "r/u", &members, Some("a")),
        ]
        .concat();
        let corrected = |id: &str| corrects(id, "group", &members, "m1");
        let accepts = |ended: &str| {
            let data = json!({"id": "a", "summary": "s", "supersedes": ended});
            ev_value(TYPE_DECISION_MADE, data)
        };
        let events = [run.clone(), vec![corrected("one"), corrected("two")]].concat();
        let told = |events| read(events, &line(), Some(&graph), "community/1/0").unwrap();
        let is_so = |lines: Vec<String>, ids: [&str; 2]| -> Vec<String> {
            // How each ended says when, which the last tests of a file's hold.
            let (again, _) = PART_CORRECTED_AGAIN.split_once('{').unwrap();
            let (accepted, _) = PART_ACCEPTED.split_once('{').unwrap();
            let ends = |line: &String| line.starts_with(again) || line.starts_with(accepted);
            let (how, rest): (Vec<_>, Vec<_>) = lines.into_iter().partition(ends);
            let by = ids.iter().filter(|id| !id.is_empty());
            assert!(
                by.clone().count() == how.len()
                    && how.iter().zip(by).all(|(how, by)| how.ends_with(by)),
                "{how:?}"
            );
            rest
        };
        let beside = [
            account(PART_BENEATH, "r/u"),
            PART_UNSEEN_CORRECTION.to_string(),
            fits([2, 2, 0]),
            changed([0, 1]),
        ];
        let owners = |called: &str, id: &str| [account(called, id), PART_REVIEW_OWNER.to_string()];
        let expected = [
            &owners(PART_STANDS, "two")[..],
            &[fits([2, 2, 0])],
            &beside,
            &owners(PART_REPLACED, "one"),
        ]
        .concat();
        assert_eq!(is_so(told(events.clone()), ["two", ""]), expected);

        let ended = [events.clone(), vec![accepts("two")]].concat();
        let expected = [
            &[
                account(PART_STANDS, "r/u"),
                fits([2, 2, 0]),
                changed([0, 1]),
            ][..],
            &owners(PART_REPLACED, "two"),
            &owners(PART_REPLACED, "one"),
        ]
        .concat();
        assert_eq!(is_so(told(ended), ["a", "two"]), expected);

        let (log, line) = (log(events), line());
        let accounts = PartAccounts::read(&log, STREAM, &line).unwrap().unwrap();
        let writer = Writer {
            run: "s".to_string(),
            renamed: Some(Vec::new()),
            ..Writer::default()
        };
        let parts = Parts::of(&graph);
        let part = parts.part("community/1/0").unwrap();
        let (existed, _) = accounts.exists(Some(&parts), part, &writer);
        let of_two = Existed::Correction("two".to_string());
        assert_eq!(existed.existed(), of_two);
    }

    /// WHAT A WRITER IS GIVEN OF A PART THE OWNER CORRECTED is his words, with how many members he wrote them for,
    /// by the names the writer's tree and the main line gave them, once whichever of its tree and the graph have
    /// the part, and of a file neither holds; until a piece of its own run that landed wrote over them, whose
    /// account that run is given then.
    #[test]
    fn a_writer_is_given_the_correction_of_a_part_until_its_run_wrote_over_it() {
        let had: &[&str] = &["src/a.rs", "src/a.rs::f", "src/a.rs::g", "src/a.rs::h"];
        let moved: &[&str] = &["src/n.rs", "src/n.rs::f", "src/n.rs::g", "src/n.rs::h"];
        let gone = [had, &["src/gone.rs"]].concat();
        let grown = [had, &["src/a.rs::i"]].concat();
        let over = |id: &str, of: &str, named: &str, members: &[&str]| {
            let mut entry = entry(of, named, members);
            entry["over"] = json!({"correction": id});
            entry
        };
        let run = |more: Vec<Event>| {
            let starts = vec![began("r", "m0"), began("s", "m0")];
            [starts, tells_of("group", "r/u", had, Some("a")), more].concat()
        };
        let both = || {
            vec![
                corrects("one", "group", had, "m1"),
                corrects("two", "system", &[], "m1"),
            ]
        };
        let wrote = |over: Value| telling("s/v", ("parts", json!([over])), Some("b"));
        let his = |id: &str, members: Option<[usize; 3]>| {
            let owners = [account(PART_STANDS, id), PART_REVIEW_OWNER.to_string()];
            owners
                .into_iter()
                .chain(members.map(fits))
                .collect::<Vec<_>>()
        };
        let by_it = vec![account(PART_STANDS, "s/v"), fits([4, 4, 0])];
        let by_then = vec![account(PART_STANDS, "s/w"), fits([4, 4, 0])];
        // A piece wrote over his words of what was the group then, and the next over that piece's account.
        let then_over = || {
            let mut then = entry("group", "s/w", had);
            then["over"] = over_through("s/v", "one");
            let then = telling("s/w", ("parts", json!([then])), Some("c"));
            [wrote(over("one", "group", "s/v", &["src/b.rs"])), then].concat()
        };
        let line = || LineSeen {
            touched: vec![("m2", vec![("src/a.rs", "src/n.rs")])],
            ..line()
        };
        // The main line gave the file its new name, and then that name to another.
        let taken = || LineSeen {
            touched: vec![
                ("m2", vec![("src/a.rs", "src/n.rs")]),
                (
                    "m3",
                    vec![("src/n.rs", "src/o.rs"), ("src/q.rs", "src/n.rs")],
                ),
            ],
            ..line()
        };
        // The main line gave the file its new name, and then took another by the old; the writer's tree holds `here`.
        let came = |here: Vec<&'static str>| LineSeen {
            touched: vec![
                ("m2", vec![("src/a.rs", "src/n.rs")]),
                ("m3", vec![("", "src/a.rs")]),
            ],
            here,
            ..line()
        };
        // The run began with work the main line has not got.
        let apart = || LineSeen {
            met: vec![("ahead", "m1")],
            ..line()
        };
        let renamed = || vec![corrects("one", "group", moved, "m2")];
        let still = || LineSeen::default();
        let group_over = || wrote(over("one", "group", "s/v", had));
        // (the case, what was recorded, git, the members the graph has, those the writer's tree has where it is
        // another, the writer, its file, what it is given of the system and of the group)
        type Given<'g> = [Option<&'g Vec<String>>; 2];
        type Case<'c> = (
            &'c str,
            Vec<Event>,
            LineSeen,
            &'c [&'c str],
            Option<&'c [&'c str]>,
            Writer,
            &'c str,
            Given<'c>,
        );
        let (system, group) = (his("two", None), his("one", Some([4, 4, 0])));
        let both_files: &[&str] = &["src/n.rs", "src/n.rs::f", "src/a.rs", "src/a.rs::new"];
        let of_both = his("one", Some([4, 4, 0]));
        // A piece gave the file its new name, and a later one wrote another by the old.
        let made_both = || {
            let renamed = ("src/a.rs".to_string(), "src/n.rs".to_string());
            let by = |by: &str, files| Renames {
                by: Some(by.to_string()),
                files,
            };
            Some(vec![
                by("v", vec![]),
                by("u", vec![renamed]),
                by("", vec![]),
            ])
        };
        let (grew, left) = (his("one", Some([4, 4, 1])), his("one", Some([5, 4, 0])));
        let alone = |id: &str, members: &[&str]| vec![corrects(id, "group", members, "")];
        let cases: Vec<Case> = vec![
            (
                "another run's",
                run([both(), group_over()].concat()),
                still(),
                had,
                None,
                writer("another", &[]),
                "src/a.rs",
                [Some(&system), Some(&group)],
            ),
            (
                "the run whose piece wrote over it",
                run([both(), group_over()].concat()),
                still(),
                had,
                None,
                writer("s", &[]),
                "src/a.rs",
                [Some(&system), Some(&by_it)],
            ),
            (
                "the run whose later piece wrote over one of its own, of a part that is no more",
                run([both(), then_over()].concat()),
                still(),
                had,
                None,
                writer("s", &[]),
                "src/a.rs",
                [Some(&system), Some(&by_then)],
            ),
            (
                "by the name the file had as its run began, before the main line gave it the one he named",
                renamed(),
                line(),
                had,
                None,
                writer_since("m1"),
                "src/a.rs",
                [None, Some(&group)],
            ),
            (
                "by that name, where another file has the one he named by now",
                renamed(),
                taken(),
                had,
                None,
                writer_since("m1"),
                "src/a.rs",
                [None, Some(&group)],
            ),
            (
                "by that name, where the run began with what the main line has not got",
                renamed(),
                apart(),
                had,
                None,
                writer_since("ahead"),
                "src/a.rs",
                [None, Some(&group)],
            ),
            (
                "by that name, where another file has it by now",
                renamed(),
                came(vec![]),
                had,
                None,
                writer_since("m1"),
                "src/a.rs",
                [None, Some(&group)],
            ),
            (
                "none, of another file that has that name by now",
                vec![corrects("one", "group", had, "m3")],
                came(vec![]),
                had,
                None,
                writer_since("m1"),
                "src/a.rs",
                [None, None],
            ),
            (
                "of that other, where its tree took both on",
                vec![corrects("one", "group", had, "m3")],
                came(vec!["src/a.rs", "src/n.rs"]),
                had,
                None,
                writer_since("m1"),
                "src/a.rs",
                [None, Some(&group)],
            ),
            (
                "of both, which its own run made so too",
                vec![corrects("one", "group", both_files, "m3")],
                came(vec!["src/a.rs", "src/n.rs"]),
                both_files,
                None,
                Writer {
                    renamed: made_both(),
                    ..writer_since("m1")
                },
                "src/a.rs",
                [None, Some(&of_both)],
            ),
            (
                "by the name he named, which the file had as its run began",
                renamed(),
                line(),
                moved,
                None,
                writer_since("m2"),
                "src/n.rs",
                [None, Some(&group)],
            ),
            (
                "none, where git cannot tell what the file was called as its run began",
                renamed(),
                line(),
                had,
                None,
                writer_since("ahead"),
                "src/a.rs",
                [None, None],
            ),
            (
                "by the name its own work gave the file",
                alone("one", had),
                still(),
                moved,
                None,
                writer("another", &[("src/a.rs", "src/n.rs")]),
                "src/n.rs",
                [None, Some(&group)],
            ),
            (
                "by the name its own work gave it, which the main line gave it too",
                vec![corrects("one", "group", had, "m1")],
                line(),
                moved,
                None,
                writer("another", &[("src/a.rs", "src/n.rs")]),
                "src/n.rs",
                [None, Some(&group)],
            ),
            (
                "by the name it had, which the main line has given another since",
                vec![corrects("one", "group", had, "m1")],
                line(),
                had,
                None,
                writer("another", &[]),
                "src/a.rs",
                [None, Some(&group)],
            ),
            (
                "once, where its tree has more in the group than the graph",
                alone("one", had),
                still(),
                had,
                Some(&grown),
                writer("another", &[]),
                "src/a.rs",
                [None, Some(&grew)],
            ),
            (
                "of a file neither holds",
                alone("one", &gone),
                still(),
                had,
                None,
                writer("another", &[]),
                "src/gone.rs",
                [None, Some(&left)],
            ),
        ];
        for (case, events, line, graph, tree, writer, file, expected) in cases {
            let view = |members: &[&str]| view_of_parts(&[members], &[], &[], &[]);
            let over = tree.map(|tree| Over {
                stamped: view(graph),
                now: view(tree),
            });
            let (graph, log) = (view(graph), log(events));
            let tree = match &over {
                Some(over) => Tree {
                    view: over,
                    own: Some(over.now.groupings().clone()),
                },
                None => Tree::of_view(&graph),
            };
            let accounts = PartAccounts::read(&log, STREAM, &line).unwrap().unwrap();
            let given = accounts.known(Some(&tree), &writer, &[file]).into_iter();
            let given: Vec<Vec<String>> = given.map(|(_, lines)| brief(lines)).collect();
            let expected: Vec<Vec<String>> = expected.into_iter().flatten().cloned().collect();
            assert_eq!(given, expected, "{case}");
        }
    }

    /// AN ACCOUNT OF A PART WRITTEN OVER THE OWNER'S CORRECTION ends that once it is on the main line, whether or
    /// not that account is still the part's own; and the correction reads as replaced by it.
    #[test]
    fn an_account_over_the_correction_of_a_part_ends_it() {
        let members: &[&str] = &["src/a.rs", "src/a.rs::f"];
        let other: &[&str] = &["src/b.rs", "src/b.rs::g"];
        let graph = view_of_parts(&[members, other], &[], &[], &[]);
        let over = |of: &str, members: &[&str]| {
            let mut entry = entry(of, "r/u", members);
            entry["over"] = json!({"correction": "one"});
            telling("r/u", ("parts", json!([entry])), Some("a"))
        };
        let is_there = || vec![account(PART_STANDS, "r/u")];
        let none = || vec![PART_NOT_RECORDED.to_string()];
        // (what was corrected and its members, those the account was written for, what is asked for, what it then
        // reads as but for how the correction ended)
        let cases = [
            (
                ("group", members),
                members,
                "community/1/0",
                [is_there(), vec![fits([2, 2, 0]), changed([0, 1])]].concat(),
            ),
            (("group", members), other, "community/1/0", none()),
            (
                ("system", &[][..]),
                &[],
                ".",
                [is_there(), vec![changed([0, 2])]].concat(),
            ),
        ];
        for ((of, corrected), wrote, asked, stands) in cases {
            let events = [
                vec![began("r", "m0"), corrects("one", of, corrected, "m0")],
                over(of, wrote),
            ]
            .concat();
            let told = read(events, &line(), Some(&graph), asked).unwrap();
            let (by, _) = PART_REPLACED_BY.split_once('{').unwrap();
            let (ends, rest): (Vec<_>, Vec<_>) =
                told.into_iter().partition(|line| line.starts_with(by));
            assert!(
                ends.len() == 1 && ends[0].starts_with(&format!("{by}u/implementer#0 ")),
                "{of}: {ends:?}"
            );
            let was = [account(PART_REPLACED, "one"), PART_REVIEW_OWNER.to_string()];
            assert_eq!(rest, [stands, was.to_vec()].concat(), "{of}: {wrote:?}");
        }
    }

    /// WHAT ENDED EACH CORRECTION OF A PART ON RECORD: one that names it; the one after it of the same part, which is
    /// one of the system, or of a group or a concept made at the same commit, each of which has mostly the members of
    /// the other; else an account over it that is
    /// on the main line, whichever part that is of. Git is asked only where an account was written over one.
    #[test]
    fn a_correction_of_a_part_is_ended_by_the_next_of_that_part_or_an_account_over_it() {
        let five = ["a", "b", "c", "d", "e"];
        let (four, three) = (&five[..4], &five[..3]);
        let c = |id: &str, of: &str, members: &[&str]| corrects(id, of, members, "m0");
        let wrote = |of: &str, members: &[&str], tip: Option<&str>| {
            let mut entry = entry(of, "r/u", members);
            entry["over"] = json!({"correction": "1"});
            telling("r/u", ("parts", json!([entry])), tip)
        };
        // (the case, what was recorded, each correction with what ended it, whether git was asked)
        type Case<'t> = (&'t str, Vec<Event>, &'t [(&'t str, &'t str)], bool);
        let cases: Vec<Case> = vec![
            (
                "the system twice",
                vec![c("1", "system", &[]), c("2", "system", &[])],
                &[("1", "again 2"), ("2", "")],
                false,
            ),
            (
                "the system twice, at two commits",
                vec![c("1", "system", &[]), corrects("2", "system", &[], "m1")],
                &[("1", "again 2"), ("2", "")],
                false,
            ),
            (
                "a group at two commits, which neither is over the other for",
                vec![c("1", "group", &five), corrects("2", "group", &five, "m1")],
                &[("1", ""), ("2", "")],
                false,
            ),
            (
                "a group at four fifths",
                vec![c("1", "group", &five), c("2", "group", four)],
                &[("1", "again 2"), ("2", "")],
                false,
            ),
            (
                "a group at four fifths, the smaller first",
                vec![c("1", "group", four), c("2", "group", &five)],
                &[("1", "again 2"), ("2", "")],
                false,
            ),
            (
                "a group below that",
                vec![c("1", "group", &five), c("2", "group", three)],
                &[("1", ""), ("2", "")],
                false,
            ),
            (
                "a group below that, the smaller first",
                vec![c("1", "group", three), c("2", "group", &five)],
                &[("1", ""), ("2", "")],
                false,
            ),
            (
                "a group and a concept of the same",
                vec![c("1", "group", &five), c("2", "concept", &five)],
                &[("1", ""), ("2", "")],
                false,
            ),
            (
                "an account over it that did not land",
                [vec![c("1", "group", &five)], wrote("group", &five, None)].concat(),
                &[("1", "")],
                false,
            ),
            (
                "one that landed in its run alone",
                [
                    vec![c("1", "group", &five)],
                    wrote("group", &five, Some("b")),
                ]
                .concat(),
                &[("1", "")],
                true,
            ),
            (
                "one on the main line, of another part by then",
                [
                    vec![c("1", "group", &five)],
                    wrote("group", &["z"], Some("a")),
                ]
                .concat(),
                &[("1", "by r/u")],
                true,
            ),
            (
                "one of the system on the main line",
                [vec![c("1", "system", &[])], wrote("system", &[], Some("a"))].concat(),
                &[("1", "by r/u")],
                true,
            ),
        ];
        let line = line();
        for (case, records, expected, is_asked) in cases {
            let line = AskedLine::of(&line);
            let log = log([vec![began("r", "m0")], records].concat());
            let (told, expected) = (ended_each(&log, &line), owned(expected));
            assert_eq!(told, expected, "{case}");
            assert_eq!(line.is_asked(), is_asked, "{case}");
        }
    }

    /// THE CORRECTIONS A LAUNCH IS GIVEN are those that exist for its run, of its files in their order, then of the
    /// system and of the parts those are in: no account is among them, nor a correction an account of the run was
    /// landed over, which a launch of another run is given still. With none on record git is asked nothing and no
    /// graph opened, and with none of a part no graph is.
    #[test]
    fn a_launch_is_given_the_corrections_that_exist_for_its_run() {
        let members = ["src/a.rs", "src/a.rs::f"];
        let graph = || Head {
            view: Box::new(view_of_parts(&[&members], &[], &[], &[])),
            compared: Compared::Overlaid(0),
            behind: None,
            worktree: Default::default(),
            extract: None,
        };
        let of_file = || {
            let files = json!([{"path": "src/a.rs", "account": "file", "over": "none"}]);
            let account = json!({"of": "correction", "files": files});
            let data = json!({"id": "file", "summary": "s", "account": account});
            vec![ev_value(TYPE_DECISION_MADE, data)]
        };
        let of_parts = || {
            vec![
                corrects("group", "group", &members, ""),
                corrects("system", "system", &[], ""),
            ]
        };
        let over_file = || {
            let over = json!({"correction": "file"});
            let files = json!([{"path": "src/a.rs", "account": "r/u", "over": over}]);
            telling("r/u", ("files", files), Some("a"))
        };
        // (the case, what was recorded, the run, the corrections it is given, whether
        // the graph was opened, whether git was asked)
        type Case<'t> = (&'t str, Vec<Event>, &'t str, &'t [&'t str], [bool; 2]);
        let cases: Vec<Case> = vec![
            ("none", tells("r/u", "a"), "r", &[], [false, false]),
            ("of a file", of_file(), "r", &["file"], [false, true]),
            (
                "of parts",
                of_parts(),
                "r",
                &["system", "group"],
                [true, true],
            ),
            (
                "of each",
                [of_parts(), of_file()].concat(),
                "r",
                &["file", "system", "group"],
                [true, true],
            ),
            (
                "the run that landed an account over it",
                [of_file(), over_file()].concat(),
                "r",
                &[],
                [false, true],
            ),
            (
                "another run",
                [of_file(), over_file()].concat(),
                "other",
                &["file"],
                [false, true],
            ),
        ];
        for (case, records, run, expected, [is_opened, is_asked]) in cases {
            let none = LineSeen::default();
            let line = AskedLine::of(&none);
            let started = vec![began("r", "m0"), began("other", "m0")];
            let run = vec![began(run, "m0")];
            let log = log([started, records].concat());
            let opened = std::cell::Cell::new(false);
            let head = || {
                opened.set(true);
                Some(graph())
            };
            let told = corrected_for(&log, STREAM, &line, &run, head, &["src/b.rs", "src/a.rs"]);
            let told = told.unwrap();
            let told: Vec<&str> = told.iter().map(|(_, lines)| &*lines[0]).collect();
            let expected = expected.iter().map(|id| account(PART_STANDS, id));
            let expected: Vec<String> = expected.collect();
            assert_eq!(told, expected, "{case}");
            assert_eq!(
                [opened.get(), line.is_asked()],
                [is_opened, is_asked],
                "{case}"
            );
        }
    }
}
