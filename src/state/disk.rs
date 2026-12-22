//! A box's disk allowance: what the owner answered to the box's ask for more, what the box asked
//! for, the allowance skein measures it against now, and the one status of the ask derived from
//! those three.
//!
//! "Approved" is never shown from the answer alone. The owner's answer is kept once, when the
//! button is pressed, and it does not change when the allowance is set again in the box's settings
//! or handed back to the fleet's default. So an ask approved for 20 GB went on reading `approved`
//! in `skein_requests` and in the box's signal file after its allowance was put back to 10 GB, and
//! an ask still waiting went on waiting after the owner gave the box more by hand. [`derive`] says
//! `approved` only while the allowance in force covers what was asked.

use serde::Serialize;

/// A size as people read it: `20 GB`, `12.6 GB`.
pub fn gb(mib: u64) -> String {
    let tenths = (mib * 10 + 512) / 1024;
    match tenths % 10 {
        0 => format!("{} GB", tenths / 10),
        t => format!("{}.{t} GB", tenths / 10),
    }
}

/// How the ask was closed, as the host's record says it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Declared {
    /// No answer on record.
    Unanswered,
    Approved,
    Denied,
    /// Closed by the disk asks' reconcile pass (`diskask::settle_covered`): the allowance was set
    /// to cover it some other way than the ask's own button, so nobody is left to answer it.
    Covered,
}

impl Declared {
    /// The record's word: `approved`, `denied`, `covered`, anything else for none.
    pub fn from_word(word: &str) -> Declared {
        match word {
            "approved" => Declared::Approved,
            "denied" => Declared::Denied,
            "covered" => Declared::Covered,
            _ => Declared::Unanswered,
        }
    }
}

/// What the box asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wanted {
    /// The allowance asked for, in MiB.
    pub mb: u64,
}

/// What skein found: the allowance it measures the box against now, the box's own or the fleet's
/// default, read at every check.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observed {
    /// In MiB; `None` when the box may use the whole disk.
    pub allowance_mb: Option<u64>,
}

/// One box's ask, with what it is measured against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Record {
    pub declared: Declared,
    pub wanted: Wanted,
    pub observed: Observed,
}

impl Record {
    /// The allowance in force gives the box at least what it asked for.
    pub fn covered(&self) -> bool {
        self.observed
            .allowance_mb
            .is_none_or(|now| now >= self.wanted.mb)
    }
}

/// What people are shown for a [`Record`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shown {
    /// A stable word for code and tests: `waiting`, `approved`, `denied`, `covered` or `lowered`.
    pub status: &'static str,
    /// What it means for the box, in one sentence.
    pub says: String,
}

/// The one status for a box's ask.
pub fn derive(record: &Record) -> Shown {
    let asked = gb(record.wanted.mb);
    let now = match record.observed.allowance_mb {
        Some(mb) => gb(mb),
        None => "the whole disk".into(),
    };
    let shown = |status, says: String| Shown { status, says };
    match (record.declared, record.covered()) {
        (Declared::Approved, true) => shown(
            "approved",
            format!("The owner approved {asked}; the allowance is {now}."),
        ),
        (Declared::Approved, false) => shown(
            "lowered",
            format!(
                "The owner approved {asked}, but the allowance has since been set to {now}. Ask \
                 again if it still needs more."
            ),
        ),
        (Declared::Covered, false) => shown(
            "lowered",
            format!(
                "The allowance covered the {asked} asked for, but has since been set to {now}. \
                 Ask again if it still needs more."
            ),
        ),
        (Declared::Unanswered | Declared::Denied | Declared::Covered, true) => shown(
            "covered",
            format!("The allowance is now {now}, which covers the {asked} asked for."),
        ),
        (Declared::Unanswered, false) => shown(
            "waiting",
            format!("The ask for {asked} is with the owner; the allowance is {now}."),
        ),
        (Declared::Denied, false) => shown(
            "denied",
            format!("The owner denied the ask for {asked}; the allowance is {now}."),
        ),
    }
}

/// What [`reconcile`] says to do about one ask.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Close it `covered` and tell the box: nobody answered it, and the allowance gives what it
    /// asked for.
    Close,
    /// Nothing: it is answered or withdrawn, or the allowance does not cover it.
    Leave,
}

/// **The disk noun's reconcile**: an ask is closed `covered` only while nobody has answered it,
/// the box has not withdrawn it (`ended`), and the allowance in force covers it. [`derive`] also
/// says `covered` for an ask the owner denied and the allowance has since come to cover, and for
/// one closed `covered` already, so the shown word alone would answer an answered ask a second
/// time. `diskask::settle_covered` carries it out, and asks again under the box's lock.
pub fn reconcile(record: &Record, ended: bool) -> Step {
    match record.declared == Declared::Unanswered && !ended && record.covered() {
        true => Step::Close,
        false => Step::Leave,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(declared: Declared, mb: u64, allowance_mb: Option<u64>) -> Record {
        Record {
            declared,
            wanted: Wanted { mb },
            observed: Observed { allowance_mb },
        }
    }

    /// The shown status follows the allowance in force, never the answer alone: an approval whose
    /// allowance was lowered since reads `lowered`, and an ask the allowance now covers reads
    /// `covered` whatever was answered.
    ///
    /// What would make it fail: [`derive`] reading `declared` without [`Record::covered`], which
    /// is what the signal file and `skein_requests` did before this noun.
    #[test]
    fn an_answer_is_shown_only_while_the_allowance_bears_it_out() {
        let twenty = 20 * 1024;
        let ten = Some(10 * 1024);
        let cases = [
            (Declared::Approved, Some(twenty), "approved"),
            (Declared::Approved, None, "approved"),
            (Declared::Approved, ten, "lowered"),
            (Declared::Denied, ten, "denied"),
            (Declared::Denied, Some(30 * 1024), "covered"),
            (Declared::Unanswered, ten, "waiting"),
            (Declared::Unanswered, Some(twenty), "covered"),
            (Declared::Covered, Some(twenty), "covered"),
            (Declared::Covered, ten, "lowered"),
        ];
        for (declared, allowance, want) in cases {
            let got = derive(&record(declared, twenty, allowance));
            assert_eq!(got.status, want, "{declared:?} with {allowance:?}");
        }
        assert_eq!(
            derive(&record(Declared::Approved, twenty, ten)).says,
            "The owner approved 20 GB, but the allowance has since been set to 10 GB. Ask again \
             if it still needs more."
        );
    }

    /// **Only an ask nobody answered is closed `covered`, and only while the allowance covers
    /// it.** An ask the owner denied, approved or that was closed already reads `covered` once the
    /// allowance comes to give what it asked for, and a withdrawn one may too; none of them is
    /// answered again.
    ///
    /// What would make it fail: [`reconcile`] reading `derive`'s word, which closes the denied,
    /// approved and already-covered asks a second time, or not asking `ended`, which closes the
    /// withdrawn one.
    #[test]
    fn only_an_unanswered_ask_the_allowance_covers_is_closed() {
        let twenty = 20 * 1024;
        let cases = [
            (Declared::Unanswered, Some(30 * 1024), false, Step::Close),
            (Declared::Unanswered, None, false, Step::Close),
            (Declared::Unanswered, Some(10 * 1024), false, Step::Leave),
            (Declared::Unanswered, Some(30 * 1024), true, Step::Leave),
            (Declared::Denied, Some(30 * 1024), false, Step::Leave),
            (Declared::Approved, Some(30 * 1024), false, Step::Leave),
            (Declared::Covered, Some(30 * 1024), false, Step::Leave),
        ];
        for (declared, allowance, ended, want) in cases {
            let r = record(declared, twenty, allowance);
            assert_eq!(
                reconcile(&r, ended),
                want,
                "{declared:?} {allowance:?} {ended}"
            );
        }
    }
}
