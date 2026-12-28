//! Whether a newer release of skein is out than what runs here, for the line the page shows
//! (SKEIN-2187).
//!
//! GitHub is asked at most once a day which release is the latest ([`watch`]), and what it said is
//! kept in `released.json`. It is asked as anybody would be: without a token, and with nothing about
//! this fleet in the question. Where it does not answer nothing is said, and the last answer stands.
//!
//! **Two things run that a release can be newer than.** skein itself is built here from its source,
//! and "Update skein" on the page builds it again. skein's own VM is the release's: its kernel, its
//! root filesystem and what starts it, which only a command on the host replaces, and which is how a
//! fix to the kernel arrives (`image/README.md`, "Security updates"). Each is held against the latest
//! release by itself, and the line goes once neither is behind.

use super::slug_of;
use crate::place::Way;
use std::path::Path;
use std::time::Duration;

/// The answer's route, which the page's event stream names when the answer has changed.
const ROUTE: &str = "/api/update/release";

const DAY: i64 = 24 * 60 * 60;

/// What the page says about the latest release: nothing, where `version` is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Released {
    /// The latest release, `0.3.0`, when something here is older.
    pub version: String,
    /// skein itself is older, and "Update skein" brings it there or past it.
    pub skein: bool,
    /// The host command that updates the machine skein runs in, when that is older.
    pub machine: Option<String>,
}

/// `released.json`.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Kept {
    /// When GitHub was last asked, in seconds, whether or not it answered.
    #[serde(default)]
    asked: i64,
    /// The latest release's tag, as it last answered.
    #[serde(default)]
    tag: String,
}

fn kept_at() -> std::path::PathBuf {
    crate::state::home::released(&crate::config::skein_home())
}

fn kept() -> Kept {
    std::fs::read_to_string(kept_at())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn keep(kept: &Kept) -> Result<(), String> {
    let path = kept_at();
    let dir = path.parent().ok_or("skein's home has no directory")?;
    let bytes = serde_json::to_vec(kept).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&path, dir, &bytes)
}

/// A release's number, and whether it is an ordinary release rather than one before it: `v0.3.0` is,
/// and `0.3.0-rc.1` is older than it. `None` for a name that is no version, such as a build's commit.
fn order(name: &str) -> Option<((u32, u32, u32), bool)> {
    let name = name.strip_prefix('v').unwrap_or(name);
    let (number, before) = match name.split_once('-') {
        Some((number, _)) => (number, true),
        None => (name, false),
    };
    let mut parts = number.split('.').map(|p| p.parse().ok());
    let number = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some((number, !before))
}

/// Whether `here` is older than `latest`. One that cannot be told is not.
fn older(here: &str, latest: &str) -> bool {
    matches!((order(here), order(latest)), (Some(here), Some(latest)) if here < latest)
}

/// What the page says, from the last answer.
pub fn released() -> Released {
    let root = crate::place::machine_root();
    // One that follows a branch or a tag of its own does not follow the releases.
    let follows = crate::fleet::skein_source_ref().is_empty();
    let slug = slug_of(&crate::fleet::skein_source_url()).unwrap_or_default();
    behind(
        &kept().tag,
        follows.then_some(env!("CARGO_PKG_VERSION")),
        Way::under(&root),
        &machine_release(&root),
        &slug,
    )
}

fn behind(tag: &str, skein: Option<&str>, way: &Way, machine: &str, slug: &str) -> Released {
    let skein = skein.is_some_and(|version| older(version, tag));
    let machine = way
        .update
        .filter(|_| older(machine, tag))
        .map(|update| match order(machine) {
            // A test release goes on fetching itself until it is told where the others are.
            Some((_, false)) => {
                format!("{update} --release-url https://github.com/{slug}/releases/latest/download")
            }
            _ => update.to_string(),
        });
    if !skein && machine.is_none() {
        return Released::default();
    }
    Released {
        version: tag.trim_start_matches('v').to_string(),
        skein,
        machine,
    }
}

/// The release skein's own VM was started from, which its launcher writes on the kernel's command
/// line, or empty.
fn machine_release(root: &Path) -> String {
    let cmdline = std::fs::read_to_string(root.join("proc/cmdline")).unwrap_or_default();
    let mut words = cmdline.split_whitespace();
    let release = words.find_map(|word| word.strip_prefix("skein.release="));
    release.unwrap_or_default().to_string()
}

/// Ask GitHub which release is the latest, when a day has gone by since it was last asked. That it
/// was asked is written first, so a server that is started again and again asks no more often.
fn look(now: i64) -> Result<Vec<String>, String> {
    let mut kept = kept();
    // One asked in the future is a clock that was put right since.
    if (0..DAY).contains(&(now - kept.asked)) {
        return Ok(Vec::new());
    }
    kept.asked = now;
    keep(&kept)?;
    let Ok(slug) = slug_of(&crate::fleet::skein_source_url()) else {
        return Ok(Vec::new());
    };
    let path = format!("{}/releases/latest", crate::github::repo_path(&slug));
    let Ok(said) = crate::github::get_json(&path, &crate::secret::Secret::new("")) else {
        return Ok(Vec::new());
    };
    // GitHub leaves out a draft and one marked as a test. A name with a suffix is a test release
    // whatever its mark says.
    let tag = said["tag_name"].as_str().unwrap_or_default();
    if tag == kept.tag || !matches!(order(tag), Some((_, true))) {
        return Ok(Vec::new());
    }
    kept.tag = tag.to_string();
    keep(&kept)?;
    crate::stream::stale(ROUTE);
    Ok(vec![format!("the latest release of skein is {tag}")])
}

/// The loop that asks.
pub struct Releases;

/// The loop that asks, for the server's registry.
pub fn watch() -> Releases {
    Releases
}

impl crate::reconcile::Reconciler for Releases {
    fn name(&self) -> &'static str {
        "releases"
    }
    fn keeps(&self) -> &'static str {
        "which release of skein is the latest, asked of GitHub once a day"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(60 * 60)
    }
    /// Not in the rush of a start.
    fn first(&self) -> Duration {
        Duration::from_secs(5 * 60)
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        look(chrono::Utc::now().timestamp())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::place::{INCUS, OWN_VM, SBX};
    use crate::testutil::FakeGithub;

    const LATEST: &str = "/repos/acme/skein/releases/latest";

    /// **GitHub is asked once a day, whatever it says, and only an ordinary release is taken.**
    ///
    /// What would make it fail: asked again within the day, also after no answer or a restart (which
    /// is only the file kept); a test release taken; or a failed ask losing the last answer.
    #[test]
    fn the_latest_release_is_asked_for_once_a_day() {
        let _g = crate::testutil::env_lock();
        let (home, fleet) = (crate::testutil::tempdir(), crate::testutil::tempdir());
        let github = FakeGithub::start(Vec::new());
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", &fleet)
            .set("SKEIN_SOURCE_URL", "https://github.com/acme/skein.git")
            .set("SKEIN_GITHUB_API", &github.url);
        let start = 1_000_000;
        let ask = |day: i64, hour: i64| {
            look(start + day * DAY + hour * 3600).unwrap();
            (github.asked().len(), kept().tag)
        };
        let says = |tag: &str| {
            let body = serde_json::json!({ "tag_name": tag }).to_string();
            github.answer_with(LATEST, 200, &body);
        };
        // No answer is one ask as well.
        assert_eq!(ask(0, 0), (1, "".into()));
        says("v0.3.0");
        assert_eq!(ask(0, 23), (1, "".into()));
        assert_eq!(ask(1, 0), (2, "v0.3.0".into()));
        assert_eq!(ask(1, 1), (2, "v0.3.0".into()));
        says("v0.4.0-rc.1");
        assert_eq!(ask(2, 0), (3, "v0.3.0".into()));
        github.answer(LATEST, 500);
        assert_eq!(ask(3, 0), (4, "v0.3.0".into()));
        says("v0.4.0");
        assert_eq!(ask(4, 0), (5, "v0.4.0".into()));
        // A clock that ran ahead when it was asked does not keep it from asking.
        assert_eq!(ask(2, 0).0, 6);
        assert!(github.asked().iter().all(|path| path == LATEST));
    }

    /// **What is behind is said with the way to update it, and nothing once it is not.** skein is
    /// updated on the page; only skein's own VM has a command for the host.
    ///
    /// What would make it fail: a line for the running release, a newer or an unknown one; the VM's
    /// command said where there is no such VM; or a test release sent back to fetch itself.
    #[test]
    fn a_newer_release_is_said_with_the_way_to_it() {
        let says = |tag: &str, skein: Option<&str>, way: &Way, machine: &str| {
            let said = behind(tag, skein, way, machine, "acme/skein");
            (said.version, said.skein, said.machine.unwrap_or_default())
        };
        let none = || (String::new(), false, String::new());
        let of = |skein, machine: &str| ("0.10.0".to_string(), skein, machine.to_string());
        let update = "skein-fleet update";
        for way in [&SBX, &INCUS] {
            assert_eq!(says("v0.10.0", Some("0.9.1"), way, "v0.9.1"), of(true, ""));
        }
        let vm = |skein, machine| says("v0.10.0", skein, &OWN_VM, machine);
        assert_eq!(vm(Some("0.9.1"), "v0.9.1"), of(true, update));
        assert_eq!(vm(Some("0.10.0"), "v0.9.1"), of(false, update));
        assert_eq!(vm(None, "v0.9.1"), of(false, update));
        assert_eq!(vm(Some("0.9.1"), "v0.10.0"), of(true, ""));
        for here in ["v0.10.0", "v0.11.0", "v0.11.0-rc.1", "3f2a9c1", ""] {
            assert_eq!(vm(Some("0.10.0"), here), none(), "{here}");
        }
        assert_eq!(says("", Some("0.9.1"), &OWN_VM, "v0.9.1"), none());
        assert_eq!(
            vm(None, "v0.10.0-rc.2"),
            of(
                false,
                "skein-fleet update --release-url \
                 https://github.com/acme/skein/releases/latest/download"
            )
        );
    }

    /// The VM's release is the word its launcher puts on the kernel's command line.
    #[test]
    fn the_vms_release_is_read_from_its_kernels_command_line() {
        let root = crate::testutil::tempdir();
        assert_eq!(machine_release(&root), "");
        std::fs::create_dir_all(root.join("proc")).unwrap();
        let line = "ro quiet skein.image=ab12 skein.release=v0.9.1 skein.source=x\n";
        std::fs::write(root.join("proc/cmdline"), line).unwrap();
        assert_eq!(machine_release(&root), "v0.9.1");
    }
}
