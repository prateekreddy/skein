//! **The kinds of request a box makes**, one record each, [`Kind`]: how skein judges an envelope of
//! it, when it is settled, and what the box is answered and in which words.
//!
//! A new kind is its own module, with its [`Queue`] and the functions its record names, and one
//! record here. The outbox, the inbox and the Inbox read [`KINDS`] and know no kind by name.
//!
//! This is above every kind's module and depends on them all, so no kind depends on another. What a
//! kind's module needs of the outbox and the mailbox it is given there by its own `KIND` and `QUEUE`.

use crate::fleet::self_asks;
use crate::mailbox::{plain_sentence, Answers, Queue};
use crate::outbox::{Envelope, Refusal, Take};
use crate::state;
use crate::util::Name;
use std::path::PathBuf;

/// One kind of request. Every function is given the box by the directory its envelope was in or by
/// skein's own record, never by what the box wrote.
pub struct Kind {
    /// Its name in an envelope, every state it is answered in, and the words of each.
    pub queue: &'static Queue,
    /// Whether skein takes an envelope of this kind, or a withdrawal of one: run once, under the
    /// box's copy lock, on the bytes skein keeps.
    pub judge: fn(box_name: &str, env: &Envelope) -> Result<Take, Refusal>,
    /// When the request an envelope made has its final answer, or `None` while one may still come.
    pub settled: fn(box_name: &str, env: &Envelope) -> Option<String>,
    /// The answer the box's inbox should hold for each of its requests of this kind, from skein's
    /// records alone, each with the time it is stamped with.
    pub recorded: fn(box_name: &Name) -> Vec<(Answers, String)>,
    /// Where those records are, beside skein's copies of the envelopes.
    pub records: fn(box_name: &str) -> PathBuf,
}

/// Every kind there is, in the order the Inbox reads them.
pub static KINDS: &[&Kind] = &[
    &QUESTION,
    &PACKAGE,
    &WRITE,
    &DISK,
    &PERMISSION,
    &RULE,
    &RESTART,
    &MEASURE,
    &MORE_TIME,
];

/// A question for the owner, asked with `skein_ask_person`.
static QUESTION: Kind = Kind {
    queue: &crate::asks::QUEUE,
    judge: crate::asks::judge,
    settled: crate::asks::settled,
    recorded: crate::asks::recorded_answers,
    records: |name| state::home::decisions_of(&crate::config::skein_home(), "asks", name),
};

/// A package to be installed for every box.
static PACKAGE: Kind = Kind {
    queue: &crate::substrate::QUEUE,
    judge: crate::substrate::judge,
    settled: crate::substrate::settled,
    recorded: crate::substrate::recorded_answers,
    records: |name| state::home::decisions_of(&crate::config::skein_home(), "substrate", name),
};

/// Write access to a repository that is not the box's own.
static WRITE: Kind = Kind {
    queue: &crate::gitgate::QUEUE,
    judge: crate::gitgate::judge,
    settled: crate::gitgate::settled,
    recorded: crate::gitgate::recorded_answers,
    records: |name| state::home::decisions_of(&crate::config::skein_home(), "gitgate", name),
};

/// A bigger disk allowance.
static DISK: Kind = Kind {
    queue: &crate::diskask::QUEUE,
    judge: crate::diskask::judge,
    settled: crate::diskask::settled,
    recorded: crate::diskask::recorded_answers,
    records: |name| state::declared::of_box(&crate::config::skein_home(), name),
};

/// A permission prompt open in the box's terminal, or the agent's own question dialog.
static PERMISSION: Kind = Kind {
    queue: &crate::permask::QUEUE,
    judge: crate::permask::judge,
    settled: crate::permask::settled,
    recorded: crate::permask::recorded_answers,
    records: |name| state::boxes::permission(&crate::config::skein_home(), name),
};

/// A change to a standing rule the box may not change itself.
static RULE: Kind = Kind {
    queue: &crate::box_rules::QUEUE,
    judge: crate::box_rules::judge,
    settled: crate::box_rules::settled,
    recorded: crate::box_rules::recorded_answers,
    records: |name| state::boxes::rules(&crate::config::skein_home(), name),
};

/// To be restarted onto a rollout once its turn ends. skein answers it, as it does the next two.
static RESTART: Kind = Kind {
    queue: self_asks::RESTART.queue,
    judge: self_asks::judge,
    settled: self_asks::settled,
    recorded: |name| self_asks::recorded_answers(name, self_asks::RESTART),
    records: |name| state::declared::of_box(&crate::config::skein_home(), name),
};

/// To have its disk measured again at skein's next look.
static MEASURE: Kind = Kind {
    queue: self_asks::MEASURE.queue,
    recorded: |name| self_asks::recorded_answers(name, self_asks::MEASURE),
    ..RESTART
};

/// More time before a restart the box has notice of.
static MORE_TIME: Kind = Kind {
    queue: self_asks::MORE_TIME.queue,
    recorded: |name| self_asks::recorded_answers(name, self_asks::MORE_TIME),
    ..RESTART
};

/// An envelope in a box's outbox that skein refused before it could tell what it asked
/// (`crate::outbox`, SKEIN-1517): it could not be read, or names no kind there is.
static ENVELOPE: Queue = Queue {
    name: crate::outbox::ENVELOPE,
    states: &["refused"],
    sentence: plain_sentence,
};

/// A box's withdrawal of one of its requests that came too late, or named nothing it can take back
/// (SKEIN-1517). One that worked has no answer of its own: the request it took back reads
/// `withdrawn`.
static WITHDRAW: Queue = Queue {
    name: crate::outbox::WITHDRAW,
    states: &["refused"],
    sentence: plain_sentence,
};

/// The kind an envelope names, when there is one.
pub fn named(kind: &str) -> Option<&'static Kind> {
    KINDS.iter().copied().find(|k| k.queue.name == kind)
}

/// Whether an envelope may be of `kind`: one of [`KINDS`], or a withdrawal.
pub fn is_a_kind(kind: &str) -> bool {
    kind == crate::outbox::WITHDRAW || named(kind).is_some()
}

/// The queue of that name: a kind's, or one of the two that are no kind's.
pub fn queue(name: &str) -> Option<&'static Queue> {
    KINDS
        .iter()
        .map(|k| k.queue)
        .chain([&ENVELOPE, &WITHDRAW])
        .find(|q| q.name == name)
}

/// The sentence an answer is shown to a person in ([`Queue::sentence`]).
pub fn sentence(a: &Answers) -> String {
    queue(&a.queue).map_or_else(|| plain_sentence(a), |q| (q.sentence)(a))
}
