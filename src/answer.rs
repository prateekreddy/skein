//! A value, and how it was reached.
//!
//! skein can read the same fact from more than one place, and they disagree: the box itself, and the
//! host's own copy of the repo. For a clone-mode box those are different checkouts on different
//! branches, so "the file listing" has two possible answers and only one of them is the one you
//! meant.
//!
//! Twice this has shipped as a bug — Files rendered the host clone as if it were the box's tree,
//! and diff measured the host clone as if it were the branch. Neither was a wrong *computation*:
//! each value was correct for where it came from and wrong for what it claimed to be.
//!
//! So provenance travels with the value, in one type. [`Answer::reach`] is architecture §2.3's Source — how the
//! value was reached — and a fallback to the host's copy cannot be made without a [`Answer::note`]
//! saying so ([`Answer::from_host`]). A `vantage` enum once said which copy as well; nothing in
//! `/next` read it, and the note already says it in words, so it was cut (SKEIN-1804).

use serde::Serialize;

/// `T` plus its provenance. Serialises as `T`'s own fields alongside `reach`/`note`, so adding
/// provenance to an endpoint doesn't reshape the payload its client already reads.
#[derive(Debug, Clone, Serialize)]
pub struct Answer<T> {
    #[serde(flatten)]
    pub value: T,
    /// How it was reached — architecture §2.3's Source, which docs/decisions/a-signal-says-where-it-came-from.md §2.2 says every signal carries.
    pub reach: crate::source::Source,
    /// Why it isn't the box's own answer, in words meant for the person reading it. Empty for an
    /// answer straight from the box.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl<T> Answer<T> {
    /// Straight from the box, just now — and say how it was reached.
    ///
    /// The reach is a parameter here and hardcoded in [`Self::from_host`], which is the asymmetry
    /// docs/decisions/five-nouns-replace-the-primitives.md §2.3 predicts: the host copy is a file by definition, and a box is the one subject with
    /// more than one way in.
    pub fn from_box(value: T, reach: crate::source::Source) -> Self {
        Answer {
            value,
            reach,
            note: String::new(),
        }
    }

    /// From the host's copy. A note is required rather than optional: this source is the one that
    /// has twice been mistaken for the box, and an unexplained fallback is how that happened.
    pub fn from_host(value: T, note: impl Into<String>) -> Self {
        Answer {
            value,
            reach: crate::source::Source::File,
            note: note.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Source as Reach;

    #[derive(Debug, Clone, Serialize, PartialEq)]
    struct Patch {
        patch: String,
        base: String,
    }

    fn patch() -> Patch {
        Patch {
            patch: "diff --git".into(),
            base: "origin/main".into(),
        }
    }

    // The payload shape is a compatibility promise: a client that already reads `patch` and `base`
    // must not have to learn a wrapper object just because skein started saying where they came from.
    #[test]
    fn provenance_rides_alongside_the_value_not_around_it() {
        let json = serde_json::to_value(Answer::from_box(patch(), Reach::Enter)).unwrap();
        assert_eq!(json["patch"], "diff --git");
        assert_eq!(json["base"], "origin/main");
        assert_eq!(json["reach"], "enter");
        assert!(
            json.get("note").is_none(),
            "a current answer has nothing to explain: {json}"
        );
        assert!(json.get("value").is_none(), "the value must not be nested");
        assert!(
            json.get("vantage").is_none() && json.get("source").is_none(),
            "a retired name is still on the wire: {json}"
        );
    }

    // A fallback that doesn't say it is one is the bug this whole type exists to prevent, so the
    // constructor for the dangerous source cannot be called without an explanation.
    #[test]
    fn a_fallback_always_carries_its_reason() {
        let host = Answer::from_host(patch(), "read from the host clone — the box isn't running");
        let json = serde_json::to_value(&host).unwrap();
        assert_eq!(json["reach"], "file");
        assert!(json["note"].as_str().unwrap().contains("host clone"));
    }
}
