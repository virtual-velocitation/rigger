//! Whose a record is (spec 215): the run it belongs to, the clone that started that run and the
//! orchestrator whose it is. A [`Stamp`] is made once, where a run's store is composed, and marks
//! every event appended through that store; an agent's session is handed it in its environment
//! ([`Stamp::handed_env`]), since its worktree is not the clone and the newest run on the record may
//! be another clone's. What a person makes at a terminal is stamped with their clone and with the
//! orchestrator that terminal names, and with the run live in the clone as each record lands
//! ([`super::live`]).

use std::path::Path;

use super::{META_RUN_ID, TYPE_RUN_STARTED};
use crate::eventstore::{Event, META_REPLAY_KEY};

/// The metadata key naming the clone a record's run was started from, by its full path.
pub const META_CLONE: &str = "clone";

/// The metadata key naming the machine [`META_CLONE`]'s path is on, by the name the clone is known by:
/// a machine renamed since keeps, for a clone that has run there, the one its records began with.
pub const META_HOST: &str = "host";

/// The metadata key naming the orchestrator a record is: a label, never an identity.
pub const META_ORCHESTRATOR: &str = "orchestrator";

/// The metadata key on a record rigger itself made of a type an agent or a person makes too, where no
/// replay key ([`crate::eventstore::META_REPLAY_KEY`]) tells it from theirs: [`STAMPS`] say whose run a
/// record is of, whoever made it.
pub const META_RIGGERS_OWN: &str = "riggers_own";

/// Who recorded what no agent or person did.
pub const RIGGER: &str = "rigger";

/// The variable an orchestrator names itself with, and the one its name is handed down in.
pub const ORCHESTRATOR_ENV: &str = "RIGGER_ORCHESTRATOR";

/// The variables a session is handed the rest of its [`Stamp`] in: its run, and its clone's path
/// and host.
pub const RUN_ENV: &str = "RIGGER_RUN";
pub const CLONE_ENV: &str = "RIGGER_CLONE";
pub const HOST_ENV: &str = "RIGGER_HOST";

/// Each part of a [`Stamp`]: the metadata key a record carries it under and the variable a session
/// is handed it in.
pub const STAMPS: [(&str, &str); 4] = [
    (META_RUN_ID, RUN_ENV),
    (META_CLONE, CLONE_ENV),
    (META_HOST, HOST_ENV),
    (META_ORCHESTRATOR, ORCHESTRATOR_ENV),
];

/// A clone, by its path and its host, held by itself: what [`Stamp::clone_id`] and [`clone_of`] name.
pub type CloneId = (String, String);

/// The clone `(path, host)` names, held by itself.
pub fn owned((path, host): (&str, &str)) -> CloneId {
    (path.to_string(), host.to_string())
}

/// Whose the records appended through one store are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// The value of each of [`STAMPS`], in its order, empty for none: only the run may be none.
    values: [String; 4],
}

impl Stamp {
    /// The stamp of the clone at `clone`, its full path, on `host`, and of no run: its orchestrator
    /// is the one `named`, else, for none or an empty name, the clone's directory name.
    pub fn of_clone(clone: &str, host: &str, named: Option<String>) -> Self {
        let orchestrator = named.filter(|name| !name.is_empty()).unwrap_or_else(|| {
            let directory = Path::new(clone).file_name();
            directory.map_or(clone.into(), |name| name.to_string_lossy().into_owned())
        });
        Stamp {
            values: [
                String::new(),
                clone.to_string(),
                host.to_string(),
                orchestrator,
            ],
        }
    }

    /// This stamp for the run `run`: the clone, host and orchestrator are those the run's own start
    /// among `events` carries, since a run stays the one's who started it whoever resumes it, and
    /// this stamp's own where its start carries none.
    pub fn of_run(&self, run: &str, events: &[Event]) -> Self {
        let started = events.iter().find(|e| {
            e.type_ == TYPE_RUN_STARTED
                && e.meta.get(META_RUN_ID).is_some_and(|id| id == run)
                && e.meta.contains_key(META_CLONE)
        });
        let mut values = started.map_or_else(
            || self.values.clone(),
            |start| STAMPS.map(|(key, _)| start.meta.get(key).cloned().unwrap_or_default()),
        );
        values[0] = run.to_string();
        Stamp { values }
    }

    /// The environment that hands this stamp to an agent's session: every variable of [`STAMPS`],
    /// an empty run's included, so none is inherited from a session this process itself runs in.
    pub fn handed_env(&self) -> Vec<(String, String)> {
        STAMPS
            .iter()
            .zip(&self.values)
            .map(|((_, var), value)| (var.to_string(), value.clone()))
            .collect()
    }

    /// The stamp a session was handed, each variable read through `read`, or `None` for a process
    /// that was handed no clone: one a person started at a terminal.
    pub fn handed(read: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let values = STAMPS.map(|(_, var)| read(var).unwrap_or_default());
        (!values[1].is_empty()).then_some(Stamp { values })
    }

    /// The clone this stamp names, by its path and its host.
    pub fn clone_id(&self) -> (&str, &str) {
        (&self.values[1], &self.values[2])
    }

    /// The group ([`crate::eventstore::META_GROUP`]) each start of this stamp's clone is recorded in
    /// (spec 242), by the clone's [`group_key`].
    pub fn starts_group(&self) -> String {
        format!("run-starts/{}", group_key(self.clone_id()))
    }

    /// The name of the orchestrator this stamp names.
    pub fn orchestrator(&self) -> &str {
        &self.values[3]
    }

    /// The run this stamp names, `None` for none.
    pub fn run(&self) -> Option<&str> {
        Some(&*self.values[0]).filter(|run| !run.is_empty())
    }

    /// `event` marked with this stamp. What its writer said of whose it is stands: a run's start
    /// names the run it begins, and a record of a run or a launch another process began is that
    /// one's ([`marked_as`]). An agent's emit is refused before it can say any of it.
    pub fn mark(&self, mut event: Event) -> Event {
        for ((key, _), value) in STAMPS.iter().zip(&self.values) {
            if !value.is_empty() && !event.meta.contains_key(*key) {
                event = event.with_meta(*key, value);
            }
        }
        event
    }
}

/// What names the clone `(path, host)` in a group's name ([`crate::eventstore::META_GROUP`]), its path
/// and its host kept apart by the path's length.
pub fn group_key((path, host): (&str, &str)) -> String {
    format!("{}:{path}{host}", path.len())
}

/// The clone `record` names, by its path and its host, `None` for a record from before the stamps.
pub fn clone_of(record: &Event) -> Option<(&str, &str)> {
    let said = |key| record.meta.get(key).map(String::as_str);
    Some((said(META_CLONE)?, said(META_HOST).unwrap_or_default()))
}

/// The name of the orchestrator `record` carries, empty for none.
pub fn orchestrator_of(record: &Event) -> String {
    let name = record.meta.get(META_ORCHESTRATOR).cloned();
    name.unwrap_or_default()
}

/// Whether `record` is of the clone `clone` names by its path and its host: it names that clone, or
/// none, from before the stamps, when a record was every clone's own.
pub fn is_from(record: &Event, clone: (&str, &str)) -> bool {
    clone_of(record).is_none_or(|made_by| made_by == clone)
}

/// Rigger, as who recorded `e`, a record that names nobody, where it carries what rigger's own writers
/// alone stamp: a replay key ([`META_REPLAY_KEY`]), the mark of a record made with none
/// ([`META_RIGGERS_OWN`]), or, from before every record of a run said whose it is ([`clone_of`]), the
/// run id ([`META_RUN_ID`]).
pub fn riggers_own(e: &Event) -> Option<&'static str> {
    let carries = |key| e.meta.contains_key(key);
    let riggers = carries(META_REPLAY_KEY)
        || carries(META_RIGGERS_OWN)
        || (carries(META_RUN_ID) && clone_of(e).is_none());
    riggers.then_some(RIGGER)
}

/// `event` marked as one rigger itself made ([`META_RIGGERS_OWN`]).
pub fn made_by_rigger(event: Event) -> Event {
    event.with_meta(META_RIGGERS_OWN, "true")
}

/// Whether `event` carries the mark [`made_by_rigger`] gives, which no emitted record can: narrower than
/// [`riggers_own`], which also answers for what a record from before the mark carries.
pub fn is_made_by_rigger(event: &Event) -> bool {
    event.meta.contains_key(META_RIGGERS_OWN)
}

/// `event` saying it is whose `record` is, under each of [`STAMPS`] `record` carries: how a process
/// records what it does to a run or a launch it did not begin.
pub fn marked_as(record: &Event, event: Event) -> Event {
    let said = STAMPS
        .iter()
        .filter_map(|(key, _)| Some((*key, record.meta.get(*key)?)));
    said.fold(event, |event, (key, value)| event.with_meta(key, value))
}

/// `event` with nothing left on it of whose it was.
pub fn unmarked(mut event: Event) -> Event {
    for (key, _) in STAMPS {
        event.meta.remove(key);
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GIVEN a stamp, WHEN a record is marked with it, THEN the record's clone is the stamp's, whatever
    /// its run or orchestrator; and a record that names no clone has none.
    #[test]
    fn a_marked_records_clone_is_its_stamps() {
        let marked = engine().of_run("run-a", &[]).mark(event("Any", &[]));
        assert_eq!(engine().clone_id(), ("/work/a", "host-a"));
        assert_eq!(clone_of(&marked), Some(engine().clone_id()));
        /// A row: a record's metadata, and the clone it names.
        type Row<'a> = (&'a [(&'a str, &'a str)], Option<(&'a str, &'a str)>);
        let rows: [Row; 3] = [
            (&[], None),
            (&[(META_HOST, "host-a"), (META_RUN_ID, "run-a")], None),
            (&[(META_CLONE, "/work/a")], Some(("/work/a", ""))),
        ];
        for (meta, clone) in rows {
            assert_eq!(clone_of(&event("Any", meta)), clone, "{meta:?}");
        }
    }

    /// RIGGER'S MARK is what [`made_by_rigger`] gives and nothing else a record of rigger's own may carry:
    /// a replay key, or a run id on a record of no clone, is not it.
    #[test]
    fn riggers_mark_is_the_one_it_gives_and_no_other_sign_of_its_own() {
        let marked = made_by_rigger(event("Any", &[]));
        // (the record, whether it is rigger's own, whether it carries the mark)
        let rows = [
            (marked, Some(RIGGER), true),
            (event("Any", &[(META_REPLAY_KEY, "k")]), Some(RIGGER), false),
            (event("Any", &[(META_RUN_ID, "run-a")]), Some(RIGGER), false),
            (event("Any", &[(META_CLONE, "/work/a")]), None, false),
            (event("Any", &[]), None, false),
        ];
        for (record, own, is_marked) in rows {
            let case = format!("{:?}", record.meta);
            assert_eq!(riggers_own(&record), own, "{case}");
            assert_eq!(is_made_by_rigger(&record), is_marked, "{case}");
        }
    }

    /// A CLONE'S KEY IN A GROUP'S NAME keeps its path and its host apart, and is what the group of its
    /// starts is named by.
    #[test]
    fn a_clones_group_key_keeps_its_path_and_host_apart() {
        assert_ne!(
            group_key(("/work/a", "bhost")),
            group_key(("/work/ab", "host"))
        );
        let clone = engine();
        let key = group_key(clone.clone_id());
        assert_eq!(clone.starts_group(), format!("run-starts/{key}"));
    }

    /// GIVEN a clone, WHEN a record is asked whether it is of that clone, THEN one naming its path on
    /// its host is, one naming either otherwise is not, and one naming no clone is.
    #[test]
    fn a_record_is_of_the_clone_it_names_and_one_naming_none_is_of_every_clone() {
        let rows = [
            (vec![(META_CLONE, "/work/a"), (META_HOST, "host-a")], true),
            (vec![(META_CLONE, "/work/b"), (META_HOST, "host-a")], false),
            (vec![(META_CLONE, "/work/a"), (META_HOST, "host-b")], false),
            (vec![(META_RUN_ID, "run-a")], true),
        ];
        for (meta, is) in rows {
            let record = event("Any", &meta);
            assert_eq!(is_from(&record, engine().clone_id()), is, "{meta:?}");
        }
    }

    /// An event of `type_` carrying `meta`.
    fn event(type_: &str, meta: &[(&str, &str)]) -> Event {
        let bare = Event::new(type_, b"{}".to_vec());
        meta.iter()
            .fold(bare, |e, (key, value)| e.with_meta(*key, *value))
    }

    /// The value of each of [`STAMPS`] on a bare event `stamp` marks, "" for none.
    fn marks(stamp: &Stamp) -> [String; 4] {
        let marked = stamp.mark(event("Any", &[]));
        STAMPS.map(|(key, _)| marked.meta.get(key).cloned().unwrap_or_default())
    }

    /// This clone's stamp, of an orchestrator that named itself.
    fn engine() -> Stamp {
        Stamp::of_clone("/work/a", "host-a", Some("engine".to_string()))
    }

    #[test]
    fn an_orchestrator_is_the_name_given_else_its_clones_directory() {
        let rows = [
            ("/work/a", Some("engine"), "engine"),
            ("/work/a", Some(" "), " "),
            ("/work/a", Some(""), "a"),
            ("/work/a", None, "a"),
            ("/", None, "/"),
        ];
        for (clone, named, orchestrator) in rows {
            let stamp = Stamp::of_clone(clone, "host-a", named.map(String::from));
            assert_eq!(
                marks(&stamp),
                ["", clone, "host-a", orchestrator],
                "{clone} named {named:?}"
            );
            assert_eq!(stamp.run(), None);
        }
    }

    /// GIVEN a clone resuming a run, WHEN its stamp is made for it, THEN it is the run's own start's
    /// where that carries one, never a later run's, and this clone's for a start from before the
    /// stamps or one not read.
    #[test]
    fn a_run_stays_the_one_who_started_its() {
        let start = |run: &'static str, clone: &'static str| {
            let meta = [
                (META_RUN_ID, run),
                (META_CLONE, clone),
                (META_HOST, "host-b"),
                (META_ORCHESTRATOR, "console"),
            ];
            event(TYPE_RUN_STARTED, &meta)
        };
        let unstamped = event(TYPE_RUN_STARTED, &[(META_RUN_ID, "run-a")]);
        let note = event("Any", &[(META_RUN_ID, "run-a"), (META_CLONE, "/work/n")]);
        let theirs = ["run-a", "/work/b", "host-b", "console"];
        let ours = ["run-a", "/work/a", "host-a", "engine"];
        let rows = [
            ("its start", vec![start("run-a", "/work/b")], theirs),
            (
                "a later run's start after its own",
                vec![start("run-a", "/work/b"), start("run-c", "/work/c")],
                theirs,
            ),
            ("a start with no stamp", vec![unstamped, note], ours),
            (
                "another run's start alone",
                vec![start("run-c", "/work/c")],
                ours,
            ),
            ("no start", vec![], ours),
        ];
        for (case, events, expected) in rows {
            let stamp = engine().of_run("run-a", &events);
            assert_eq!(marks(&stamp), expected, "{case}");
            assert_eq!(stamp.run(), Some("run-a"), "{case}");
        }
    }

    /// GIVEN a stamp, WHEN it is handed to a session, THEN every variable is set and the session
    /// reads the same stamp back, and a process handed no clone was handed none.
    #[test]
    fn a_session_reads_the_stamp_it_was_handed() {
        for stamp in [engine(), engine().of_run("run-a", &[])] {
            let env = stamp.handed_env();
            let vars: Vec<&str> = env.iter().map(|(var, _)| &**var).collect();
            assert_eq!(vars, STAMPS.map(|(_, var)| var));
            let read = |var: &str| Some(env.iter().find(|(v, _)| v == var)?.1.clone());
            assert_eq!(Stamp::handed(read), Some(stamp));
        }
        let but_no_clone = |var: &str| (var != CLONE_ENV).then(|| "x".to_string());
        assert_eq!(Stamp::handed(but_no_clone), None);
        assert_eq!(Stamp::handed(|_| Some(String::new())), None);
    }

    /// GIVEN an event, WHEN it is marked, THEN what its writer named of whose it is stands and the
    /// stamp says the rest; and unmarked, it keeps the rest of its metadata alone.
    #[test]
    fn a_mark_leaves_whose_a_writer_said_and_unmarking_leaves_the_rest() {
        let ours = ["run-a", "/work/a", "host-a", "engine"];
        let stamp = engine().of_run("run-a", &[]);
        let marked = |named: usize| {
            let said = STAMPS.map(|(key, _)| (key, "writer"));
            stamp.mark(event("Any", &said[..named]).with_meta("actor", "a"))
        };
        for (named, expected) in [
            (0, ours),
            (1, ["writer", ours[1], ours[2], ours[3]]),
            (4, ["writer"; 4]),
        ] {
            let meta = marked(named).meta;
            let says = STAMPS.map(|(key, _)| &*meta[key]);
            assert_eq!((says, &*meta["actor"]), (expected, "a"), "{named} named");
        }
        let marked = marked(4);
        assert_eq!(
            unmarked(marked).meta.into_iter().collect::<Vec<_>>(),
            [("actor".to_string(), "a".to_string())]
        );
    }
}
