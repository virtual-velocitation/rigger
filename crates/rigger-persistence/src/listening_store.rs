//! The store half of [`rigger_domain::listening`] (spec 223): a clone chooses a label to listen to
//! ([`listen`]) or ends that ([`stop`]), each a record on the project's record that a send reads as it
//! lands ([`crate::message_store::say`]), and is told what it listens to beside every label named on the
//! record and who chose it ([`listing`]).

use std::collections::{BTreeMap, BTreeSet};

use rigger_domain::labels::{Label, Listens};
use rigger_domain::listening::{choice, Chosen};
use rigger_domain::messages::{message, Named, GROUP};
use rigger_domain::run::read::{read_chosen, read_listening};
use rigger_domain::run::stamp::CloneId;
use rigger_os::host::clone_is_gone;

use crate::eventstore::{Error, EventStore, ExpectedRevision};
use crate::message_store::who_recorded;
use crate::run::STREAM;

/// Have `clone`, the one `store` appends for, listen to `label` from now on: whether it did not choose
/// that already, when nothing is recorded.
pub fn listen(store: &dyn EventStore, clone: &CloneId, label: &Label) -> Result<bool, Error> {
    let chosen = read_chosen(store, STREAM)?;
    if chosen.get(label).is_some_and(|by| by.contains(clone)) {
        return Ok(false);
    }
    record(store, label, true).map(|()| true)
}

/// End the choice of `clone`, the one `store` appends for, to listen to `label`: whether it had chosen
/// that very label, without which nothing is recorded, and what it listens to beside that choice.
pub fn stop(
    store: &dyn EventStore,
    clone: &CloneId,
    label: &Label,
) -> Result<(bool, Listens), Error> {
    let (_, _, mut listens) = heard(store, clone)?;
    let had = listens.chosen.remove(label);
    if had {
        record(store, label, false)?;
    }
    Ok((had, listens))
}

/// Append the choice of `label`, or its end.
fn record(store: &dyn EventStore, label: &Label, chosen: bool) -> Result<(), Error> {
    let appended = store.append(
        STREAM,
        ExpectedRevision::Any,
        &[choice(&store.new_id(), label, chosen)],
    )?;
    appended.one("the choice to listen").map(drop)
}

/// What a clone listens to, and what is named on the record it is on.
pub struct Listing {
    pub listens: Listens,
    /// Every label a message or a choice has named, each with the orchestrators, by name, that choose
    /// that very label, those of a clone that is gone left out: nobody reads there.
    pub labels: BTreeMap<Label, BTreeSet<String>>,
}

/// WHAT `clone` LISTENS TO, beside every label named on the record.
pub fn listing(store: &dyn EventStore, clone: &CloneId) -> Result<Listing, Error> {
    let (chosen, named, listens) = heard(store, clone)?;
    let names = |by: BTreeSet<CloneId>| {
        let stand = by.iter().filter(|(path, host)| !clone_is_gone(path, host));
        stand.filter_map(|by| named.get(by).cloned()).collect()
    };
    let mut labels: BTreeMap<Label, BTreeSet<String>> = (chosen.into_iter())
        .map(|(label, by)| (label, names(by)))
        .collect();
    let messages = store.read_group(STREAM, GROUP, 0)?;
    for label in messages.iter().filter_map(message).flat_map(|m| m.about) {
        labels.entry(label).or_default();
    }
    Ok(Listing { listens, labels })
}

/// What every clone chose, who has recorded, and what `clone` listens to, nothing for one that has
/// recorded nothing. The choices are read first, so whoever made one is among those that have recorded.
fn heard(store: &dyn EventStore, clone: &CloneId) -> Result<(Chosen, Named, Listens), Error> {
    let chosen = read_chosen(store, STREAM)?;
    let named = who_recorded(store)?;
    let mut listening = read_listening(store, STREAM, &named, &chosen, clone_is_gone)?;
    let listens = listening.remove(clone).unwrap_or_default();
    Ok((chosen, named, listens))
}
