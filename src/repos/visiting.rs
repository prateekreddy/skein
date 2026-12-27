//! **Visiting boxes**: a box skein makes on this machine to run another machine's heavy job
//! (SKEIN-1742, `docs/designs/jobs-on-another-machine.md`, "The visiting box").
//!
//! One per sending box, kept between jobs so its build output stays warm. Its repo is "visiting
//! from m3-max: synapse": a repo of its own, because repos are the trust boundary
//! (`docs/decisions/repos-are-the-trust-boundary.md`) and code from another machine is another
//! repo's code. That gives it its own tools area, `.repo-tools/<id>`, and keeps it apart from
//! every repo this machine holds.
//!
//! # Not in `repos.json`
//!
//! A visiting repo is skein's own, not one the person added: it does not count as a repo this
//! machine holds ("Holds repos and boxes" says so, `config::holds_refusal`), it is not listed on
//! the Repos page, it has no mirror, no store, no `~/shared`, no identity and so no GitHub token.
//! So its record is here, under `private/machine` beside the pairings it rides on, and
//! [`super::repo_for_box`] asks this file before the registry, for a box named as one of these is.
//! A whole-skein move drops `private/machine` (`crate::volume`), and the visiting boxes with it:
//! a pairing is between two installations, and so is what rides on it.
//!
//! # What the box is not given
//!
//! The launcher reads `SKEIN_BOX_VISITING` (`fleet::session_script`) and gives the box no agent
//! login, no credential-proxy keys, no MCP gateway, no SSH agent, no peer network and no Docker
//! socket; an empty store gives it no store, no `~/shared` and no repo cache. It keeps the
//! sandbox's network, so it may fetch crates and packages as any box can (the owner's answer to
//! question 5, which also made "no Docker" an agreed exception to "Docker stays on for every box").

use super::*;

/// Every visiting box's name and repo id start with this. A name with it is looked up here first
/// ([`for_box`]); only a record skein wrote makes it a visiting box.
pub const PREFIX: &str = super::VISITING_PREFIX;

/// One visiting box: whose it is, as the sending machine named it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visiting {
    /// This box's name here: `visiting-<fleet>-<sending box>`.
    #[serde(rename = "box")]
    pub box_name: String,
    /// Its repo's id here: `visiting-<fleet>-<sending repo>`.
    pub repo_id: String,
    /// The sending machine's fleet id, as its pairing record has it.
    pub from_fleet: String,
    /// The sending machine's name, as it paired.
    pub from_machine: String,
    /// The sending box's repo on that machine.
    pub from_repo: String,
    /// The sending box on that machine.
    pub from_box: String,
}

impl Visiting {
    /// What a person reads for its repo: `visiting from m3-max: synapse`.
    pub fn label(&self) -> String {
        format!("visiting from {}: {}", self.from_machine, self.from_repo)
    }

    /// The repo record skein's box machinery reads for it: no source, no store, lives only here
    /// and has no identity, so `gitgate::refresh_tokens` would place no token even if asked.
    pub fn as_repo(&self) -> Repo {
        Repo {
            id: self.repo_id.clone(),
            machine_only: true,
            identity: None,
            ..Repo::default()
        }
    }
}

fn path(home: &Path) -> PathBuf {
    crate::state::home::machine(home).join("visiting.json")
}

/// The records, or why they cannot be read: a file that is there and will not parse is never none.
fn read(home: &Path) -> Result<Vec<Visiting>, String> {
    Ok(crate::util::read_json_or_why(&path(home))?.unwrap_or_default())
}

/// Change the records under their lock. Refuses over a file skein cannot read
/// (`state::locks::update_json`): every other visiting box's record is in it, and a box without one
/// is no visiting box to anything here.
fn update<T>(
    home: &Path,
    f: impl FnOnce(&mut Vec<Visiting>) -> Result<T, String>,
) -> Result<T, String> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = crate::state::home::machine(home);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("making {}: {e}", dir.display()))?;
    crate::state::locks::update_json(&path(home), f)
}

/// The first eight letters and digits of a fleet id, lower case: enough to keep two machines'
/// visiting boxes apart in a name, and nothing a name may not hold.
fn fleet_short(fleet_id: &str) -> String {
    fleet_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The visiting box for `from_box` of `from_repo` on the paired machine `from_fleet`, made the
/// first time that box sends a job here and the same record every time after.
///
/// Refused when the sending side's names are not names a box here could be made from: they come
/// over the wire, and they become a path.
pub fn ensure(
    home: &Path,
    from_fleet: &str,
    from_machine: &str,
    from_repo: &str,
    from_box: &str,
) -> Result<Visiting, String> {
    let short = fleet_short(from_fleet);
    if short.is_empty() || !valid_name(from_repo) || !valid_name(from_box) {
        return Err("the sending box's names cannot name a box here".into());
    }
    let wanted = Visiting {
        box_name: format!("{PREFIX}{short}-{from_box}"),
        repo_id: format!("{PREFIX}{short}-{from_repo}"),
        from_fleet: from_fleet.to_string(),
        from_machine: from_machine.to_string(),
        from_repo: from_repo.to_string(),
        from_box: from_box.to_string(),
    };
    if !valid_name(&wanted.box_name) || !valid_name(&wanted.repo_id) {
        return Err(format!(
            "{from_box} has too long a name for a visiting box here ({} characters at most)",
            128 - PREFIX.len() - short.len() - 1
        ));
    }
    update(home, |all| {
        if let Some(had) = all.iter_mut().find(|v| v.box_name == wanted.box_name) {
            // Another fleet whose id shares the first eight characters: refused rather than handed
            // the first one's box, its checkout and its tools.
            if had.from_fleet != wanted.from_fleet {
                return Err(format!(
                    "{} is already the visiting box of another machine",
                    wanted.box_name
                ));
            }
            // The machine may have been renamed and paired again; the name follows the pairing.
            *had = wanted.clone();
            return Ok(wanted);
        }
        all.push(wanted.clone());
        Ok(wanted)
    })
}

/// The visiting box called `name`, if skein made one by that name, or why the records cannot be
/// read: such a box is then not known to have no repo ([`super::repo_for_box`]).
pub fn for_box(name: &str) -> Result<Option<Visiting>, String> {
    if !name.starts_with(PREFIX) {
        return Ok(None);
    }
    let all = read(&skein_home())
        .map_err(|why| format!("skein cannot read which boxes are visiting here ({why})"))?;
    Ok(all.into_iter().find(|v| v.box_name == name))
}

/// Every visiting box here, of every paired machine; none while the records cannot be read.
pub fn all(home: &Path) -> Vec<Visiting> {
    read(home).unwrap_or_default()
}

/// Every visiting box here, or why the records cannot be read: for a caller that would treat a
/// visiting box it does not know of as one of this machine's own.
pub fn all_or_why(home: &Path) -> Result<Vec<Visiting>, String> {
    read(home)
}

/// Every visiting box the paired machine `fleet_id` has here: what goes with its pairing. `Err`
/// when the records cannot be read, since then nobody knows.
pub fn of_fleet(home: &Path, fleet_id: &str) -> Result<Vec<Visiting>, String> {
    let mut all = read(home)?;
    all.retain(|v| v.from_fleet == fleet_id);
    Ok(all)
}

/// Forget the record of the visiting box `name`. Its box is the caller's to remove first.
pub fn forget(home: &Path, name: &str) -> Result<(), String> {
    update(home, |all| {
        all.retain(|v| v.box_name != name);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// **A visiting box is a repo of its own, named after the machine and repo it came from, and
    /// resolves as that repo with no store, no source and no identity.** What would make it fail:
    /// `repo_for_box` not asking the visiting records (the box would read as uncovered, matching
    /// no repo), a record keyed by repo and not by sending box (two boxes sharing one checkout), or
    /// a repo that carries a store or an identity (a store binds `~/shared`; an identity mints a
    /// token).
    #[test]
    fn a_visiting_box_is_its_own_repo_with_no_store_and_no_identity() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let v = ensure(
            &home,
            "F1EE7-abcdef-99",
            "m3-max",
            "synapse",
            "synapse-amber",
        )
        .unwrap();
        assert_eq!(v.box_name, "visiting-f1ee7abc-synapse-amber");
        assert_eq!(v.repo_id, "visiting-f1ee7abc-synapse");
        assert_eq!(v.label(), "visiting from m3-max: synapse");
        let other = ensure(
            &home,
            "F1EE7-abcdef-99",
            "m3-max",
            "synapse",
            "synapse-blue",
        )
        .unwrap();
        assert_ne!(
            other.box_name, v.box_name,
            "one visiting box per sending box"
        );
        assert_eq!(
            other.repo_id, v.repo_id,
            "one visiting repo per sending repo"
        );
        assert_eq!(
            ensure(
                &home,
                "F1EE7-abcdef-99",
                "m3-max",
                "synapse",
                "synapse-amber"
            )
            .unwrap(),
            v
        );
        let repo = repo_for_box(&v.box_name)
            .unwrap()
            .expect("a visiting box resolves to its repo");
        assert_eq!(repo.id, v.repo_id);
        assert!(repo.store.is_empty() && repo.source.is_empty(), "{repo:?}");
        assert!(repo.identity.is_none() && repo.machine_only, "{repo:?}");
        assert!(
            load_repos().unwrap().is_empty(),
            "a visiting repo is not one this machine holds"
        );
        // Another fleet whose id starts the same is refused rather than handed this box.
        assert!(ensure(&home, "f1ee7abc-other", "mini", "synapse", "synapse-amber").is_err());
        assert!(ensure(&home, "F1EE7-abcdef-99", "m3-max", "../x", "y").is_err());
        assert_eq!(of_fleet(&home, "F1EE7-abcdef-99").unwrap().len(), 2);
        forget(&home, &v.box_name).unwrap();
        assert!(for_box(&v.box_name).unwrap().is_none());
        assert!(repo_for_box(&v.box_name).unwrap().is_none());
    }

    /// **A visiting record skein cannot read is refused, naming the file, and never written over.**
    /// Both writers: a job arriving from another box, and a box being forgotten.
    ///
    /// And the box's repo is not known, rather than none.
    ///
    /// What would make it fail: `update` or `read` taking an unreadable file as no records, or
    /// `for_box` doing so. The
    /// file would then hold the arriving box alone, and `web-main`'s visiting box, with its
    /// checkout and build output, would belong to nobody.
    #[test]
    fn visiting_records_skein_cannot_read_are_never_written_over() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        ensure(&home, "fleet-aaaa", "mini-01", "web", "web-main").unwrap();
        let file = path(&home);
        let torn = fs::read_to_string(&file).unwrap().replace(']', "");
        fs::write(&file, &torn).unwrap();
        for said in [
            ensure(&home, "fleet-aaaa", "mini-01", "web", "web-two").unwrap_err(),
            forget(&home, "visiting-fleetaaa-web-main").unwrap_err(),
            of_fleet(&home, "fleet-aaaa").unwrap_err(),
            repo_for_box("visiting-fleetaaa-web-main").unwrap_err(),
        ] {
            assert!(said.contains(&file.display().to_string()), "{said}");
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), torn);
        assert!(
            repo_for_box("web-main").unwrap().is_none(),
            "no visiting box's name"
        );
    }
}
