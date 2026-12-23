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
//! per-box "restart to apply" is its diff against the box's placement record. [`reconcile`] is
//! what is done about a box that is behind: the restart rule, which `rollout-restarts`
//! (`fleet::versions::restart_onto_rollouts`) carries out.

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

/// What the restart rule reads about one running box at one pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Running {
    /// A restart would give it another entry than it was started with: its placement record
    /// against what new boxes start on now ([`derive`]), never against the rollout record alone.
    pub behind: bool,
    /// Truly idle by its engine's own facts, with nothing of the owner's waiting and nothing of
    /// its own running (`fleet::versions::held_back`).
    pub idle: bool,
    /// It asked to be restarted (`fleet::versions::restart_requested`). A request the box filed
    /// is not a reason on its own: it hurries a restart that being behind already calls for.
    pub asked: bool,
    /// How long it has been idle without a break, as the pass has watched it.
    pub idle_for: std::time::Duration,
}

/// What [`reconcile`] says to do about one box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Nothing, and its idle stretch starts again: it is not behind, or it is not idle.
    Forget,
    /// Nothing yet: idle and behind, but not idle for long enough and it did not ask.
    Wait,
    /// Restart it onto what new boxes start on.
    Restart,
}

/// **The versions noun's reconcile**: a running box is restarted onto the rolled-out versions
/// only while it is behind and idle, at once when it asked and after `grace` of idleness when it
/// did not.
pub fn reconcile(box_now: &Running, grace: std::time::Duration) -> Step {
    if !box_now.behind || !box_now.idle {
        return Step::Forget;
    }
    match box_now.asked || box_now.idle_for >= grace {
        true => Step::Restart,
        false => Step::Wait,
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
    /// What the last fill of each entry said when it failed, so the cockpit can show it. Written
    /// with [`Rollouts::tried`], by [`Rollouts::fill_failed`] and [`Rollouts::forget_failure`].
    #[serde(default)]
    pub failed: std::collections::BTreeMap<String, String>,
    /// When each failed fill was tried, and how often. Beside `failed` and not inside it, so that a
    /// skein that knows only `failed` still reads the file: a rollback to an earlier build must not
    /// lose the rollouts. A failure with nothing here is due now ([`next_try`]).
    #[serde(default)]
    pub tried: std::collections::BTreeMap<String, Tried>,
}

/// The tries of one failed fill, in a row.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tried {
    /// When the last one failed, in epoch seconds.
    pub at: i64,
    pub times: u32,
    /// The last one was the adoption of the bootstrap's toolchain, which no repo pins and which
    /// every watch pass tries ([`WATCH_EVERY`]).
    #[serde(default)]
    pub adoption: bool,
}

/// How often the version watch runs (`fleet::versions::watch_pass`). Six hours: an agent CLI ships
/// a few times a week, and a pass is a network call per fleet.
pub const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// The wait after the first, second and third failure in a row to fetch a repo's toolchain. A
/// dropped connection is over in minutes, a server's trouble in an hour or two; and no box can
/// build the repo with its own toolchain until the fetch works, so the first wait is the pass's own.
const WAITS: [i64; 3] = [5 * 60, 30 * 60, 2 * 60 * 60];

/// The wait after every later failure, and after one that trying again does not mend
/// ([`will_fail_again`]): twice a day, so a fill of a gigabyte that is refused each time costs two.
const SLOWEST: i64 = 12 * 60 * 60;

/// Does `why`, what a failed fetch of a toolchain said, name a cause that is still there in five
/// minutes: a version, component or target rustup says upstream does not have (its wording, as
/// rustup 1.29 prints it), or what was fetched refused by the depot's own check. Any other wording
/// is taken for a passing failure, which costs three early tries.
fn will_fail_again(why: &str) -> bool {
    why.starts_with("refused: ")
        || [
            "could not download nonexistent rust version",
            "no release found for",
            "is unavailable for download",
        ]
        .iter()
        .any(|said| why.contains(said))
}

/// **When skein next tries a fill that failed with `why`**, in epoch seconds: `0`, so now, for a
/// failure whose tries were not recorded.
pub fn next_try(why: &str, tried: Option<&Tried>) -> i64 {
    let Some(tried) = tried else { return 0 };
    let wait = if tried.adoption {
        WATCH_EVERY.as_secs() as i64
    } else if will_fail_again(why) {
        SLOWEST
    } else {
        let nth = tried.times.saturating_sub(1) as usize;
        WAITS.get(nth).copied().unwrap_or(SLOWEST)
    };
    tried.at.saturating_add(wait)
}

impl Rollouts {
    /// Record that a fill of `entry` failed at `now` with `why`.
    pub fn fill_failed(&mut self, entry: &str, why: &str, now: i64) {
        self.failed.insert(entry.to_string(), why.to_string());
        let tried = self.tried.entry(entry.to_string()).or_default();
        *tried = Tried {
            at: now,
            times: tried.times.saturating_add(1),
            adoption: false,
        };
    }

    /// Forget that a fill of `entry` failed.
    pub fn forget_failure(&mut self, entry: &str) {
        self.failed.remove(entry);
        self.tried.remove(entry);
    }

    /// Keep only the failures `keep` names.
    pub fn keep_failures(&mut self, keep: impl Fn(&str) -> bool) {
        self.failed.retain(|entry, _| keep(entry));
        let failed = &self.failed;
        self.tried.retain(|entry, _| failed.contains_key(entry));
    }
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

    /// **The wait before a failed fetch is tried again grows, and one that will fail again waits the
    /// longest from the start** (SKEIN-1416).
    ///
    /// The three sentences are what rustup 1.29 printed for a version, a dated nightly and a
    /// component that do not exist.
    ///
    /// What would make it fail: a wait that does not grow with the tries in a row; a cause that
    /// stays read as a passing one (`300` for each); or a failure with no recorded try waiting.
    #[test]
    fn a_failed_fetch_waits_longer_each_time() {
        let mut r = Rollouts::default();
        let mut waits = Vec::new();
        for now in [1_000, 2_000, 3_000, 4_000, 5_000] {
            r.fill_failed("a", "error: no such host", now);
            waits.push(next_try(&r.failed["a"], r.tried.get("a")) - now);
        }
        assert_eq!(waits, [300, 1_800, 7_200, 43_200, 43_200]);

        let once = Tried {
            at: 1_000,
            times: 1,
            adoption: false,
        };
        for why in [
            "error: could not download nonexistent rust version `1.999.0-x`: could not download file",
            "info: syncing\nerror: no release found for 'nightly-2015-01-01'",
            "error: component 'nosuch' for target 'x' is unavailable for download for channel '1.80.0'",
            "refused: bin/x is a device",
        ] {
            assert_eq!(next_try(why, Some(&once)), 1_000 + 43_200, "{why}");
        }
        assert_eq!(next_try("error: no such host", None), 0);

        r.forget_failure("a");
        r.fill_failed("a", "error: no such host", 9_000);
        assert_eq!(r.tried["a"].times, 1, "a success did not end the row");
    }

    /// **A box that is not behind is never restarted, however it asked.** Its request to be
    /// restarted is a file it wrote, and it stays after the store loses the entry that put the box
    /// behind, or after the box was started onto it some other way; read alone it would restart a
    /// box for nothing. Idle and behind, a box that asked goes at once and one that did not after
    /// the grace.
    ///
    /// What would make it fail: [`reconcile`] restarting on `asked` before asking `behind` (the
    /// first case reads `Restart`), or not waiting out the grace for a box that did not ask.
    #[test]
    fn a_box_is_restarted_only_while_it_is_behind_and_idle() {
        use std::time::Duration;
        let grace = Duration::from_secs(600);
        let at = |behind, idle, asked, secs| Running {
            behind,
            idle,
            asked,
            idle_for: Duration::from_secs(secs),
        };
        let cases = [
            (at(false, true, true, 3600), Step::Forget),
            (at(false, true, false, 3600), Step::Forget),
            (at(true, false, true, 3600), Step::Forget),
            (at(true, true, true, 0), Step::Restart),
            (at(true, true, false, 0), Step::Wait),
            (at(true, true, false, 599), Step::Wait),
            (at(true, true, false, 600), Step::Restart),
        ];
        for (running, want) in cases {
            assert_eq!(reconcile(&running, grace), want, "{running:?}");
        }
    }
}
