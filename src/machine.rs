//! This machine, as a question about the machine rather than about a box: what it is called, its
//! fleet, and its two switches ([`status`]), and pairing it with another machine ([`pair`]).
//!
//! It used to answer "what else is on this machine" too, every sandbox `sbx ls` knew said as a
//! sandbox. That question went with the old page's `foreign:` filter (SKEIN-1735): in the fleet
//! nothing in this process can ask `sbx`, and the warden is what can (`warden/src/sightings.rs`).

pub mod call;
pub mod letin;
pub mod look;
pub mod pair;
pub mod repo;
pub mod tls;
pub mod tunnel;

use serde::Serialize;

/// What this machine says about itself to whoever asks: its name, its fleet, its architecture and
/// its two switches (`docs/designs/jobs-on-another-machine.md`, "The two switches"). The cockpit's
/// Settings → Fleet draws it; the machine port serves the same answer to paired machines once it
/// exists, so they never offer a machine that would refuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    /// What the take-over page calls this machine ([`crate::fence::machine_name`]).
    pub machine: String,
    /// The fleet's id, absent until the fleet has one that can be read
    /// ([`crate::fence::fleet_id_here`]).
    pub fleet_id: Option<String>,
    /// `std::env::consts::ARCH`: a job built for one architecture is not sent to another.
    pub arch: &'static str,
    /// [`crate::config::Config::holds_repos`].
    pub holds_repos: bool,
    /// [`crate::config::Config::takes_jobs`].
    pub takes_jobs: bool,
}

/// This machine's [`Status`], read now.
pub fn status() -> Status {
    let config = crate::config::load_config();
    Status {
        machine: crate::fence::machine_name(),
        fleet_id: crate::fence::fleet_id_here().ok().flatten(),
        arch: std::env::consts::ARCH,
        holds_repos: config.holds_repos,
        takes_jobs: config.takes_jobs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// **The machine's status carries both switches as they are stored, and its name as the
    /// take-over page has it** (SKEIN-1739). What would make it fail: `status` reading a field
    /// other than the switch it names, or a constant, for either of them.
    #[test]
    fn the_status_answer_carries_both_switches_as_stored() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let fresh = status();
        assert_eq!((fresh.holds_repos, fresh.takes_jobs), (true, false));
        assert_eq!(fresh.machine, crate::fence::machine_name());
        assert_eq!(fresh.arch, std::env::consts::ARCH);
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"holds_repos":false,"takes_jobs":true}"#,
        )
        .unwrap();
        let flipped = status();
        assert_eq!((flipped.holds_repos, flipped.takes_jobs), (false, true));
    }
}
