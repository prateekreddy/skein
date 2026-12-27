//! A repo's CI build output, which counts against the repo and not against the box that runs its CI
//! (owner, 2026-11-06, SKEIN-1476).
//!
//! synapse-master builds every pull request's CI train, and synapse's own tooling keeps that build
//! in `~/.cache/synapse-target-ci`, 6.4 GB measured. Charged to the box, it kept the box over its
//! 12 GB allowance, and the only way to clear it cost the next run a 20-minute cold build. So the
//! repo declares where its CI keeps its build, and skein charges it the way it already charges the
//! repo's shared download cache: to no box, on a line of its own.
//!
//! Three rules, each argued where it is applied:
//!
//!   * **Declared on skein's side, by the owner.** [`ci_builds_path`] is under `$SKEIN_HOME`, which
//!     no box can write, as `declared/` is (`declared.rs`). A file inside the repo would let any box
//!     of it re-charge its own build output by editing a file in its checkout. There is no request
//!     path for a box: asking to be charged less is asking for more disk, and `skein_request_disk`
//!     already carries that ask to the owner.
//!   * **Bounded by a cap.** What is charged to no box is asked of nobody by the fleet's share
//!     either (`announce::cover` folds over what each box is charged), so something has to bound
//!     it. The repo's cap, or by default one box's default allowance (`box_disk_max`): a repo's CI
//!     may keep as much as one box may. With neither a size, nothing is exempt.
//!   * **Over the cap, each box is charged what it holds beyond its part** (owner, 2026-12-15,
//!     SKEIN-1884). The cap is split among the boxes that hold the repo's CI output, in proportion
//!     to what each holds, so a repo with one CI box gives that box all of it. Charging every box
//!     its whole directory once the total crossed the cap read as synapse-Three holding "16G of
//!     10G" when 10G of it was the repo's. The directory is still listed as the box's build output
//!     over the cap, as an undeclared one is: an ask counts only the box's own kinds as room
//!     (`resource_signal::removable_now`), and a target directory cannot be trimmed to a size, so
//!     the ask for the excess is met by removing the whole of it.

use super::*;
use std::path::{Path, PathBuf};

/// The kind a declared directory is listed under while the repo's cap covers it. It is still on
/// the box's clean list, so the agent can see it and remove it, but nothing counts it as the box's.
pub const CI_OUTPUT_KIND: &str = "repo CI output";

/// The most directories one repo may declare. A handful is what a CI needs; a long list is a typo
/// or an attempt to exempt a whole home.
const MAX_DIRS: usize = 8;

/// What the owner has said about one repo's CI build output.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CiBuilds {
    /// Directories relative to a box's home, as `.cache/synapse-target-ci`.
    #[serde(default)]
    pub dirs: Vec<String>,
    /// The cap on what all of the repo's boxes hold in them together, as `8g`. `None` takes the
    /// fleet's default box allowance ([`default_cap_mib`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<String>,
}

/// Where repo `id`'s CI build settings are kept: beside its per-pull-request triggers, under
/// `$SKEIN_HOME`, which the boxes cannot write. Its own file rather than a field of the repo
/// record, so it can be read and written without the whole-list lock `repos.json` needs.
pub fn ci_builds_path(id: &str) -> PathBuf {
    crate::state::home::repo_ci_builds(&skein_home(), id)
}

/// Repo `id`'s CI build settings. An unreadable file reads as none declared, which charges every
/// directory to its box, as before: the direction that never lets a box hold more unasked.
pub fn ci_builds(id: &str) -> CiBuilds {
    if !valid_name(id) {
        return CiBuilds::default();
    }
    crate::util::read_json_or_why(&ci_builds_path(id))
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// The cap a repo gets when it names none: the fleet's default box allowance, `None` when that is
/// unlimited.
pub fn default_cap_mib() -> Option<u64> {
    super::limits::default_box_disk_mib()
}

/// A declared directory, checked: relative, plain components only, and not the home itself.
fn checked_dir(raw: &str) -> Result<String, String> {
    let rel = raw.trim().trim_end_matches('/');
    let rel = rel.strip_prefix("~/").unwrap_or(rel);
    if rel.is_empty() || rel.starts_with('/') {
        return Err(format!(
            "{raw:?} is not a directory under a box's home: write it relative to the home, as \
             .cache/synapse-target-ci"
        ));
    }
    let plain = rel
        .split('/')
        .all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains('\0'));
    if !plain {
        return Err(format!(
            "{raw:?} has an empty, `.` or `..` part, so it could name something other than a \
             directory under the home"
        ));
    }
    Ok(rel.to_string())
}

/// Set repo `id`'s CI build directories and cap. The owner's call, through the cockpit's API; no
/// box reaches it. An empty list with no cap forgets the setting.
pub fn set_ci_builds(id: &str, dirs: &[String], cap: Option<&str>) -> Result<CiBuilds, String> {
    if !load_repos()?.iter().any(|r| r.id == id) {
        return Err(format!("{id} is not a registered repo"));
    }
    if dirs.len() > MAX_DIRS {
        return Err(format!(
            "{} directories is more than a CI keeps its build in; at most {MAX_DIRS}",
            dirs.len()
        ));
    }
    let mut checked: Vec<String> = Vec::new();
    for d in dirs {
        let d = checked_dir(d)?;
        if !checked.contains(&d) {
            checked.push(d);
        }
    }
    let cap = match cap.map(str::trim).filter(|c| !c.is_empty()) {
        None => None,
        Some(c) => match parse_mib(c) {
            Some(mib) if mib > 0 => Some(c.to_string()),
            _ => {
                return Err(format!(
                    "{c:?} is not a size: try 8g or 512m. Leave it empty for the fleet's default \
                     box allowance"
                ))
            }
        },
    };
    let path = ci_builds_path(id);
    if checked.is_empty() && cap.is_none() {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        return Ok(CiBuilds::default());
    }
    let set = CiBuilds { dirs: checked, cap };
    let dir = path
        .parent()
        .ok_or("no directory for the CI build settings")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let body = serde_json::to_vec_pretty(&set).map_err(|e| e.to_string())?;
    crate::util::write_atomic(&path, dir, &body)?;
    Ok(set)
}

/// One declared directory as it is found in one box.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CiDir {
    #[serde(rename = "box")]
    pub box_name: String,
    /// Absolute, as the fleet sees it.
    pub path: String,
    /// `~/…`, as the box's agent sees it.
    pub shown: String,
    /// What removing it frees (`freed_bytes`).
    pub bytes: u64,
    /// The part of `bytes` the repo's cap covers, the figure taken off the box's charge: all of
    /// it while the repo is under its cap, its share of the cap by what it holds once over, and
    /// none with no cap.
    pub covered: u64,
}

/// A repo's CI build output across its boxes, measured, and whether its cap covers it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RepoCiOutput {
    pub repo: String,
    /// What is declared, as it is stored.
    pub declared: CiBuilds,
    /// The cap in force, in MiB: the repo's own, or the default. `None` is no bound, and then
    /// nothing is exempt.
    pub cap_mib: Option<u64>,
    /// Every declared directory found, biggest first.
    pub dirs: Vec<CiDir>,
    /// What they hold together, in bytes.
    pub bytes: u64,
    /// The cap covers all of them, so they are charged to no box and listed as the repo's.
    /// Otherwise each box is charged what it holds beyond [`CiDir::covered`].
    pub exempt: bool,
}

/// Repo `id`'s CI build output, measured in each of its boxes. Reading only.
pub fn repo_ci_output(id: &str) -> RepoCiOutput {
    let declared = ci_builds(id);
    let cap_mib = match &declared.cap {
        Some(c) => parse_mib(c),
        None => default_cap_mib(),
    };
    let mut dirs = Vec::new();
    if !declared.dirs.is_empty() {
        // Measured for a figure: none while its boxes cannot be told.
        for name in boxes_of_repo(id).unwrap_or_default() {
            let box_dir = Path::new(&fleet_root()).join(&name);
            use std::os::unix::fs::MetadataExt;
            let Ok(meta) = std::fs::symlink_metadata(&box_dir) else {
                continue;
            };
            let dev = meta.dev();
            for rel in &declared.dirs {
                // A stored value is checked again: the file is skein's, but a hand edit of it must
                // not name anything outside the home either.
                let Ok(rel) = checked_dir(rel) else {
                    continue;
                };
                let path = box_dir.join("home").join(&rel);
                if !real_all_the_way(&box_dir, &path, dev) || !is_real_dir(&path, dev) {
                    continue;
                }
                dirs.push(CiDir {
                    box_name: name.clone(),
                    shown: format!("~/{rel}"),
                    bytes: freed_bytes(&path, Some(dev)),
                    covered: 0,
                    path: path.display().to_string(),
                });
            }
        }
    }
    dirs.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    let bytes = dirs.iter().map(|d| d.bytes).sum();
    let cap_bytes = cap_mib.map(|cap| cap.saturating_mul(1024 * 1024));
    for d in &mut dirs {
        d.covered = covered_part(d.bytes, bytes, cap_bytes);
    }
    let exempt = !dirs.is_empty() && cap_bytes.is_some_and(|cap| bytes <= cap);
    RepoCiOutput {
        repo: id.to_string(),
        declared,
        cap_mib,
        dirs,
        bytes,
        exempt,
    }
}

/// What of `holds` bytes of CI output the repo's cap covers, when its boxes hold `total` between
/// them: all of it under the cap, and over it the cap's share in proportion to `holds`, so the
/// parts add up to no more than the cap. No cap covers nothing.
fn covered_part(holds: u64, total: u64, cap: Option<u64>) -> u64 {
    match cap {
        None => 0,
        Some(cap) if total <= cap => holds,
        Some(cap) => (u128::from(holds) * u128::from(cap) / u128::from(total)) as u64,
    }
}

/// How long [`ci_output_lately`] hands back one measurement: one resource tick, so listing a
/// repo's boxes in a tick measures its CI output once and not once for each of them.
const CI_FRESH: std::time::Duration = std::time::Duration::from_secs(60);

/// [`repo_ci_output`], at most [`CI_FRESH`] old.
fn ci_output_lately(id: &str) -> RepoCiOutput {
    type Measured = std::collections::HashMap<(String, String), (std::time::Instant, RepoCiOutput)>;
    static LATELY: std::sync::Mutex<Option<Measured>> = std::sync::Mutex::new(None);
    if cfg!(test) {
        return repo_ci_output(id);
    }
    let mut lately = LATELY.lock().unwrap_or_else(|e| e.into_inner());
    let lately = lately.get_or_insert_with(Default::default);
    lately.retain(|_, (at, _)| at.elapsed() < CI_FRESH);
    lately
        .entry((fleet_root(), id.to_string()))
        .or_insert_with(|| (std::time::Instant::now(), repo_ci_output(id)))
        .1
        .clone()
}

/// The declared CI directories in box `name`, measured, each with the part of it its repo's cap
/// covers ([`CiDir::covered`]), and whether that cap covers the repo's whole CI output
/// ([`RepoCiOutput::exempt`]): then they are charged to no box and listed as the repo's, and
/// otherwise each is listed as the box's build output. Empty when the box has no repo or its repo
/// declares nothing.
pub fn box_ci_dirs(name: &str) -> (Vec<CiDir>, bool) {
    // Charged to the box, as with no cap, while its repo cannot be told.
    let Ok(Some(repo)) = repo_for_box(name) else {
        return (Vec::new(), false);
    };
    let out = ci_output_lately(&repo.id);
    let dirs = out
        .dirs
        .into_iter()
        .filter(|d| d.box_name == name)
        .collect();
    (dirs, out.exempt)
}

/// Take the part of each box's CI output its repo's cap covers ([`CiDir::covered`]) off what it
/// is charged (`usage`, MiB per box, as `local_disk_usage` walks it), so a box is charged only
/// what it holds beyond its part. Every consumer of the per-box figure, the box's allowance, the
/// fleet's share, the board and the box's own signal file, reads it after this, so a box is
/// charged one figure everywhere.
///
/// Rounded so that the box is never charged less than it holds beyond its part: the box's figure
/// is rounded up, so what comes off it is rounded down.
pub(super) fn charge_ci_builds(usage: &mut std::collections::HashMap<String, u64>) {
    const MIB: u64 = 1024 * 1024;
    // While the repo list cannot be read no cap is known, and each box is charged all it holds.
    let Ok(repos) = load_repos() else {
        return;
    };
    // Only the repos of the boxes in hand: `usage` may be one box walked on its own.
    let of: std::collections::BTreeSet<String> = usage
        .keys()
        .filter_map(|name| repo_for_box(name).ok().flatten())
        .map(|repo| repo.id)
        .collect();
    for repo in repos.into_iter().filter(|r| of.contains(&r.id)) {
        let mut covered: std::collections::HashMap<String, u64> = Default::default();
        for d in repo_ci_output(&repo.id).dirs {
            *covered.entry(d.box_name).or_default() += d.covered;
        }
        for (name, bytes) in covered {
            if let Some(mb) = usage.get_mut(&name) {
                *mb = mb.saturating_sub(bytes / MIB);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    const MIB: u64 = 1024 * 1024;

    /// Box `synapse-master` of repo `synapse`, holding 3 MiB of CI build output in
    /// `~/.cache/synapse-target-ci` (a cargo target: `.rustc_info.json` is what the build walk
    /// knows one by) and 1 MiB of its own work in its checkout. Both variables pinned at the
    /// fixture, so nothing here reads the live fleet. Returns (fleet root, pins).
    fn planted(dir: &TempDir) -> (std::path::PathBuf, EnvPins) {
        let base: &std::path::Path = dir.as_ref();
        let root = base.join("fleet");
        let home = base.join("skein");
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_HOME", &home);
        let store = crate::state::home::repo_store(&home, "synapse").join("data");
        std::fs::create_dir_all(&store).unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "synapse".into(),
            store: store.display().to_string(),
            ..Default::default()
        }])
        .unwrap();
        let b = root.join("synapse-master");
        let ci = b.join("home/.cache/synapse-target-ci");
        std::fs::create_dir_all(ci.join("debug/deps")).unwrap();
        std::fs::write(ci.join(".rustc_info.json"), "{}").unwrap();
        std::fs::write(ci.join("debug/deps/enclave"), vec![1u8; 3 * MIB as usize]).unwrap();
        std::fs::create_dir_all(b.join("tree")).unwrap();
        std::fs::write(b.join("tree/work.bin"), vec![2u8; MIB as usize]).unwrap();
        (root, pins)
    }

    fn charged() -> u64 {
        fleet_disk_usage()["synapse-master"]
    }

    fn kind_of(rel: &str) -> Option<&'static str> {
        box_cleanables("synapse-master", &BoxProcesses::default())
            .unwrap()
            .into_iter()
            .find(|c| c.path.ends_with(rel))
            .map(|c| c.kind)
    }

    /// **A declared directory is out of the box's total and listed on its own, as the repo's**;
    /// and the same directory undeclared counts against the box as before, as build output.
    ///
    /// What would make it fail: `fleet_disk_usage` not calling `charge_ci_builds` (the declared
    /// figure is then the undeclared one, and the first `assert!` fails), or `box_cleanables` not
    /// listing the exempt directory under its own kind (it is then `build output`). Watched: with
    /// the `charge_ci_builds` call removed from `fleet_disk_usage`, the first assertion failed with
    /// 5 not below 3; with the exempt directories left out of `box_cleanables`, the kind assertion
    /// failed with `Some("build output")`.
    #[test]
    fn a_declared_ci_dir_is_charged_to_no_box_and_an_undeclared_one_is() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, _pins) = planted(&dir);

        let before = charged();
        assert!(
            before >= 4,
            "the box holds its work and the CI build: {before}"
        );
        assert_eq!(kind_of("synapse-target-ci"), Some("build output"));

        set_ci_builds("synapse", &[".cache/synapse-target-ci".into()], Some("8g")).unwrap();
        let after = charged();
        assert!(
            after + 3 <= before && after < 3,
            "the 3 MiB CI build still counts against the box: {after} of {before}"
        );
        assert_eq!(kind_of("synapse-target-ci"), Some(CI_OUTPUT_KIND));
        let out = repo_ci_output("synapse");
        assert!(out.exempt, "{out:?}");
        assert_eq!(out.dirs.len(), 1, "{out:?}");
        assert_eq!(out.dirs[0].shown, "~/.cache/synapse-target-ci");
        assert!(out.dirs[0].bytes >= 3 * MIB, "{out:?}");

        // Undeclared again: charged as before.
        set_ci_builds("synapse", &[], None).unwrap();
        assert_eq!(charged(), before);
        assert_eq!(kind_of("synapse-target-ci"), Some("build output"));
    }

    /// **Over the cap, the box is charged the excess, listed as its build output, and asked for
    /// it.** The box holds 1 MiB of its own and 3 MiB of CI build, and its allowance is 3 MiB: with
    /// the cap covering the build it is asked nothing; with a 1m cap it is charged the 2 MiB beyond
    /// it, which takes it over, and the directory is listed as build output, the kind an ask counts.
    ///
    /// What would make it fail: ignoring the cap (`exempt` true whatever the size: the box is then
    /// never asked), charging the whole directory over the cap (the box is then charged `before`),
    /// or listing it as the repo's over the cap (its kind is then `repo CI output`, which no ask
    /// counts as room). Watched: with `exempt` computed as `!dirs.is_empty()` alone, `!exempt`
    /// failed; with the box's declared directories listed whatever `exempt` says, the kind
    /// assertion failed with `Some("repo CI output")`; with `covered_part` returning 0 over the cap,
    /// `over + 1 == before` failed with 6 against 5, and with `charge_ci_builds` taking off
    /// `d.bytes`, with 3 against 5.
    #[test]
    fn over_its_cap_the_box_is_charged_the_excess_and_asked_for_it() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, _pins) = planted(&dir);
        let reading = |mb: u64| crate::resource_signal::Reading {
            at: chrono::Utc::now(),
            disk_mb: Some(mb),
            disk_at: None,
            disk_limit_mb: Some(3),
            fleet: crate::resource_signal::FleetDisk::NotAsked { over_by: 0 },
            fleet_full: None,
            cgroup: None,
            clean: None,
        };
        let asked = |mb: u64| {
            crate::resource_signal::next(None, &reading(mb))
                .asks
                .iter()
                .any(|a| a.kind == "disk")
        };
        let before = charged();

        set_ci_builds("synapse", &[".cache/synapse-target-ci".into()], Some("8m")).unwrap();
        let covered = charged();
        assert!(
            !asked(covered),
            "under the cap the box is asked nothing ({covered} MiB)"
        );

        set_ci_builds("synapse", &[".cache/synapse-target-ci".into()], Some("1m")).unwrap();
        let over = charged();
        assert_eq!(
            over + 1,
            before,
            "over the cap it is charged all but the 1 MiB the cap covers"
        );
        assert!(
            asked(over),
            "over the cap the box is asked ({over} MiB of 3)"
        );
        assert!(!repo_ci_output("synapse").exempt);
        assert_eq!(kind_of("synapse-target-ci"), Some("build output"));
    }

    /// **Over the cap, the box is told the part of its CI directory the cap covers, and its ask
    /// is the one it would be without it** (SKEIN-1885). The box holds 1 MiB of its own and 3 MiB
    /// of CI build under a 1 MiB cap: its CI directory is listed as build output carrying
    /// `repo_covers`, the 1 MiB the cap covers, which is what came off its charge. Its allowance is
    /// 1 MiB, so the ask is bounded by what its list can free, and that is the whole directory:
    /// the same ask with `repo_covers` zeroed on every item.
    ///
    /// What would make it fail: `box_cleanables` not filling `repo_covers` (`told its covered
    /// part`), filling it with the directory's size (`charged the rest`), or an ask that counts
    /// only what lies beyond the covered part as room (`the ask is unchanged`). Watched: with
    /// `box_cleanables` filling `repo_covers` with 0, `told its covered part` failed with 0 against
    /// 1048576; with the `From` impl dropping the field, the same; with `clearable_bytes` counting
    /// `bytes` less `repo_covers`, the room assertion failed before the comparison did.
    #[test]
    fn over_its_cap_the_box_is_told_its_covered_part_and_the_ask_is_unchanged() {
        use crate::resource_signal::{CleanItem, CleanList, FleetDisk, Reading};
        let _lock = env_lock();
        let dir = tempdir();
        let (root, _pins) = planted(&dir);
        let before = charged();
        set_ci_builds("synapse", &[".cache/synapse-target-ci".into()], Some("1m")).unwrap();
        let over = charged();
        let items: Vec<CleanItem> = box_cleanables("synapse-master", &BoxProcesses::default())
            .unwrap()
            .into_iter()
            .map(CleanItem::from)
            .collect();
        let item = items
            .iter()
            .find(|i| i.path.ends_with("synapse-target-ci"))
            .unwrap_or_else(|| panic!("the CI directory is not listed: {items:?}"));
        assert_eq!(item.kind, "build output");
        assert_eq!(item.repo_covers, MIB, "told its covered part: {item:?}");
        assert_eq!(
            over + item.repo_covers / MIB,
            before,
            "charged the rest: {item:?}"
        );
        assert!(
            items
                .iter()
                .filter(|i| i.path != item.path)
                .all(|i| i.repo_covers == 0),
            "{items:?}"
        );

        let asks = |items: Vec<CleanItem>| {
            let r = Reading {
                at: chrono::Utc::now(),
                disk_mb: Some(over),
                disk_at: None,
                disk_limit_mb: Some(1),
                fleet: FleetDisk::NotAsked { over_by: 0 },
                fleet_full: None,
                cgroup: None,
                clean: Some(CleanList {
                    at: chrono::Utc::now().to_rfc3339(),
                    box_root: root.join("synapse-master").display().to_string(),
                    items,
                    repo_cache: None,
                    repo_tools: None,
                    terminals: Vec::new(),
                }),
            };
            let mut asks = crate::resource_signal::next(None, &r).asks;
            for a in &mut asks {
                a.crossing_id.clear();
                a.since.clear();
            }
            asks
        };
        let told = asks(items.clone());
        let zeroed = asks(
            items
                .iter()
                .cloned()
                .map(|i| CleanItem {
                    repo_covers: 0,
                    ..i
                })
                .collect(),
        );
        let disk = told.iter().find(|a| a.kind == "disk");
        assert!(
            disk.is_some_and(|a| a.amount >= item.bytes / MIB),
            "the ask counts the whole directory as room: {told:?}"
        );
        assert_eq!(told, zeroed, "the ask is unchanged");
    }

    /// `mib` MiB of CI build in box `name`'s `~/.cache/synapse-target-ci`, in a file of its own
    /// called `file`, so a box's CI output can grow by planting another.
    fn ci_build(root: &std::path::Path, name: &str, file: &str, mib: u64) {
        let ci = root.join(name).join("home/.cache/synapse-target-ci");
        std::fs::create_dir_all(ci.join("debug/deps")).unwrap();
        std::fs::write(ci.join(".rustc_info.json"), "{}").unwrap();
        std::fs::write(
            ci.join("debug/deps").join(file),
            vec![1u8; (mib * MIB) as usize],
        )
        .unwrap();
    }

    /// **The cap is shared among the boxes that hold the CI output, by what each holds, and each
    /// is charged only what it holds beyond its part** (SKEIN-1884). Three boxes of one repo, an
    /// 8 MiB cap. synapse-master holds 3 MiB of CI build, then 10; synapse-two and synapse-three
    /// hold 1 MiB of their own work and no CI build, until synapse-two builds 5 MiB of CI too.
    ///
    /// What would make it fail, by assertion: giving the box less than all of it under the cap
    /// (`master under the cap`); charging the whole directory over the cap, or taking all of it
    /// off (`master over the cap`); letting the others' figures move with master's build
    /// (`not charged for master's growth`); a split that is not by what each holds (`the split`,
    /// or `master over the cap` for one that shorts a lone CI box). Watched, each one failing the assertion named:
    /// `covered_part` returning 0 over the cap, `master over the cap` with 20 against 12;
    /// `charge_ci_builds` taking off `d.bytes`, the same with 10 against 12; each box's part the
    /// whole cap up to what it holds, `the split` with master's part 8 MiB; an even split, half the
    /// cap each, `master over the cap` with 16 against 12, since a lone CI box then gets half;
    /// master's excess added to every other box, `synapse-two not charged for master's growth`
    /// with 4 against 2.
    #[test]
    fn the_cap_is_shared_by_what_each_box_holds_and_each_is_charged_only_beyond_its_part() {
        let _lock = env_lock();
        let dir = tempdir();
        let (root, _pins) = planted(&dir);
        for b in ["synapse-two", "synapse-three"] {
            std::fs::create_dir_all(root.join(b).join("tree")).unwrap();
            std::fs::write(root.join(b).join("tree/work.bin"), vec![2u8; MIB as usize]).unwrap();
        }
        let ci = ".cache/synapse-target-ci";
        // What each box is charged with nothing declared, which is everything it holds; then with
        // the CI directory declared under an 8 MiB cap.
        let undeclared = || {
            set_ci_builds("synapse", &[], None).unwrap();
            fleet_disk_usage()
        };
        let declared = || {
            set_ci_builds("synapse", &[ci.into()], Some("8m")).unwrap();
            fleet_disk_usage()
        };
        let part = |name: &str| -> u64 {
            repo_ci_output("synapse")
                .dirs
                .iter()
                .filter(|d| d.box_name == name)
                .map(|d| d.covered)
                .sum()
        };
        let others = undeclared();

        // Under the cap: master is charged none of its 3 MiB, and the others what they hold.
        let full = undeclared();
        let now = declared();
        assert_eq!(
            now["synapse-master"] + 3,
            full["synapse-master"],
            "master under the cap: {now:?} against {full:?}"
        );
        for b in ["synapse-two", "synapse-three"] {
            assert_eq!(now[b], others[b], "{b} not charged for master's growth");
        }

        // master's build grows to 10 MiB, past the cap: the cap is all master's, and it is charged
        // the 2 MiB beyond it.
        ci_build(&root, "synapse-master", "more", 7);
        let full = undeclared();
        let now = declared();
        assert_eq!(
            now["synapse-master"] + 8,
            full["synapse-master"],
            "master over the cap: {now:?} against {full:?}"
        );
        for b in ["synapse-two", "synapse-three"] {
            assert_eq!(now[b], others[b], "{b} not charged for master's growth");
        }

        // synapse-two builds 5 MiB too: 15 between them, so master's part of the 8 MiB is two
        // thirds and synapse-two's one third, and each is charged the rest of what it holds.
        ci_build(&root, "synapse-two", "enclave", 5);
        let full = undeclared();
        let now = declared();
        let (m, t) = (part("synapse-master"), part("synapse-two"));
        let near = |got: u64, want: u64| got.abs_diff(want) < 64 * 1024;
        assert!(
            near(m, 8 * MIB * 2 / 3) && near(t, 8 * MIB / 3),
            "the split: master {m}, synapse-two {t}"
        );
        assert!(m + t <= 8 * MIB, "the parts add up to more than the cap");
        assert_eq!(now["synapse-master"] + m / MIB, full["synapse-master"]);
        assert_eq!(now["synapse-two"] + t / MIB, full["synapse-two"]);
        assert_eq!(now["synapse-three"], others["synapse-three"]);
    }

    /// **The default cap is the fleet's default box allowance, and no allowance is no exemption.**
    ///
    /// What would make it fail: a default that is not `box_disk_max` (the 3 MiB build is then
    /// exempt under a 2m allowance), or an unlimited default read as an unlimited exemption.
    /// Watched: with `default_cap_mib` returning `Some(u64::MAX)`, the 2m case read exempt.
    #[test]
    fn with_no_cap_set_the_default_box_allowance_bounds_it() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, _pins) = planted(&dir);
        set_ci_builds("synapse", &[".cache/synapse-target-ci".into()], None).unwrap();
        let with_default = |max: &str| {
            let mut c = crate::config::load_config();
            c.box_disk_max = max.into();
            crate::config::save_config(&c).unwrap();
            repo_ci_output("synapse").exempt
        };
        assert!(with_default("8m"));
        assert!(!with_default("2m"));
        assert!(!with_default("none"));
    }

    /// **Only a plain directory under the home can be declared.**
    ///
    /// What would make it fail: dropping the component check in `checked_dir` (`..` then passes).
    /// Watched: with `plain` forced true, `../../other-box/home` was stored.
    #[test]
    fn a_declared_dir_cannot_leave_the_home() {
        let _lock = env_lock();
        let dir = tempdir();
        let (_root, _pins) = planted(&dir);
        for bad in ["/etc", "", "../../other-box/home", ".cache/../..", "./x"] {
            assert!(
                set_ci_builds("synapse", &[bad.into()], None).is_err(),
                "{bad:?} was accepted"
            );
        }
        assert!(set_ci_builds("nope", &[".cache/x".into()], None).is_err());
        let set = set_ci_builds("synapse", &["~/.cache/x/".into()], Some("4g")).unwrap();
        assert_eq!(set.dirs, vec![".cache/x".to_string()]);
        assert_eq!(ci_builds("synapse"), set);
    }
}
