//! One component's version for the fleet, an agent CLI or the default Rust toolchain: the entry
//! rolled out for it, whether the fleet's store holds that entry in a shape a box can be given, and
//! the one answer for the entry new boxes start on, derived from those two.
//!
//! "New boxes start on" is never shown from the rollout record alone. The record (`versions.json`,
//! `fleet::versions::Rollouts`) names an entry once, when it is rolled out, and it does not change
//! when the store loses that entry: a fleet rebuilt without its depot, or an entry taken away by
//! hand. The Update pane read the record, so it said "New boxes start on" an entry that no start
//! could hand a box, because `fleet::versions::wanted_versions` already skipped an entry the store
//! did not hold. [`derive`] is what both read now, so the page and the
//! map a box is started with cannot disagree.
//!
//! The wanted half, per box, is `fleet::versions::wanted_versions`, built from this derive; the
//! per-box "restart to apply" is its diff against the box's placement record.

use serde::Serialize;

/// What the rollout record says about one component.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Declared<'a> {
    /// The entry rolled out for it, or `None` when nothing has been.
    pub entry: Option<&'a str>,
}

/// What skein found in the fleet's store, read at every ask.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observed {
    /// The store holds the declared entry, in the shape a box can be given: published, and for an
    /// agent CLI its command the link npm made (`fleet::versions::cli_is_bindable`).
    pub placed: bool,
}

/// One component, with what it is measured against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Record<'a> {
    pub declared: Declared<'a>,
    pub observed: Observed,
}

/// What people are shown for a [`Record`], and what a box is handed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shown {
    /// A stable word for code and tests: `current`, `missing` or `none`.
    pub status: &'static str,
    /// The entry new boxes start on; `None` unless `status` is `current`.
    pub starts_on: Option<String>,
    /// The rolled-out entry the store does not hold; `None` unless `status` is `missing`.
    pub missing: Option<String>,
}

/// The one answer for a component.
pub fn derive(record: &Record) -> Shown {
    match (record.declared.entry, record.observed.placed) {
        (Some(entry), true) => Shown {
            status: "current",
            starts_on: Some(entry.to_string()),
            missing: None,
        },
        (Some(entry), false) => Shown {
            status: "missing",
            starts_on: None,
            missing: Some(entry.to_string()),
        },
        (None, _) => Shown {
            status: "none",
            starts_on: None,
            missing: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rollout is shown as what new boxes start on only while the store holds it, and as missing
    /// when it does not.
    ///
    /// What would make it fail: [`derive`] reading `declared` without `observed`, which is what
    /// the Update pane's "New boxes start on" did before this noun.
    #[test]
    fn a_rollout_is_what_boxes_start_on_only_while_the_store_holds_it() {
        let record = |entry, placed| Record {
            declared: Declared { entry },
            observed: Observed { placed },
        };
        let held = derive(&record(Some("claude@2.1.330"), true));
        assert_eq!(
            (held.status, held.starts_on.as_deref(), held.missing),
            ("current", Some("claude@2.1.330"), None)
        );
        let gone = derive(&record(Some("claude@2.1.330"), false));
        assert_eq!(
            (gone.status, gone.starts_on, gone.missing.as_deref()),
            ("missing", None, Some("claude@2.1.330"))
        );
        assert_eq!(derive(&record(None, false)).status, "none");
    }
}
