//! What else is on this machine — asked when somebody wants to know, and about the machine rather
//! than about a box.
//!
//! # Why this is not "foreign boxes"
//!
//! When the sandbox listing left the board's tick, the rows for sandboxes skein did not place were
//! kept alive as `BoxView`s fetched on demand. That was right at that moment — without it the
//! `foreign:` filter would have become a silently empty list, and a silent regression is worse than
//! either keeping or removing a feature deliberately — but it is not what the call is for.
//!
//! `docs/parity.md` §7 lists **foreign sandbox display** as a deliberate removal: "That feature
//! mitigated skein listing every sandbox on the host; the rewrite does not list sandboxes, so the
//! confusion cannot arise." What survives is a different question, asked by a person: *what fleets
//! are on this machine* — because somebody running more than one needs to see them. Same `sbx ls`
//! question; different subject, and only one of the two survives. In the fleet this process cannot
//! ask it — see [`sandboxes`].
//!
//! So a sandbox is reported as a **sandbox**: it has a name and a run state, and it is or is not one
//! of skein's fleets. It is not a box with an empty branch and no signals, which is what made the
//! old rows read as a fleet full of broken ones.
//!
//! # On demand, and that is the whole point
//!
//! No gate and no tick. A person asking what is on their machine is asking *now*, and handing them a
//! remembered answer would be answering a different question — most sharply right after they
//! destroyed something.

pub mod call;
pub mod look;
pub mod pair;
pub mod tls;
pub mod tunnel;

use serde::Serialize;

/// One sandbox on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sandbox {
    pub name: String,
    /// `None` when `sbx` reported a run state this skein does not recognise. Not `false`: "stopped"
    /// and "I could not tell" send a person to different places.
    pub running: Option<bool>,
    /// Is this a skein fleet? True for the one this skein is configured with, and for any sandbox a
    /// placement record names — which is how a *second* skein's fleet is recognised, and is the
    /// question somebody running more than one is actually asking.
    pub skein_fleet: bool,
    /// Is it *this* skein's fleet? The distinction matters: one of these is yours to act on and the
    /// rest are somebody else's, possibly another person's session on a shared host.
    pub ours: bool,
}

/// Every sandbox `sbx` knows about, said as sandboxes — **when something can ask `sbx`**.
///
/// In the fleet nothing in this process can: [`crate::sbx::fleet_boxes`] answers only through
/// `$SKEIN_LS_CMD`, so a deployed skein gets `Err` here, carrying the reason `fleet_boxes`
/// recorded ("skein is running inside the fleet …"), and the route says that rather than listing
/// nothing. The warden is what can ask the host (`warden/src/sightings.rs`).
///
/// `Err` rather than an empty list when `sbx` cannot be asked. "Nothing else is here" and "I could
/// not be told" are different answers and a caller renders them differently — collapsing them is how
/// a machine with three fleets on it reports as empty.
pub fn sandboxes() -> Result<Vec<Sandbox>, String> {
    let ours = crate::place::fleet_sandbox();
    let listed = crate::sbx::fleet_boxes().ok_or_else(|| {
        crate::sbx::fleet_failure().unwrap_or_else(|| "sbx did not answer".to_string())
    })?;
    // Every sandbox skein has ever placed a box into, which is what makes another skein's fleet
    // recognisable rather than merely present.
    let placed: std::collections::HashSet<String> = crate::place::placed_sandboxes();
    Ok(listed
        .into_iter()
        .map(|b| Sandbox {
            running: match b.live {
                Some(crate::sbx::Liveness::Running) => Some(true),
                Some(crate::sbx::Liveness::Stopped) => Some(false),
                None => None,
            },
            skein_fleet: b.name == ours || placed.contains(&b.name),
            ours: b.name == ours,
            name: b.name,
        })
        .collect())
}

/// What this machine says about itself to whoever asks: its name, its fleet, its architecture and
/// its two switches (`docs/designs/jobs-on-another-machine.md`, "The two switches"). The cockpit's
/// Settings → Fleet draws it; the machine port serves the same answer to paired machines once it
/// exists, so they never offer a machine that would refuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Status {
    /// What the take-over page calls this machine ([`crate::fence::machine_name`]).
    pub machine: String,
    /// The fleet's id, absent until the fleet has one ([`crate::fence::fleet_id_here`]).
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
        fleet_id: crate::fence::fleet_id_here(),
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
            home.join("config.json"),
            r#"{"holds_repos":false,"takes_jobs":true}"#,
        )
        .unwrap();
        let flipped = status();
        assert_eq!((flipped.holds_repos, flipped.takes_jobs), (false, true));
    }

    /// A sandbox is reported as a sandbox, and the two questions it answers are separate.
    #[test]
    fn a_second_fleet_is_recognised_and_is_not_mistaken_for_ours() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_LS_CMD",
            r#"printf '[{"name":"skein-fleet","status":"running"},{"name":"other-fleet","status":"stopped"},{"name":"someone-elses","status":"running"}]'"#,
        );
        let mut config = crate::config::load_config();
        config.fleet_sandbox = "skein-fleet".into();
        crate::config::save_config(&config).unwrap();
        // A box placed in another sandbox: that is what makes it recognisable as a skein fleet
        // rather than merely as something running.
        crate::place::record_place(
            "a-box",
            &crate::place::PlaceRecord {
                sandbox: "other-fleet".into(),
                ns_pid: 1,
                home: "/boxes/a-box/home".into(),
                tree: "/boxes/a-box/tree".into(),
                sock: "/boxes/a-box/session.sock".into(),
                generation: String::new(),
                ns_start: 0,
                ..Default::default()
            },
        )
        .unwrap();

        let seen = sandboxes().expect("sbx answers here");
        let by = |name: &str| seen.iter().find(|s| s.name == name).cloned().unwrap();

        let ours = by("skein-fleet");
        assert!(ours.ours && ours.skein_fleet);
        assert_eq!(ours.running, Some(true));

        // The question somebody running more than one is asking.
        let other = by("other-fleet");
        assert!(other.skein_fleet, "a second skein fleet was not recognised");
        assert!(!other.ours, "another fleet was reported as this one");
        assert_eq!(other.running, Some(false), "stopped is not unknown");

        // And something that is simply a sandbox stays one — no branch, no signals, no pretence.
        let stranger = by("someone-elses");
        assert!(!stranger.skein_fleet && !stranger.ours);
    }

    /// "Nothing else is here" and "I could not be told" are different answers.
    #[test]
    fn a_machine_that_cannot_be_asked_is_not_an_empty_one() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_LS_CMD", "false");
        let refused = sandboxes();
        env.set("SKEIN_LS_CMD", "printf '[]'");
        let empty = sandboxes();

        assert!(
            refused.is_err(),
            "a machine that could not be asked reported as empty"
        );
        assert_eq!(
            empty.unwrap(),
            Vec::new(),
            "an empty machine is a real answer"
        );
    }
}
