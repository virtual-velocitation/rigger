//! WHAT A CLONE CHOSE TO LISTEN TO (spec 223), beside what its work gives it. A choice, and the end of
//! one, is a [`TYPE_DECISION_MADE`] made at a terminal, in the group [`GROUP`], whose [`LISTENING_KEY`]
//! holds the label and whether the clone it is of chooses it from then on. This module holds the event
//! that records one ([`choice`]), what every one on the record comes to ([`chosen`]) and the one test of
//! whether a record is one ([`is_a_listening`]). It is pure and reads no clock: the persistence crate's
//! `listening_store` appends one, and [`crate::run::read::read_chosen`] reads them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{Event, META_GROUP};
use crate::labels::Label;
use crate::questions::made_at_a_terminal;
use crate::run::stamp::{clone_of, owned, CloneId};

/// The group every choice is recorded in, so they are found without reading the log.
pub const GROUP: &str = "listening";

/// The key a [`TYPE_DECISION_MADE`] carries a [`Choice`] under.
pub(crate) const LISTENING_KEY: &str = "listening";

/// What `rigger listen` is asked to do.
pub enum Asked {
    Show,
    Listen(Label),
    Stop(Label),
}

/// What [`LISTENING_KEY`] holds: the label, and whether the clone chooses it or ends that.
#[derive(Serialize, Deserialize)]
struct Choice {
    label: Label,
    chosen: bool,
}

/// Every label a choice has named, an ended one's included, each with the clones that choose it now.
pub type Chosen = BTreeMap<Label, BTreeSet<CloneId>>;

/// The event under the fresh id `id` by which the clone that appends it chooses to listen to `label`,
/// or, not `chosen`, ends that.
pub fn choice(id: &str, label: &Label, chosen: bool) -> Event {
    let mut event = Event::new(TYPE_DECISION_MADE, Vec::new()).with_meta(META_GROUP, GROUP);
    let does = if chosen { "listens" } else { "stops listening" };
    let data = json!({
        "id": format!("listening-{id}"),
        "summary": format!("{does} to {label}"),
        LISTENING_KEY: Choice { label: label.clone(), chosen },
    });
    event.data = data.to_string().into_bytes();
    event
}

/// The choice `event` records, `None` for any other record.
fn choice_of(event: &Event) -> Option<Choice> {
    let mut data = made_at_a_terminal(event)?;
    serde_json::from_value(data.get_mut(LISTENING_KEY)?.take()).ok()
}

/// Whether `event` records a choice to listen or its end ([`choice`]), which rules nothing.
pub fn is_a_listening(event: &Event) -> bool {
    choice_of(event).is_some()
}

/// WHAT EACH CLONE CHOOSES by `events`, the choices recorded in log order: the last that names a label
/// says whether the clone it is of listens to it.
pub fn chosen(events: &[Event]) -> Chosen {
    let mut labels = Chosen::new();
    for event in events {
        let (Some(choice), Some(clone)) = (choice_of(event), clone_of(event)) else {
            continue;
        };
        let by = labels.entry(choice.label).or_default();
        if choice.chosen {
            by.insert(owned(clone));
        } else {
            by.remove(&owned(clone));
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::stamp::Stamp;
    use crate::spawn::META_SPAWN;

    /// The choice of `label` the clone `/work/<name>` records.
    fn by(name: &str, label: &str, chosen: bool) -> Event {
        let clone = Stamp::of_clone(&format!("/work/{name}"), "host", None);
        clone.mark(choice("1", &label.parse().unwrap(), chosen))
    }

    /// Each clone's own last word on a label stands, and a label stays named once its last listener ends
    /// it; one never chosen is named by its end all the same.
    #[test]
    fn a_clone_chooses_a_label_until_it_ends_that_very_one() {
        let log = [
            by("a", "topic:x", true),
            by("b", "topic:x", true),
            by("a", "topic:x/y", true),
            by("b", "topic:x", false),
            by("a", "topic:x", true),
            by("a", "topic:x/y", false),
            by("b", "tag:t", false),
            by("b", "tag:t", true),
            by("a", "tag:u", false),
        ];
        let named = chosen(&log).into_iter().map(|(label, clones)| {
            let paths: Vec<String> = clones.into_iter().map(|(path, _)| path).collect();
            (label.to_string(), paths.join(" "))
        });
        let expected = [
            ("topic:x", "/work/a"),
            ("topic:x/y", ""),
            ("tag:t", "/work/b"),
            ("tag:u", ""),
        ];
        let expected = expected.map(|(label, by)| (label.to_string(), by.to_string()));
        assert_eq!(named.collect::<Vec<_>>(), expected);
    }

    /// A choice says in its summary what it does; the same record of a spawn, or of another type or
    /// holding no label, is none and chooses nothing.
    #[test]
    fn only_an_orchestrators_record_of_a_choice_is_one() {
        for (chosen, summary) in [
            (true, "listens to spec:42"),
            (false, "stops listening to spec:42"),
        ] {
            let event = by("a", "spec:042", chosen);
            let data = event.decode::<serde_json::Value>().unwrap();
            let expected = json!({
                "id": "listening-1",
                "summary": summary,
                "listening": {"label": "spec:42", "chosen": chosen},
            });
            assert_eq!(data, expected);
            assert!(is_a_listening(&event), "{summary}");
        }
        let made = || by("a", "tag:t", true);
        let mut untyped = made();
        untyped.type_ = "LessonLearned".to_string();
        let mut unlabelled = made();
        unlabelled.data = br#"{"id":"l","listening":{"label":"t","chosen":true}}"#.to_vec();
        let agents = made().with_meta(META_SPAWN, "u/worker#0");
        for (case, event) in [
            ("another type", untyped),
            ("no label", unlabelled),
            ("a spawn's", agents),
        ] {
            assert!(!is_a_listening(&event), "{case}");
            assert_eq!(chosen(&[event]), Chosen::new(), "{case}");
        }
    }
}
