//! Per-project segregation for any EventStore: a single decorator over the interface
//! that prefixes every stream a project writes and scopes every global read and
//! subscription to that namespace, **stripping the prefix from returned events so
//! callers see clean stream names**. One backend (a shared SQLite file or a shared
//! KurrentDB instance) can hold many projects without their streams ever mixing. The one
//! composition every project store goes through, it is also where the appends of a run, and of a person
//! at a terminal, and of a critique, are marked with whose they are ([`Namespaced::stamped`],
//! [`Namespaced::at_a_terminal`], [`Namespaced::of_critiques`]).
//!
//! Because it depends only on the interface, it is written once and wraps every
//! backend - dependency inversion buying the single implementation.

use super::{
    Appended, Direction, Error, Event, EventBatchSink, EventStore, ExpectedRevision, Filter,
    GroupHead, Position, Revision, Subscription, TypeSelection,
};
use rigger_domain::eventstore::record_id_of;
use rigger_domain::run::stamp::Stamp;
use rigger_domain::run::META_RUN_ID;
use rigger_domain::spawn::unit_of;

/// Namespaced wraps an EventStore so all of its data is scoped to one project.
pub struct Namespaced<'a> {
    inner: Inner<'a>,
    project: String,
    /// Whose the events appended through this store are, `None` where nobody is named.
    stamp: Option<Stamp>,
    /// How the run of an append whose writer named none is found, `None` where `stamp` says it
    /// already ([`Namespaced::at_a_terminal`], [`Namespaced::of_critiques`]).
    find_run: Option<FindRun>,
}

/// The run some events appended to a store for whom a stamp names are of, `None` where there is none.
type FindRun = fn(&dyn EventStore, &Stamp, &[Event]) -> Result<Option<String>, Error>;

/// The store a [`Namespaced`] scopes: borrowed for the wrapper's life ([`Namespaced::new`]), or
/// held by it ([`Namespaced::owning`]).
enum Inner<'a> {
    Borrowed(&'a dyn EventStore),
    Held(std::sync::Arc<dyn EventStore>),
}

impl<'a> std::ops::Deref for Inner<'a> {
    type Target = dyn EventStore + 'a;

    /// The store, borrowed or held.
    fn deref(&self) -> &Self::Target {
        match self {
            Inner::Borrowed(inner) => *inner,
            Inner::Held(inner) => &**inner,
        }
    }
}

impl Namespaced<'static> {
    /// Scope `inner` to the named project, holding it: a scoped store of its own, which a caller
    /// can hold as the interface itself (`Arc<dyn EventStore>`) where no borrow outlives it.
    pub fn owning(inner: std::sync::Arc<dyn EventStore>, project: &str) -> Self {
        Self::scoping(Inner::Held(inner), project)
    }
}

impl<'a> Namespaced<'a> {
    /// Scope inner to the named project.
    pub fn new(inner: &'a dyn EventStore, project: &str) -> Self {
        Self::scoping(Inner::Borrowed(inner), project)
    }

    /// The one constructor both forms read: `inner` scoped to `project`'s streams
    /// ([`Namespaced::prefix_for`]).
    fn scoping(inner: Inner<'a>, project: &str) -> Self {
        Namespaced {
            inner,
            project: project.to_string(),
            stamp: None,
            find_run: None,
        }
    }

    /// This store with every event appended through it marked with `stamp` ([`Stamp::mark`]), none
    /// for `None` (spec 215): the one place a run's records, whoever writes them, say whose they
    /// are, but for one its writer says is another run's.
    pub fn stamped(mut self, stamp: Option<Stamp>) -> Self {
        self.stamp = stamp;
        self
    }

    /// This store for a person at a terminal of the clone `clone` names (spec 215): every event
    /// appended through it is marked with `clone` and, where its writer named no run, with the run
    /// live in that clone as the append is made, none where none is
    /// ([`rigger_domain::run::read::read_live_run_of`]). It is read again at each append, so a
    /// compare-and-append sent back by a run that started or was done behind its read names the run
    /// its event lands on.
    #[cfg(any(feature = "store", not(feature = "core")))]
    pub fn at_a_terminal(self, clone: Stamp) -> Self {
        use rigger_domain::run::{read::read_live_run_of, STREAM};
        Namespaced {
            find_run: Some(|store, clone, _| read_live_run_of(store, STREAM, clone)),
            ..self.stamped(Some(clone))
        }
    }

    /// This store of a project's critiques for the clone `clone` names (specs 215 and 232): every event
    /// appended through it is marked with `clone` and, where its writer named no run, with the critique
    /// the spawn id of its append's first event is of ([`unit_of`]), none where that holds no such id: an
    /// append holds records of one critique. One call holds a spec's meeting on each text its author
    /// changes it to, and a session started on one answers for the next, so the critique is read from
    /// each append and never once for the store.
    pub fn of_critiques(self, clone: Stamp) -> Self {
        Namespaced {
            find_run: Some(|_, _, events| {
                let spawn = events.first().and_then(|event| record_id_of(&event.data));
                Ok(spawn.and_then(|spawn| unit_of(&spawn).map(str::to_string)))
            }),
            ..self.stamped(Some(clone))
        }
    }

    /// The stamp `events` are marked with: this store's, and of the run found for them
    /// ([`Self::find_run`]) unless each of them names its own.
    fn stamp_of(&self, events: &[Event]) -> Result<Option<Stamp>, Error> {
        let named = |event: &Event| event.meta.contains_key(META_RUN_ID);
        let found = match (&self.stamp, self.find_run) {
            (Some(clone), Some(find_run)) if !events.iter().all(named) => {
                find_run(self, clone, events)?.map(|run| clone.of_run(&run, &[]))
            }
            _ => None,
        };
        Ok(found.or_else(|| self.stamp.clone()))
    }

    /// The stream-name prefix that scopes `project`'s streams: the wire form of the namespace,
    /// written here so a consumer takes it rather than re-spelling it.
    ///
    /// It is published because a store-level MAINTENANCE operation has to address a project's
    /// streams without going through the decorator: the delete of the derived events
    /// (`sqlite::Store::delete_derived`) works on the backend directly, since deleting rows and
    /// reclaiming the file are not interface operations. Reading the prefix from here rather than
    /// re-spelling `proj-<id>-` at the call site is what keeps that maintenance and every
    /// namespaced read and write on ONE SPELLING of the namespace, so a change to the wire form
    /// can never leave a maintenance command addressing streams that no longer exist.
    ///
    /// It is not yet the only site that spells the form: the one-time project-identity migration
    /// composes `proj-<id>-` itself for the two namespaces it renames BETWEEN (`main.rs`'s
    /// `migrate_project_identity`), because one of those two is a LEGACY identity that is not this
    /// project's identity any more. Taking the form from here is therefore the discipline this
    /// function offers every new consumer, and the state the tree is converging on - it is not an
    /// invariant that already holds everywhere, and stating it as one would put the next reader
    /// wrong about where to look after changing the form.
    ///
    /// WHAT ONE SPELLING IS NOT: a separator-free string prefix is not a boundary between ids
    /// where one is a prefix of another. `proj-alpha-` matches every stream of a project named
    /// `alpha-beta` too, and no predicate over this form can tell the two apart, because the
    /// boundary is ambiguous in the FORM: `alpha` + `-beta-run` and `alpha-beta` + `-run` are the
    /// same bytes. Every prefix-scoped read on this decorator - `read_all`, `subscribe_all`, and
    /// any caller-supplied filter prefix composed onto it - shares that property exactly.
    ///
    /// NOR ARE THE TWO SLICES BYTE-FOR-BYTE THE SAME PREDICATE, and the difference runs in the
    /// safe direction rather than being absent. The sqlite adapter's prefix-scoped reads match
    /// with SQL `LIKE '<prefix>%'` and no `ESCAPE` clause, so an `_` or a `%` inside a project id
    /// is a WILDCARD there - a project directory named `my_repo` gives a read slice that also
    /// matches `myXrepo`'s streams. The live selection a rebuild folds matches the prefix
    /// LITERALLY (`substr(stream, 1, length(?)) = ?`) and the migration names its one stream
    /// whole, so each reaches a subset of what those reads see, never a superset. For a command
    /// that deletes rows that is the direction to be wrong in: the migration can only ever reach
    /// a stream the project's own reads already reach.
    pub fn prefix_for(project: &str) -> String {
        format!("proj-{project}-")
    }

    /// The whole name `project`'s stream `stream` has in the store: [`Namespaced::prefix_for`],
    /// then the stream. Every write and read through this decorator names its stream so, and a
    /// read below it (a store's maintenance, a test's look at the raw rows) takes the name from
    /// here rather than composing it.
    pub fn scoped_name(project: &str, stream: &str) -> String {
        format!("{}{stream}", Self::prefix_for(project))
    }

    /// The namespace `project`'s critiques are recorded in, one of their own beside the project's, so
    /// that a critique's records never land on the stream a run folds.
    pub fn critiques_of(project: &str) -> String {
        format!("{project}-critique")
    }

    fn scoped(&self, stream: &str) -> String {
        Self::scoped_name(&self.project, stream)
    }

    /// Force the project namespace, composing it with any caller prefix
    /// (interpreted within the namespace).
    fn scope_filter(&self, filter: &Filter) -> Filter {
        let caller = filter.stream_prefix.as_deref().unwrap_or("");
        Filter {
            stream_prefix: Some(self.scoped(caller)),
        }
    }

    fn strip(&self, mut events: Vec<Event>) -> Vec<Event> {
        let prefix = Self::prefix_for(&self.project);
        for e in &mut events {
            if let Some(rest) = e.stream.strip_prefix(&prefix) {
                e.stream = rest.to_string();
            }
        }
        events
    }
}

impl EventStore for Namespaced<'_> {
    fn append(
        &self,
        stream: &str,
        expected: ExpectedRevision,
        events: &[Event],
    ) -> Result<Appended, Error> {
        // The report passes through untouched: it describes the events THIS caller
        // handed in, in the same order, and namespacing renames the stream and marks each event.
        let stream = self.scoped(stream);
        match self.stamp_of(events)? {
            Some(stamp) => {
                let marked: Vec<Event> = events.iter().map(|e| stamp.mark(e.clone())).collect();
                self.inner.append(&stream, expected, &marked)
            }
            None => self.inner.append(&stream, expected, events),
        }
    }

    fn read_stream(
        &self,
        stream: &str,
        from: Revision,
        dir: Direction,
    ) -> Result<Vec<Event>, Error> {
        let events = self.inner.read_stream(&self.scoped(stream), from, dir)?;
        Ok(self.strip(events))
    }

    fn read_all(
        &self,
        from: Position,
        dir: Direction,
        filter: &Filter,
    ) -> Result<Vec<Event>, Error> {
        let events = self.inner.read_all(from, dir, &self.scope_filter(filter))?;
        Ok(self.strip(events))
    }

    fn read_all_page(
        &self,
        from: Position,
        filter: &Filter,
        max: usize,
    ) -> Result<Vec<Event>, Error> {
        let events = self
            .inner
            .read_all_page(from, &self.scope_filter(filter), max)?;
        Ok(self.strip(events))
    }

    /// The whole log's head, never the namespace's: every append lands above it, whatever
    /// namespace it writes.
    fn log_head(&self) -> Result<Option<Position>, Error> {
        self.inner.log_head()
    }

    fn subscribe_all(&self, from: Position, filter: &Filter) -> Result<Subscription, Error> {
        let inner = self.inner.subscribe_all(from, &self.scope_filter(filter))?;
        Ok(strip_subscription(inner, Self::prefix_for(&self.project)))
    }

    fn subscribe_stream(&self, stream: &str, from: Revision) -> Result<Subscription, Error> {
        let inner = self.inner.subscribe_stream(&self.scoped(stream), from)?;
        Ok(strip_subscription(inner, Self::prefix_for(&self.project)))
    }

    fn last_position(&self, stream: &str, event_type: &str) -> Result<Option<Revision>, Error> {
        self.inner.last_position(&self.scoped(stream), event_type)
    }

    fn read_stream_typed(
        &self,
        stream: &str,
        from: Revision,
        selection: TypeSelection,
    ) -> Result<Vec<Event>, Error> {
        let events = self
            .inner
            .read_stream_typed(&self.scoped(stream), from, selection)?;
        Ok(self.strip(events))
    }

    fn read_stream_positions(
        &self,
        stream: &str,
        batch: usize,
        sink: &mut dyn FnMut(&[Position]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.inner
            .read_stream_positions(&self.scoped(stream), batch, sink)
    }
    /// Each batch is handed stripped of the namespace, as every other read of this wrapper hands
    /// its events.
    fn read_stream_batched(
        &self,
        stream: &str,
        from: Revision,
        batch: usize,
        sink: &mut EventBatchSink,
    ) -> Result<(), Error> {
        self.inner
            .read_stream_batched(&self.scoped(stream), from, batch, &mut |events, head| {
                sink(&self.strip(events.to_vec()), head)
            })
    }
    fn latest_in_group(&self, stream: &str, group: &str) -> Result<Option<GroupHead>, Error> {
        self.inner.latest_in_group(&self.scoped(stream), group)
    }

    fn read_group(&self, stream: &str, group: &str, after: Position) -> Result<Vec<Event>, Error> {
        let events = self.inner.read_group(&self.scoped(stream), group, after)?;
        Ok(self.strip(events))
    }

    fn read_by_record_id(
        &self,
        stream: &str,
        types: &[&str],
        id: &str,
    ) -> Result<Vec<Event>, Error> {
        let events = self
            .inner
            .read_by_record_id(&self.scoped(stream), types, id)?;
        Ok(self.strip(events))
    }

    fn read_question_records(&self, stream: &str) -> Result<Vec<Event>, Error> {
        let events = self.inner.read_question_records(&self.scoped(stream))?;
        Ok(self.strip(events))
    }

    fn whose(&self) -> Option<&Stamp> {
        self.stamp.as_ref()
    }
    fn new_id(&self) -> String {
        self.inner.new_id()
    }
}

/// Wrap a subscription so each delivered event has the namespace prefix stripped
/// from its stream. Owns the inner subscription; dropping the wrapper stops both.
fn strip_subscription(inner: Subscription, prefix: String) -> Subscription {
    inner.map(move |mut e| {
        if let Some(rest) = e.stream.strip_prefix(&prefix) {
            e.stream = rest.to_string();
        }
        e
    })
}

#[cfg(all(test, any(feature = "store", not(feature = "core"))))] // Namespaced's own tests need a real EventStore backend (sqlite); the wrapper itself stays pure/ungated above
mod tests {
    use super::*;
    use crate::eventstore::sqlite::Store;

    #[test]
    fn segregates_projects_and_strips_the_prefix() {
        let backend = Store::open(":memory:").unwrap();
        let alpha = Namespaced::new(&backend, "alpha");
        let beta = Namespaced::new(&backend, "beta");

        alpha
            .append(
                "run",
                ExpectedRevision::Any,
                &[Event::new("A1", b"a".to_vec())],
            )
            .unwrap();
        beta.append(
            "run",
            ExpectedRevision::Any,
            &[Event::new("B1", b"b".to_vec())],
        )
        .unwrap();

        let a = alpha
            .read_all(0, Direction::Forward, &Filter::default())
            .unwrap();
        assert_eq!(
            a.iter().map(|e| e.type_.as_str()).collect::<Vec<_>>(),
            ["A1"]
        );
        // the returned stream name is clean (prefix stripped), not "proj-alpha-run"
        assert_eq!(a[0].stream, "run");

        let b = beta
            .read_all(0, Direction::Forward, &Filter::default())
            .unwrap();
        assert_eq!(
            b.iter().map(|e| e.type_.as_str()).collect::<Vec<_>>(),
            ["B1"]
        );

        let a_run = alpha.read_stream("run", 0, Direction::Forward).unwrap();
        assert_eq!(a_run.len(), 1);
        assert_eq!(a_run[0].type_, "A1");
        assert_eq!(a_run[0].stream, "run");
    }

    /// The boundary lookup is scoped like every other read: each project answers its OWN
    /// stream's newest match, never a sibling project's same-named stream.
    #[test]
    fn the_boundary_lookup_answers_within_the_namespace() {
        let backend = Store::open(":memory:").unwrap();
        let alpha = Namespaced::new(&backend, "alpha");
        let beta = Namespaced::new(&backend, "beta");
        let ev = |t: &str| Event::new(t, b"{}".to_vec());
        alpha
            .append("run", ExpectedRevision::Any, &[ev("RunStarted"), ev("W")])
            .unwrap();
        beta.append(
            "run",
            ExpectedRevision::Any,
            &[ev("W"), ev("W"), ev("RunStarted")],
        )
        .unwrap();

        assert_eq!(alpha.last_position("run", "RunStarted").unwrap(), Some(0));
        assert_eq!(beta.last_position("run", "RunStarted").unwrap(), Some(2));
        assert_eq!(
            backend
                .last_position("proj-beta-run", "RunStarted")
                .unwrap(),
            Some(2),
            "the decorator asks the backend for the prefixed stream"
        );
        assert_eq!(backend.last_position("run", "RunStarted").unwrap(), None);
    }

    /// The page is scoped and stripped as every global read of the wrapper is, and its positions
    /// are the log's; the head is the whole log's, so a sibling project's append moves it.
    #[test]
    fn the_page_reads_within_the_namespace_and_the_head_is_the_whole_logs() {
        use crate::test_support::ev;
        let backend = Store::open(":memory:").unwrap();
        let alpha = Namespaced::new(&backend, "alpha");
        let beta = Namespaced::new(&backend, "beta");
        alpha
            .append(
                "run",
                ExpectedRevision::Any,
                &[ev("A0", "{}"), ev("A1", "{}")],
            )
            .unwrap();
        beta.append("run", ExpectedRevision::Any, &[ev("B0", "{}")])
            .unwrap();
        alpha
            .append("run", ExpectedRevision::Any, &[ev("A2", "{}")])
            .unwrap();
        for (from, max, expected) in [
            (1, 1, vec![("run", "A1", 2)]),
            (2, 1, vec![("run", "A2", 4)]),
            (
                0,
                3,
                vec![("run", "A0", 1), ("run", "A1", 2), ("run", "A2", 4)],
            ),
            (4, 1, vec![]),
        ] {
            let page = alpha.read_all_page(from, &Filter::default(), max).unwrap();
            assert_eq!(
                page.iter()
                    .map(|e| (e.stream.as_str(), e.type_.as_str(), e.position))
                    .collect::<Vec<_>>(),
                expected,
                "the page from {from} bounded at {max} holds alpha's events alone, unprefixed"
            );
        }
        assert_eq!(
            (alpha.log_head().unwrap(), beta.log_head().unwrap()),
            (Some(4), Some(4)),
            "each namespace answers the whole log's head"
        );
    }

    #[test]
    fn passes_the_contract() {
        let backend = Store::open(":memory:").unwrap();
        let scoped = Namespaced::new(&backend, "contract");
        crate::eventstore::contract::assert_contract(&scoped);
    }

    /// Every event of an append is marked with the stamp the store was composed with, under the
    /// caller's expectation still, and a store composed with none leaves each as it was handed in.
    #[test]
    fn a_store_composed_with_a_stamp_marks_each_event_appended_through_it() {
        use crate::test_support::ev;
        let stamp = Stamp::of_clone("/work/a", "host-a", None).of_run("run-a", &[]);
        for (case, stamp) in [("a stamp", Some(stamp)), ("none", None)] {
            let backend = Store::open(":memory:").unwrap();
            let scoped = Namespaced::new(&backend, "alpha").stamped(stamp.clone());
            let handed = [ev("A", "{}"), ev("B", "{}").with_meta("actor", "b")];
            scoped
                .append("run", ExpectedRevision::NoStream, &handed)
                .unwrap();
            let meta = |events: Vec<Event>| events.into_iter().map(|e| e.meta).collect::<Vec<_>>();
            let landed = meta(scoped.read_stream("run", 0, Direction::Forward).unwrap());
            let marked = |e: Event| stamp.as_ref().map_or(e.clone(), |stamp| stamp.mark(e));
            assert_eq!(landed, meta(handed.map(marked).to_vec()), "{case}");
            assert!(
                matches!(
                    scoped.append("run", ExpectedRevision::NoStream, &[ev("C", "{}")]),
                    Err(Error::Conflict { .. })
                ),
                "{case}: the expectation holds"
            );
        }
    }

    /// WHAT A TERMINAL'S STORE APPENDS IS OF THE RUN LIVE AS IT LANDS (spec 215): one store, given its
    /// clone's stamp once, names no run before the clone starts one, that run while it is live and
    /// none once it is done, the clone every time; and a batch whose writer named each record's run
    /// keeps it, no run read for it.
    #[test]
    fn a_terminals_store_names_the_run_live_in_its_clone_at_each_append() {
        use crate::test_support::{ev, run_started, ReadCountingStore};
        let clone = Stamp::of_clone("/work/a", "host-a", None);
        let backend = Store::open(":memory:").unwrap();
        let counting = ReadCountingStore::new(&backend);
        let terminal = Namespaced::new(&counting, "alpha").at_a_terminal(clone.clone());
        let run = Namespaced::new(&backend, "alpha").stamped(Some(clone.of_run("run-a", &[])));
        let append = |store: &Namespaced, event: Event| {
            store
                .append("run", ExpectedRevision::Any, &[event])
                .unwrap();
            store
                .read_stream("run", 0, Direction::Forward)
                .unwrap()
                .pop()
                .unwrap()
                .meta
        };
        let unit = |type_: &str| ev(type_, r#"{"id":"u1"}"#);
        let of_none = clone.mark(ev("Any", "{}")).meta;
        let of_the_run = clone.of_run("run-a", &[]).mark(ev("Any", "{}")).meta;

        assert_eq!(append(&terminal, ev("Any", "{}")), of_none, "before a run");
        append(&run, run_started("run-a", &[]));
        append(&run, unit("UnitStarted"));
        assert_eq!(append(&terminal, ev("Any", "{}")), of_the_run, "a live run");
        append(&run, unit("UnitIntegrated"));
        assert_eq!(append(&terminal, ev("Any", "{}")), of_none, "a done run");

        let read_so_far = counting.reads().len();
        let named = ev("Any", "{}").with_meta(META_RUN_ID, "run-0");
        terminal
            .append("run", ExpectedRevision::Any, std::slice::from_ref(&named))
            .unwrap();
        assert_eq!(counting.reads().len(), read_so_far, "the writer said");
        let landed = run.read_stream("run", 0, Direction::Forward).unwrap().pop();
        assert_eq!(landed.unwrap().meta, clone.mark(named).meta);
    }

    /// WHOSE A CRITIQUE'S RECORDS ARE (specs 215 and 232): one store of a project's critiques, given its
    /// clone's stamp once, names on each record the critique its spawn is of, whichever texts one call
    /// holds the meeting on, and none on a record that names no spawn; what a writer said of its run
    /// stands.
    #[test]
    fn a_critiques_store_names_on_each_record_the_critique_its_spawn_is_of() {
        use crate::test_support::ev;
        let clone = Stamp::of_clone("/work/a", "host-a", None);
        let backend = Store::open(":memory:").unwrap();
        let critiques = Namespaced::new(&backend, "alpha").of_critiques(clone.clone());
        let turn = |critique: &str| {
            let data = format!(r#"{{"id":"{critique}/seat:builder#1"}}"#);
            ev("SpawnResult", &data)
        };
        let said = || turn("critique-b").with_meta(META_RUN_ID, "critique-c");
        // (a record, the critique it is of, none for none)
        let rows = [
            ("a turn", turn("critique-a"), "critique-a"),
            ("a turn on another text", turn("critique-b"), "critique-b"),
            ("a turn whose writer names its run", said(), "critique-c"),
            ("a record of no spawn", ev("Any", r#"{"id":"bare"}"#), ""),
            ("a record with no id", ev("Any", "{}"), ""),
        ];
        for (case, event, critique) in rows {
            critiques
                .append("run", ExpectedRevision::Any, std::slice::from_ref(&event))
                .unwrap();
            let landed = critiques.read_stream("run", 0, Direction::Forward).unwrap();
            let marked = clone.of_run(critique, &[]).mark(event);
            assert_eq!(landed.last().unwrap().meta, marked.meta, "{case}");
        }
    }

    /// What each read of the run hands back over one store: the log positions of the run with the
    /// knowledge it carries over, with the questions it carries over, of the run alone, and of its
    /// starts and notes; the run's id; and the revision its open hold stands at.
    type RunReads = ([Vec<Position>; 4], String, Option<Revision>);

    /// Every read of the run over `store`, each asked once.
    fn reads_of(store: &dyn EventStore) -> RunReads {
        use crate::test_support::positions_of;
        use rigger_domain::run::read::*;
        let (current, run) = read_current_run(store, "run").unwrap();
        let id = read_current_run_id(store, "run").unwrap();
        assert_eq!(id.unwrap_or_default(), run, "the id read alone");
        let hold = read_current_hold(store, "run").unwrap();
        let (at_head, _) = read_current_hold_at_head(store, "run").unwrap();
        assert_eq!(at_head, hold, "the hold read at the head");
        let typed = read_current_run_typed(store, "run", &["RunStarted", "RunNote"]);
        let events = [
            read_run(store, "run").unwrap(),
            read_run_with_questions(store, "run").unwrap(),
            current,
            typed.unwrap(),
        ];
        let positions = events.each_ref().map(|events| positions_of(events));
        (positions, run, hold.map(|hold| hold.revision))
    }

    /// The stamp of the run `run` of the clone at `clone`, of the clone alone where `run` is empty.
    fn whose(run: &str, clone: &str) -> Option<Stamp> {
        Some(Stamp::of_clone(clone, "host", None).of_run(run, &[]))
    }

    /// EVERY READ OF THE RUN IS OF THE READER'S OWN (spec 215): given two clones' runs live on one
    /// record, their records interleaved and their units of one name, when each clone's driver and a
    /// terminal in it read the run, then each read hands back that clone's run and, of the other,
    /// only the knowledge it carries over; a clone that has started no run reads none, and a store
    /// that names nobody the newest run.
    #[test]
    fn each_clone_reads_its_own_run_among_anothers_records() {
        use crate::test_support::{
            a_question, ev, ev_value, group_looked_in, raising, run_started, CountedRead,
            ReadCountingStore,
        };
        let unit = || ev("UnitStarted", r#"{"id":"u1"}"#);
        let asks = |id: &str| ev_value("DecisionMade", raising(id, "wait?", &a_question()));
        let (a, b) = (whose("run-a", "/work/a"), whose("run-b", "/work/b"));
        let backend = Store::open(":memory:").unwrap();
        let log = [
            (&a, run_started("run-a", &[])),
            (&a, unit()),
            (&b, run_started("run-b", &[])),
            (&b, unit()),
            (&b, ev("DecisionMade", r#"{"id":"d-b"}"#)),
            (&a, asks("q-a")),
            (&b, asks("q-b")),
            (&b, ev("RunHeld", "{}")),
            (&a, ev("RunNote", "{}")),
            (&b, ev("RunNote", "{}")),
            (
                &whose("", "/work/a"),
                ev("DecisionMade", r#"{"id":"d-project"}"#),
            ),
        ];
        for (stamp, event) in log {
            let store = Namespaced::new(&backend, "p").stamped(stamp.clone());
            store
                .append("run", ExpectedRevision::Any, &[event])
                .unwrap();
        }
        let of_a = [
            vec![1, 2, 5, 6, 7, 9, 11],
            vec![1, 2, 6, 7, 9],
            vec![1, 2, 6, 9],
            vec![1, 9],
        ];
        let of_b = [
            vec![3, 4, 5, 6, 7, 8, 10, 11],
            vec![3, 4, 5, 6, 7, 8, 10],
            vec![3, 4, 5, 7, 8, 10],
            vec![3, 10],
        ];
        let of_c = [vec![5, 6, 7, 11], vec![6, 7], vec![], vec![]];
        // (the reader, whose store it reads through, what it reads)
        let rows: [(&str, Option<Stamp>, RunReads); 6] = [
            ("a's driver", a, (of_a.clone(), "run-a".into(), None)),
            (
                "a's terminal",
                whose("", "/work/a"),
                (of_a, "run-a".into(), None),
            ),
            ("b's driver", b, (of_b.clone(), "run-b".into(), Some(7))),
            (
                "b's terminal",
                whose("", "/work/b"),
                (of_b.clone(), "run-b".into(), Some(7)),
            ),
            (
                "a clone that started no run",
                whose("", "/work/c"),
                (of_c, String::new(), None),
            ),
            ("nobody", None, (of_b, "run-b".into(), Some(7))),
        ];
        for (reader, stamp, reads) in rows {
            let store = Namespaced::new(&backend, "p").stamped(stamp);
            assert_eq!(reads_of(&store), reads, "{reader}");
        }

        // What a hold's poll costs beside a newer run, for one whose start is in no group: the look in
        // its clone's group, the newest start, which is not its own, the starts that find its own, and
        // the types it folds from there.
        let counting = ReadCountingStore::new(&backend);
        let store = Namespaced::new(&counting, "p").stamped(whose("run-a", "/work/a"));
        rigger_domain::run::read::read_current_hold(&store, "run").unwrap();
        let typed = |from, types: &[&str], materialized| CountedRead::Typed {
            stream: "proj-p-run".to_string(),
            from,
            only: true,
            types: types.iter().map(|t| t.to_string()).collect(),
            materialized,
        };
        let hold = ["RunStarted", "RunHeld", "RunReleased"];
        let newest = CountedRead::LastPosition {
            stream: "proj-p-run".to_string(),
            event_type: "RunStarted".to_string(),
        };
        assert_eq!(
            counting.reads(),
            [
                group_looked_in("proj-p-run", "/work/a", None),
                vec![
                    newest,
                    typed(2, &["RunStarted"], 1),
                    typed(0, &["RunStarted"], 2),
                    typed(0, &hold, 3),
                ]
            ]
            .concat()
        );
    }

    /// A RUN FROM BEFORE THE STAMPS IS EVERY CLONE'S UNTIL A STAMPED ONE FOLLOWS IT (spec 215): given
    /// one, live, then the same record once another clone's run starts, when a terminal, the driver
    /// that resumed it and that other clone read the run, then all read it at first, and from then
    /// on only its own driver does.
    #[test]
    fn a_run_from_before_the_stamps_is_every_clones_until_a_stamped_one_starts() {
        use crate::test_support::{ev, run_started};
        let backend = Store::open(":memory:").unwrap();
        let old = [
            ev("RunStarted", r#"{"run":"old"}"#),
            ev("UnitStarted", r#"{"id":"u1"}"#),
        ];
        Namespaced::new(&backend, "p")
            .append("run", ExpectedRevision::Any, &old)
            .unwrap();
        let readers = [
            ("its driver", whose("old", "/work/a")),
            ("a terminal", whose("", "/work/a")),
            ("another clone", whose("", "/work/b")),
            ("nobody", None),
        ];
        let current = |stamp: &Option<Stamp>| {
            let store = Namespaced::new(&backend, "p").stamped(stamp.clone());
            let ([_, _, current, _], run, _) = reads_of(&store);
            (current, run)
        };
        for (reader, stamp) in &readers {
            assert_eq!(current(stamp), (vec![1, 2], "old".into()), "{reader}");
        }
        Namespaced::new(&backend, "p")
            .stamped(whose("run-b", "/work/b"))
            .append("run", ExpectedRevision::Any, &[run_started("run-b", &[])])
            .unwrap();
        let theirs = || (vec![3], "run-b".to_string());
        let after = [
            (vec![1, 2], "old".to_string()),
            (vec![], String::new()),
            theirs(),
            theirs(),
        ];
        for ((reader, stamp), read) in readers.iter().zip(after) {
            assert_eq!(current(stamp), read, "{reader}, once b's started");
        }
    }

    /// The owning form is a store of its own, held as the interface: it passes the contract, and it
    /// scopes to the namespace the borrowing form writes, reading its project's events alone.
    #[test]
    fn the_owning_form_is_held_as_the_interface_and_scopes_as_the_borrowing_form() {
        use crate::test_support::ev;
        use std::sync::Arc;
        let contract: Arc<dyn EventStore> = Arc::new(Namespaced::owning(
            Arc::new(Store::open(":memory:").unwrap()),
            "contract",
        ));
        crate::eventstore::contract::assert_contract(&*contract);

        let backend: Arc<dyn EventStore> = Arc::new(Store::open(":memory:").unwrap());
        let alpha: Arc<dyn EventStore> =
            Arc::new(Namespaced::owning(Arc::clone(&backend), "alpha"));
        Namespaced::new(&*backend, "beta")
            .append("run", ExpectedRevision::Any, &[ev("B0", "{}")])
            .unwrap();
        Namespaced::new(&*backend, "alpha")
            .append("run", ExpectedRevision::Any, &[ev("A1", "{}")])
            .unwrap();
        assert_eq!(
            alpha
                .read_all(0, Direction::Forward, &Filter::default())
                .unwrap()
                .iter()
                .map(|e| (e.stream.as_str(), e.type_.as_str(), e.position))
                .collect::<Vec<_>>(),
            vec![("run", "A1", 2)],
            "the owning form reads alpha's events alone, unprefixed"
        );
    }
}
