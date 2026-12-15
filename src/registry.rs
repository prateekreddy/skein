//! `sandboxes.json`, and the stores it lives in.
//!
//! A box writes its own entry — branch, working directory, last seen, and the turn state the probe
//! hook reports. skein only reads them, which is why a registry that has gone missing or become
//! unparseable degrades rather than fails: the board's source of record is [`crate::sbx`], and this
//! carries the one datum the sandbox cannot.
//!
//! **There is more than one store, and that is the whole subtlety.** Each managed repo has its own
//! store, mounted into that repo's boxes — so a box's signals must be read from ITS repo's
//! store, not from a single global one. Reading only the legacy global registry is what made the
//! board show a box's launch branch forever after an in-box checkout, and that registry is gone
//! (SKEIN-1950): the repo list is the only place a store is named. Aggregate views span every
//! store; per-box reads pick the box's own and have nothing to fall back to.

use crate::mailbox::sandboxes_in;
use crate::repos::{load_repos, repo_for_box};
use crate::util::{ago, Name};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Parse the registry JSON, self-healing one corruption we've seen in the wild: a stray leading `{}`
/// that an interrupted/legacy writer left before the real object, which serde rejects as "trailing
/// characters". Strict parse first — a valid file is never touched; only on failure do we strip a
/// leading bare `{}` and re-add the object's opening brace, so the cockpit recovers instead of going
/// blank (and `delist_box`'s rewrite then persists the clean version).
pub(crate) fn parse_registry(data: &str) -> Result<serde_json::Value, String> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(data) {
        return Ok(v);
    }
    let rest = data.trim_start().strip_prefix("{}").map(str::trim_start);
    if let Some(rest) = rest {
        if rest.starts_with('"') {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&format!("{{{rest}")) {
                return Ok(v);
            }
        }
    }
    // surface the original strict error
    serde_json::from_str::<serde_json::Value>(data).map_err(|e| e.to_string())
}

/// The store to read a *specific box's* per-box signals from: its repo's own
/// (`~/.skein/repos/<id>/store/data`, mounted into its boxes), so turn-state / task / session /
/// journal for a box come from ITS repo's store. A box that matches no registered repo has no store
/// (SKEIN-1950): the single-repo store it used to fall back to, named by `$SKEIN_REGISTRY` or
/// `$SKEIN_SHARED`, belonged to a layout no install has any more.
///
/// **A repo whose store is not there says so.** The box HAS a repo, the repo names a store, and the
/// store is missing or is not a directory — so every per-box read for it answers nothing. Once per
/// box per process, for `load_config`'s reason: this is on the path of every board row on every
/// tick, and a line per call buries itself.
pub(crate) fn store_for_box(name: &Name) -> Option<PathBuf> {
    let repo = repo_for_box(name)?;
    let p = PathBuf::from(&repo.store);
    if p.is_dir() {
        return Some(p);
    }
    if said_once_about(name) {
        eprintln!(
            "skein: {name}'s repo ({}) names a store at {} that is not there — skein reads no \
             signals for that box until it is. Fix the store path with `skein add`, or restore \
             the directory.",
            repo.id,
            p.display(),
        );
    }
    None
}

/// True the first time this process is asked about `subject`. Keyed by subject rather than a bare
/// `Once`, because one broken repo store must not silence the next one. Callers that are not
/// talking about a box prefix their key (`store:<repo id>`), and a box name cannot hold a `:`
/// ([`crate::util::valid_name`]), so the two namespaces cannot collide and silence each other.
fn said_once_about(subject: &str) -> bool {
    static SAID: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<String>>> =
        std::sync::OnceLock::new();
    SAID.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(subject.to_string())
}

/// Every distinct store skein reads from: each managed repo's store. Boxes write signals/mailbox
/// into their own repo store, so aggregate views must span all of them.
///
/// **A repo whose `store` is not an absolute path contributes nothing here**, and says so once.
/// This list is not only read from: [`crate::probes::ensure_probe_all`] scaffolds every entry, so a
/// `PathBuf::from("")` — what a `repos.json` entry with `"store": ""` yields — made that land in
/// whatever directory the process was standing in. [`crate::kit::ensure_store`] refuses such a path
/// too, and the two are not redundant: that stops the scaffold, this stops the reads, which never
/// went through it (SKEIN-551).
pub(crate) fn all_stores() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = load_repos()
        .into_iter()
        .filter_map(|r| {
            let p = PathBuf::from(&r.store);
            if p.is_absolute() {
                return Some(p);
            }
            if said_once_about(&format!("store:{}", r.id)) {
                eprintln!(
                    "skein: repo {} names its store {:?}, which is not an absolute path — skein \
                     drops it rather than resolving it against its own working directory, so that \
                     repo's boxes contribute no signals and no mail until repos.json gives it an \
                     absolute one.",
                    r.id, r.store
                );
            }
            None
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Aggregate every project registry. Managed boxes report their *current* branch into their own
/// mounted store; consulting only the legacy global registry made the board fall back to the launch
/// branch forever after an in-box checkout. For duplicate legacy entries, the newest lastSeen wins.
pub(crate) fn all_sandboxes() -> BTreeMap<String, Sandbox> {
    let mut boxes: BTreeMap<String, Sandbox> = BTreeMap::new();
    for store in all_stores() {
        for (name, sandbox) in sandboxes_in(&store) {
            let replace = boxes
                .get(&name)
                .is_none_or(|current| sandbox.last_seen >= current.last_seen);
            if replace {
                boxes.insert(name, sandbox);
            }
        }
    }
    boxes
}

pub(crate) fn registry_entry_for_box(name: &str) -> Option<Sandbox> {
    Name::new(name)
        .and_then(|checked| store_for_box(&checked))
        .and_then(|store| sandboxes_in(&store).remove(name))
        .or_else(|| all_sandboxes().remove(name))
}

/// The turn state of a box whose engine stopped beating without its session saying it ended
/// (`signals::engine_decides`): neither at work nor idle, and said as exactly that. The box status
/// noun's own word (`state::box_status`).
pub use crate::state::box_status::NOT_REPORTING;

/// One entry in the shared `sandboxes.json` registry written by sandbox-bootstrap.sh.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Sandbox {
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default, rename = "lastSeen")]
    pub last_seen: String,
}

impl Sandbox {
    /// How long since the box last wrote its entry; `None` when `lastSeen` does not read. The box
    /// status noun asks it only when nothing else can say whether the box is up
    /// (`state::box_status::derive`).
    pub fn age_secs(&self) -> Option<i64> {
        let t = DateTime::parse_from_rfc3339(&self.last_seen).ok()?;
        Some((Utc::now() - t.with_timezone(&Utc)).num_seconds())
    }

    pub fn age(&self) -> String {
        self.age_secs().map(ago).unwrap_or_else(|| "?".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::{branch_of, save_repos, write_launch_spec_for_agent, Repo, REPOS_CACHE};
    use crate::testutil::*;
    use std::env;
    use std::fs;

    #[test]
    fn managed_registry_current_branch_beats_launch_branch() {
        let _g = env_lock();
        let root = tempdir();
        let home = root.join("home");
        let work = root.join("work");
        let store = root.join("store/.claude");
        for dir in [&home, &work, &store] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::create_dir_all(work.join(".git")).unwrap();
        fs::write(
            store.join("sandboxes.json"),
            r#"{"demo-task":{"branch":"feat/current","dir":"/box/work","lastSeen":"2026-07-13T12:00:00Z"}}"#,
        )
        .unwrap();
        env::set_var("SKEIN_HOME", &home);
        let repo = Repo {
            id: "demo".into(),
            source: work.display().to_string(),
            store: store.display().to_string(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };
        save_repos(std::slice::from_ref(&repo)).unwrap();
        write_launch_spec_for_agent("demo-task", "feat/started", &repo, "claude").unwrap();

        assert_eq!(branch_of("demo-task").as_deref(), Some("feat/current"));
        assert_eq!(
            all_sandboxes()
                .get("demo-task")
                .map(|box_| box_.branch.as_str()),
            Some("feat/current")
        );

        env::remove_var("SKEIN_HOME");
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// **The other half of SKEIN-551, and the half `kit::ensure_store`'s guard does not cover.**
    ///
    /// A `repos.json` entry with `"store": ""` yielded `PathBuf::from("")` here, and this list is
    /// acted on by more than the scaffolder: `probes::ensure_probe_all` creates every entry, and
    /// `mailbox::load_mailbox` reads `<store>/mailbox` out of each. Every one of those resolved
    /// against whatever directory the process was standing in. Refusing inside `ensure_store` stops
    /// the scaffold and none of the rest, which is why both changes exist.
    ///
    /// The relative-but-not-empty repo is not a second case: it is the same resolution against the
    /// same cwd, reachable by a hand edit of `repos.json` (or, before SKEIN-1607, through
    /// `skein add --store some/dir`).
    #[test]
    fn a_repo_whose_store_is_not_absolute_contributes_no_store() {
        let _g = env_lock();
        let root = tempdir();
        let home = root.join("home");
        let real = root.join("real/.claude");
        for dir in [&home, &real] {
            fs::create_dir_all(dir).unwrap();
        }
        env::set_var("SKEIN_HOME", &home);
        env::set_var("SKEIN_FLEET_ROOT", root.join("fleet"));
        save_repos(&[
            Repo {
                id: "blank".into(),
                store: String::new(),
                ..Default::default()
            },
            Repo {
                id: "relative".into(),
                store: "store/.claude".into(),
                ..Default::default()
            },
            Repo {
                id: "real".into(),
                store: real.display().to_string(),
                ..Default::default()
            },
        ])
        .unwrap();
        let stores = all_stores();
        env::remove_var("SKEIN_HOME");
        env::remove_var("SKEIN_FLEET_ROOT");
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;

        assert_eq!(
            stores,
            vec![real],
            "only the store that names an absolute path may be handed to the scaffolder and the \
             mailbox view"
        );
    }

    /// **A store is a repo's, or there is none** (SKEIN-1950). The single-repo store that
    /// `$SKEIN_REGISTRY` and `$SKEIN_SHARED` named served a layout no install has; a box that
    /// matches no registered repo reads its signals from nowhere, and a store the variables still
    /// name in somebody's environment is not read, aggregated or scaffolded.
    ///
    /// What would make it fail: a fallback to a store the environment names, in `store_for_box`
    /// (the unmatched box gets that store) or in `all_stores` (it joins the list).
    #[test]
    fn a_store_the_environment_names_is_not_read() {
        let _g = env_lock();
        let root = tempdir();
        let named = root.join("named/.claude");
        let own = root.join("own/.claude");
        for dir in [&named, &own] {
            fs::create_dir_all(dir).unwrap();
        }
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", root.join("home"))
            .set("SKEIN_FLEET_ROOT", root.join("fleet"))
            .set("SKEIN_REGISTRY", named.join("sandboxes.json"))
            .set("SKEIN_SHARED", &named);
        save_repos(&[Repo {
            id: "web".into(),
            store: own.display().to_string(),
            ..Default::default()
        }])
        .unwrap();

        assert_eq!(
            store_for_box(&Name::new("web-main").unwrap()),
            Some(own.clone())
        );
        assert_eq!(
            store_for_box(&Name::new("stray-box").unwrap()),
            None,
            "a box of no repo was given a store the environment named"
        );
        assert_eq!(
            all_stores(),
            vec![own],
            "a store the environment named joined the stores skein reads"
        );
    }

    /// A missing store speaks once per box, not once per board tick.
    ///
    /// A repo whose store is missing answers every per-box read with nothing, and that used to be
    /// silent. Saying it is only useful if it
    /// is readable: `store_for_box` runs for every row of every 2s board tick, so an unconditional
    /// line would bury itself thousands deep, and the box name has to be the key or one broken
    /// repo silences the next.
    #[test]
    fn a_store_that_is_not_there_is_reported_once_per_box() {
        assert!(said_once_about("web-main"), "the first sighting must speak");
        assert!(
            !said_once_about("web-main"),
            "a second sighting of the same box repeated itself — this runs once per row per tick"
        );
        assert!(
            said_once_about("web-api"),
            "a different box was silenced by the first one's warning"
        );
    }

    #[test]
    fn parse_registry_heals_stray_leading_empty_object() {
        // the corruption seen in the wild: a leading `{}` before the real object's body.
        let corrupt = "{}\n \"thing-x\": {\n  \"branch\": \"x\"\n }\n}";
        assert!(serde_json::from_str::<serde_json::Value>(corrupt).is_err()); // serde rejects it
        let v = parse_registry(corrupt).expect("self-heals");
        assert_eq!(v["thing-x"]["branch"], "x");
        // a valid registry is returned untouched.
        let ok = r#"{"a":{"branch":"b"}}"#;
        assert_eq!(parse_registry(ok).unwrap()["a"]["branch"], "b");
    }
}
