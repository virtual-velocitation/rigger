//! LABELS (spec 223): what a message says it is about, and what a clone listens to. A [`Label`] is
//! written `<kind>:<value>`, of one of six kinds, and is read here alone; [`Label::meets`] is the one
//! rule by which what a message is about is what a clone listens to, which [`Listens`] holds.

use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::contextgraph::query::referenced_id;

/// What a label names, in the order a message's labels are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A path whose parts narrow it.
    Topic,
    Tag,
    File,
    /// A spec's number.
    Spec,
    Run,
    /// An orchestrator's name.
    To,
}

/// Each kind and the word a label spells it with.
const KINDS: [(Kind, &str); 6] = [
    (Kind::Topic, "topic"),
    (Kind::Tag, "tag"),
    (Kind::File, "file"),
    (Kind::Spec, "spec"),
    (Kind::Run, "run"),
    (Kind::To, "to"),
];

/// One label. Two that name one thing are equal: a spec by its number however many zeros lead it, and
/// a file whichever of its lines is cited and with a leading `./` or without. A file is named by its path
/// from the project's root, as a run records the files its pieces name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Label {
    kind: Kind,
    value: String,
}

impl Label {
    pub fn new(kind: Kind, value: &str) -> Self {
        let value = match kind {
            Kind::File => referenced_id(value).trim_start_matches("./"),
            Kind::Spec => spec_name(value),
            _ => value,
        };
        Label {
            kind,
            value: value.to_string(),
        }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// What it names, of its kind.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// The label of the spec whose file is at `path`, `None` for a path that names no file, as a run of
    /// no spec has.
    pub fn of_spec(path: &str) -> Option<Self> {
        let stem = Path::new(path).file_stem()?.to_str()?;
        Some(Label::new(Kind::Spec, stem))
    }

    /// The label of the spec `reference`, a place a record names, is a file of: a Markdown file of a
    /// `specs` directory, `None` for any other place.
    pub fn of_named_spec(reference: &str) -> Option<Self> {
        let path = referenced_id(reference);
        let file = Path::new(path);
        let in_specs = file.parent().and_then(Path::file_name) == Some("specs".as_ref());
        // shortcut: the name of `rigger`'s default specs location, which a test there holds to it; read the
        // configured one when a project moves it
        let is_spec = in_specs && file.extension() == Some("md".as_ref());
        is_spec.then(|| Label::of_spec(path)).flatten()
    }

    /// The label of the file each of `places` is, as a record names what it is about.
    pub fn of_files<'a>(
        places: impl Iterator<Item = &'a str> + 'a,
    ) -> impl Iterator<Item = Self> + 'a {
        places.map(|place| Label::new(Kind::File, place))
    }

    /// What `args`, the arguments of a peers read, ask for: each the label it spells, else the file it
    /// names. One that opens with a label's kind and is no label is refused with why, since it would
    /// read as a file nothing names.
    pub fn asked(args: &[String]) -> Result<BTreeSet<Self>, String> {
        let is_meant_as_one = |arg: &str| {
            let word = arg.split_once(':').map(|(word, _)| word);
            KINDS.iter().any(|(_, spelled)| word == Some(spelled))
        };
        let read = |arg: &String| match arg.parse() {
            Err(why) if is_meant_as_one(arg) => Err(why),
            read => Ok(read.unwrap_or_else(|_| Label::new(Kind::File, arg))),
        };
        args.iter().map(read).collect()
    }

    /// Whether a message about this label is one for who listens to `listening`: to the label itself, or,
    /// for a topic, to one it lies under.
    pub fn meets(&self, listening: &Label) -> bool {
        let is_under = || self.kind == Kind::Topic && lies_under(&self.value, &listening.value);
        self.kind == listening.kind && (self.value == listening.value || is_under())
    }
}

/// Whether what is about the labels `about` is for who listens to `listening`: one of the first meets one of
/// the second ([`Label::meets`]).
pub fn any_meets(about: &BTreeSet<Label>, listening: &BTreeSet<Label>) -> bool {
    let is_heard = |label: &Label| listening.iter().any(|heard| label.meets(heard));
    about.iter().any(is_heard)
}

/// Whether `path` lies under `dir` by whole parts, each written without a closing `/`; no path lies under
/// itself.
pub(crate) fn lies_under(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// What one clone listens to: the labels it chose, and those its work gives it. One may be both.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listens {
    pub chosen: BTreeSet<Label>,
    pub given: BTreeSet<Label>,
}

impl Listens {
    /// Those by which a message about `label` is one for the clone ([`Label::meets`]).
    pub fn covering<'a>(&'a self, label: &'a Label) -> impl Iterator<Item = &'a Label> {
        let all = self.chosen.iter().chain(&self.given);
        all.filter(|listening| label.meets(listening))
    }

    /// Whether a message about `about` is one for the clone ([`any_meets`]).
    pub fn hears(&self, about: &BTreeSet<Label>) -> bool {
        any_meets(about, &self.chosen) || any_meets(about, &self.given)
    }

    /// Whether any file of the clone's live run is known, so that its work gives it one to listen to;
    /// `None` with no run live in it.
    pub fn files_known(&self) -> Option<bool> {
        let gives = |kind| self.given.iter().any(|label| label.kind() == kind);
        gives(Kind::Run).then(|| gives(Kind::File))
    }
}

/// What a spec is called in a label: the number `stem`, its file's name without the extension, starts
/// with, or that name whole where it starts with none.
fn spec_name(stem: &str) -> &str {
    let after = stem.trim_start_matches(|c: char| c.is_ascii_digit());
    let number = &stem[..stem.len() - after.len()];
    match number.trim_start_matches('0') {
        "" if number.is_empty() => stem,
        "" => "0",
        number => number,
    }
}

impl FromStr for Label {
    type Err = String;

    /// `text` as a label, or why it is none: its kind is none of the six, its value is blank or holds a
    /// character no line shows, or it is a topic with an empty part.
    fn from_str(text: &str) -> Result<Self, String> {
        let read = || {
            let (word, value) = text.split_once(':')?;
            let (kind, _) = KINDS.into_iter().find(|(_, spelled)| *spelled == word)?;
            let value = value.trim();
            let is_whole = kind != Kind::Topic || value.split('/').all(|part| !part.is_empty());
            let is_one = !value.is_empty() && !value.contains(char::is_control) && is_whole;
            let label = is_one.then(|| Label::new(kind, value))?;
            (!label.value.is_empty()).then_some(label)
        };
        read().ok_or_else(|| {
            let kinds = KINDS.map(|(_, word)| word).join(", ");
            format!("{text:?} is no label: one is `<kind>:<value>`, its kind one of {kinds}")
        })
    }
}

impl TryFrom<String> for Label {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Label> for String {
    fn from(label: Label) -> Self {
        label.to_string()
    }
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let spelled = KINDS.iter().find(|(kind, _)| *kind == self.kind);
        write!(f, "{}:{}", spelled.map_or("", |(_, word)| word), self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A label reads as it is written, a spec's by its number and a file's without the lines cited; and
    /// what names none of the six kinds or nothing of one is refused, naming them all.
    #[test]
    fn a_label_is_a_kind_and_a_value() {
        for (text, shown) in [
            ("topic:release/notes", "topic:release/notes"),
            ("tag: a tag ", "tag:a tag"),
            ("file:src/a.rs", "file:src/a.rs"),
            ("file:src/a.rs:12-20", "file:src/a.rs"),
            ("file:./src/a.rs", "file:src/a.rs"),
            ("spec:223", "spec:223"),
            ("spec:0042", "spec:42"),
            ("spec:000", "spec:0"),
            ("spec:223-a-message", "spec:223"),
            ("spec:the-page", "spec:the-page"),
            ("run:a-1", "run:a-1"),
            ("to:C:/a", "to:C:/a"),
        ] {
            let label: Label = text.parse().unwrap();
            assert_eq!(label.to_string(), shown, "{text}");
            assert_eq!(shown.parse(), Ok(label), "{text}");
        }
        for text in [
            "",
            "release",
            ":a",
            "Tag:a",
            "kind:a",
            "tag:",
            "tag: ",
            "tag:a\nb",
            "file:./",
            "topic:/a",
            "topic:a/",
            "topic:a//b",
        ] {
            let why = format!(
                "{text:?} is no label: one is `<kind>:<value>`, its kind one of topic, tag, file, \
                 spec, run, to"
            );
            assert_eq!(text.parse::<Label>(), Err(why));
        }
    }

    /// The spec of a run is named by its file: its number, else its name; and no path names none.
    #[test]
    fn a_specs_label_is_the_number_its_file_starts_with() {
        for (path, label) in [
            ("specs/223-a-message.md", Some("spec:223")),
            ("specs/042.md", Some("spec:42")),
            ("specs/v1.2-plan.md", Some("spec:v1.2-plan")),
            ("", None),
        ] {
            let of_spec = Label::of_spec(path).map(String::from);
            assert_eq!(of_spec.as_deref(), label, "{path}");
        }
    }

    /// A record names a spec by a Markdown file of a `specs` directory, and by no other place.
    #[test]
    fn a_record_names_a_spec_by_its_file() {
        for (place, label) in [
            ("specs/223-a-message.md", Some("spec:223")),
            ("docs/specs/042.md:3-9", Some("spec:42")),
            ("docs/plans/223-plan.md", None),
            ("specs/223.rs", None),
            ("specs/old/223-a.md", None),
            ("223-a.md", None),
        ] {
            let named = Label::of_named_spec(place).map(String::from);
            assert_eq!(named.as_deref(), label, "{place}");
        }
    }

    /// An argument that spells a label asks for it, and any other for the file it names, but for one that
    /// opens with a label's kind and is no label.
    #[test]
    fn what_is_asked_for_is_a_label_or_a_file() {
        for (argument, label) in [
            ("tag:a", Some("tag:a")),
            ("file:src/a.rs", Some("file:src/a.rs")),
            ("src/a.rs:12", Some("file:src/a.rs")),
            ("./src/a.rs", Some("file:src/a.rs")),
            ("kind:a", Some("file:kind:a")),
            ("topic", Some("file:topic")),
            ("topics:a/", Some("file:topics:a/")),
            ("topic:a/", None),
            ("tag:", None),
        ] {
            let asked = Label::asked(&["tag:b".to_string(), argument.to_string()]);
            let expected = match label {
                Some(label) => Ok(["tag:b", label].map(|text| text.parse().unwrap()).into()),
                None => Err(argument.parse::<Label>().unwrap_err()),
            };
            assert_eq!(asked, expected, "{argument}");
        }
        assert_eq!(Label::asked(&[]), Ok(BTreeSet::new()));
    }

    /// THE ONE RULE: a label meets itself alone, and a topic every topic it lies under too, by whole
    /// parts; none meets one of another kind.
    #[test]
    fn a_topic_meets_each_topic_it_lies_under_and_any_other_label_itself_alone() {
        for (about, listening, meets) in [
            ("topic:release/notes", "topic:release/notes", true),
            ("topic:release/notes/en", "topic:release", true),
            ("topic:release/notes", "topic:release", true),
            ("topic:release", "topic:release/notes", false),
            ("topic:released", "topic:release", false),
            ("topic:a/release", "topic:release", false),
            ("tag:release", "topic:release", false),
            ("topic:release/notes", "tag:release", false),
            ("tag:release/notes", "tag:release", false),
            ("file:src/a.rs", "file:src", false),
            ("spec:022", "spec:22", true),
            ("to:docs", "to:docs", true),
            ("to:docs", "to:doc", false),
        ] {
            let [about, listening] = [about, listening].map(|text| text.parse::<Label>().unwrap());
            assert_eq!(about.meets(&listening), meets, "{about} {listening}");
        }
    }
}
