//! Do Debian's security updates get installed in the machine skein runs in, and does one of them wait
//! for a restart? The `security_updates` check (SKEIN-2187).
//!
//! skein's own image installs them by itself, once a day (`image/README.md`, "Security updates"), and
//! restarts nothing, since what it would restart holds the boxes' work. What is left to do is then the
//! person's, and this says so. The image writes what it found to `run/skein-security`
//! (`usr/lib/skein/security-said` there), which a restart empties.

use super::*;
use crate::place::Way;

/// Why `security_updates` is [`OnBanner::NotCounted`].
pub(super) const UPDATES_CAN_WAIT: &str =
    "nothing the fleet does is stopped by it, and the restart it asks for ends what runs in the \
     boxes, so when to do it is the person's choice: a banner that stays red until then would hide \
     the next fault";

pub fn security_updates_health() -> HealthCheck {
    let root = crate::place::machine_root();
    let way = Way::under(&root);
    if !root.join("usr/lib/skein/security-said").exists() {
        return HealthCheck::satisfied(format!(
            "skein installs none here: this {} is not made from skein's own image",
            way.machine
        ));
    }
    let said = |name: &str| fs::read_to_string(root.join("run/skein-security").join(name)).ok();
    security_updates_said(
        said("restart").as_deref(),
        said("failed").as_deref(),
        way,
        &crate::place::fleet_sandbox(),
    )
}

/// The verdict on the two files the image writes; `None` is one that is not there.
pub(super) fn security_updates_said(
    restart: Option<&str>,
    failed: Option<&str>,
    way: &Way,
    fleet: &str,
) -> HealthCheck {
    let Some(restart) = restart else {
        return HealthCheck::satisfied(format!(
            "Debian's are installed once a day. None have been looked for since the {} started",
            way.machine
        ));
    };
    let old: Vec<&str> = restart.lines().filter(|l| !l.is_empty()).collect();
    let mut check = HealthCheck::satisfied("Debian's are installed once a day");
    if let Some(failed) = failed {
        let (since, why) = failed.split_once('\n').unwrap_or((failed, ""));
        let why: String = why.trim().chars().take(300).collect();
        check = HealthCheck::unsatisfied(
            format!(
                "Debian's security updates have not been installed since {since}{}{why}",
                if why.is_empty() { "" } else { ": " }
            ),
            "skein tries again every hour by itself. Look whether the host reaches deb.debian.org",
            "Security holes that Debian has closed since then stay open in the machine your boxes \
             run in.",
        );
    }
    if old.is_empty() {
        return check;
    }
    let mut names = old[..old.len().min(6)].join(", ");
    if old.len() > 6 {
        names.push_str(&format!(" and {} more", old.len() - 6));
    }
    let machine = way.machine;
    let detail = format!(
        "Security updates are installed, and programs that were running still use the old version \
         of: {names}"
    );
    let fix = format!(
        "Restart the {machine} when it suits you, on the host: {}. Everything running in your \
         boxes ends; their files and chats are kept",
        (way.restart)(fleet)
    );
    let cost = "What was running keeps the security hole that the update closes. What starts from \
                now on does not have it.";
    match check.is_fault() {
        true => {
            let fix = format!("{}. {fix}", check.fix);
            let cost = format!("{} {cost}", check.if_declined);
            check.fails_also(". ", &detail, fix, cost);
            check
        }
        false => HealthCheck::unsatisfied(detail, fix, cost),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **What an update left for the person is said, with the restart their machine takes, and
    /// nothing is where the image does not install any.**
    ///
    /// What would make it fail: a restart that is needed read as well; the command of another machine;
    /// a week of failed runs kept quiet; or a fault made of an sbx sandbox, whose image is not skein's.
    #[test]
    fn a_restart_an_update_waits_for_is_said() {
        let _g = crate::testutil::env_lock();
        let (root, home) = (crate::testutil::tempdir(), crate::testutil::tempdir());
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_LXC_PROBE_ROOT", &root);
        crate::testutil::mark_way(&root, "vm");
        assert!(!security_updates_health().is_fault());
        fs::write(root.join("usr/lib/skein/security-said"), "").unwrap();
        // Before the first run.
        assert!(!security_updates_health().is_fault());
        let run = root.join("run/skein-security");
        fs::create_dir_all(&run).unwrap();
        fs::write(run.join("restart"), "").unwrap();
        assert!(!security_updates_health().is_fault());

        fs::write(run.join("restart"), "containerd\nlibssl3t64\n").unwrap();
        let said = security_updates_health();
        assert!(said.is_fault());
        assert!(said.detail.contains("containerd, libssl3t64"), "{said:?}");
        let restart = (crate::place::OWN_VM.restart)("");
        assert!(said.fix.contains(&restart), "{said:?}");

        let failed = "2026-12-01\nE: Failed to fetch InRelease\n";
        fs::write(run.join("failed"), failed).unwrap();
        let both = security_updates_health();
        for words in ["since 2026-12-01: E: Failed to fetch", "containerd"] {
            assert!(both.detail.contains(words), "{both:?}");
        }
        assert!(both.fix.contains("deb.debian.org") && both.fix.contains(&restart));
        fs::write(run.join("restart"), "").unwrap();
        let said = security_updates_health();
        assert!(said.is_fault() && !said.fix.contains(&restart), "{said:?}");
    }
}
