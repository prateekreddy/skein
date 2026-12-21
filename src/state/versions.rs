//! One component's version for the fleet, an agent CLI or the default Rust toolchain: the entry
//! rolled out for it, whether the fleet's store holds that entry in a shape a box can be given, and
//! the one answer for the entry new boxes start on, derived from those two.
//!
//! "New boxes start on" is never shown from the rollout record alone. The record (`versions.json`,
//! [`Rollouts`]) names an entry once, when it is rolled out, and it does not change
//! when the store loses that entry: a fleet rebuilt without its depot, or an entry taken away by
//! hand. The Update pane read the record, so it said "New boxes start on" an entry that no start
//! could hand a box, because `fleet::versions::wanted_versions` already skipped an entry the store
//! did not hold. [`derive`] is what both read now, so the page and the
//! map a box is started with cannot disagree.
//!
//! The record itself, its type and its one read and one write, is here too ([`Rollouts`]).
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

// ------------------------------------------------------------------------------------------------
// The record of rollouts, `versions.json`
// ------------------------------------------------------------------------------------------------

/// One component's rollout: the entry new starts bind, and the one before it, kept for rollback.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rolled {
    pub entry: String,
    #[serde(default)]
    pub previous: Option<String>,
    /// Epoch seconds.
    #[serde(default)]
    pub at: i64,
}

/// One check run against a CLI entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckResult {
    pub name: String,
    pub ok: bool,
    /// What it printed, at most a few lines, for the cockpit.
    pub said: String,
}

/// The outcome of `fleet::versions::test_cli` for one entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tested {
    pub ok: bool,
    pub at: i64,
    pub checks: Vec<CheckResult>,
    /// The TypeScript entry the mod's check ran with, for a claude-code entry. A record that names
    /// another, or none, is from before the pin it would be tested with now, and is tested again.
    #[serde(default)]
    pub typescript: Option<String>,
    /// The skein plugin the mod's check ran against, as `fleet::versions::plugin_build` names it, for a
    /// claude-code entry. A pass against another plugin says nothing about the one boxes are given
    /// now, so the entry is tested again and is not rolled out until it passes (SKEIN-1617).
    #[serde(default)]
    pub plugin: Option<String>,
}

/// skein's record of rollouts and tests: on the host, with skein's other declared state, never in a
/// box's reach. Owner decisions (a rollout) are in it, so it survives a fleet rebuild.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rollouts {
    #[serde(default)]
    pub current: std::collections::BTreeMap<String, Rolled>,
    /// Keyed by entry name.
    #[serde(default)]
    pub tested: std::collections::BTreeMap<String, Tested>,
    /// The newest version the registry reported per CLI, and when it was asked.
    #[serde(default)]
    pub upstream: std::collections::BTreeMap<String, String>,
    /// The entry the bootstrap's toolchain was adopted as, by `fleet::versions::adopt_default_toolchain`, which
    /// adopts it once and never again (SKEIN-1417).
    #[serde(default)]
    pub adopted: Option<String>,
    /// What the last fill of each entry said when it failed, so the cockpit can show it.
    #[serde(default)]
    pub failed: std::collections::BTreeMap<String, String>,
}

/// `versions.json` under the home, as [`Rollouts`]: `Ok(None)` for a file nobody has written yet,
/// `Err` for one that is there and will not parse, naming it.
pub fn read(home: &std::path::Path) -> Result<Option<Rollouts>, String> {
    crate::util::read_json_or_why(&super::home::versions(home))
}

/// Write the record whole, pretty and atomically. Takes no lock: [`update`] holds it.
pub fn write(home: &std::path::Path, rollouts: &Rollouts) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| format!("mkdir {}: {e}", home.display()))?;
    let bytes = serde_json::to_vec_pretty(rollouts).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&super::home::versions(home), home, &bytes)
}

/// Read, change and write the record under its lock, refusing over a file that will not parse;
/// a file nobody has written yet starts empty.
pub fn update<R>(
    home: &std::path::Path,
    f: impl FnOnce(&mut Rollouts) -> Result<R, String>,
) -> Result<R, String> {
    super::locks::hold(&super::locks::versions(home), || {
        let mut current = read(home)
            .map_err(|why| super::locks::unreadable_refusal(&super::home::versions(home), &why))?
            .unwrap_or_default();
        let out = f(&mut current)?;
        write(home, &current)?;
        Ok(out)
    })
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
