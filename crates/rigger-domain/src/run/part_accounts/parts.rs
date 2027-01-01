#[cfg(test)]
mod tests {
    use super::super::tests::{began, landing, log, over, telling, tells};
    use super::super::{Renames, LIFE_TYPES};
    use super::*;
    use crate::code_view::FactsView;
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::prompt_surface::{
        PART_CANNOT_TELL, PART_NOT_RECORDED, PART_REVIEW_ENDED, PART_REVIEW_TO_COME, PART_UNSEEN,
        PART_WHOLE, PART_WITH, PART_WRITTEN,
    };
    use crate::run::accounts::Says;
    use crate::run::{STREAM, TYPE_RUN_STARTED};
    use crate::test_support::{view_of_parts, CountedRead, LineSeen, ReadCountingStore};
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
        }
    }

    /// WHAT IS RECORDED with each account of a part: the members the writer's graph has in the part that holds
    /// the member it names, by the name that member had before its own tree renamed it too, and which account
    /// of that part exists for it; where the graph cannot be read, that they could not be, and which existed
    /// only where there is none of any part of that kind. One that names a member of none, or of several, and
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
            renamed: None,
        };
        let none = Vec::new;
        let refused =
            |at: &str, why: &str| Err(fill(ACCOUNT_REFUSED_PART, &[("at", at), ("why", why)]));
        let in_none = |member: &str, of: &str| {
            fill(ACCOUNT_REFUSED_IN_NONE, &[("member", member), ("of", of)])
        };
        let several = [
            ("member", "src/a.rs"),
            ("parts", "concept/1/0, concept/1/1"),
        ];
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
                "by the name the writer's tree gave the member",
                earlier.clone(),
                another(),
                true,
                vec![group("src/new.rs::f")],
                Ok(vec![of_a()]),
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
        let graph = Parts::of(&view);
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
            let graph = can_be_read.then_some(&graph);
            let given = accounts.known(graph, &writer, &files).into_iter();
            let given: Vec<_> = given.map(|(part, lines)| (part, brief(lines))).collect();
            assert_eq!(given, expected, "{case}");
        }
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
}
