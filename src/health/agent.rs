//! The Claude Code the boxes run: `skein doctor`'s `box agent` line (SKEIN-1926).
//!
//! A box runs the depot entry `versions.json` rolls out, bound over the npm prefix in its own
//! namespace (SKEIN-1372), and a box gets one no other way (SKEIN-1382). So the question is about
//! that entry and the boxes' records of what they bound, not about the sandbox's own npm prefix,
//! whose copy no box runs. This line used to read that prefix, and could pass on a CLI no box ran
//! or fail on one nobody needed.

use super::*;
use crate::fleet::versions::{self, Rollouts};
use crate::util::Name;

/// The `box agent` verdict for this fleet: the rollout as `versions.json` records it, the depot as
/// it stands, and the running boxes Settings → Update lists as still to move
/// ([`versions::running_behind`], the same census, so the two cannot disagree).
pub fn box_agent(placed: &[(Name, crate::place::PlaceRecord)]) -> HealthCheck {
    let behind = versions::running_behind(placed)
        .remove("claude")
        .unwrap_or_default();
    box_agent_verdict(
        &versions::rollouts(),
        &|entry| crate::fleet::depot::is_published(&versions::AGENT_CLI, entry),
        &behind,
    )
}

/// The verdict from its three inputs, so every arm is drivable from a test with no fleet: the
/// record, whether the depot holds an entry, and the running boxes still on another one.
pub fn box_agent_verdict(
    r: &Rollouts,
    in_depot: &dyn Fn(&str) -> bool,
    behind: &[String],
) -> HealthCheck {
    let floor = format!("claude@{}", versions::CLAUDE_CODE_PIN.trim());
    let Some(rolled) = r.current.get("claude") else {
        return HealthCheck::unknown(format!(
            "no Claude Code is rolled out yet: the next box to start fetches {floor}, tests \
             skein's mod against it and rolls it out before the box comes up"
        ));
    };
    let entry = &rolled.entry;
    let moving =
        match behind {
            [] => String::new(),
            names => format!(
            "; {} running {} still on another Claude Code: {}. Each moves onto {entry} once it \
             has been idle for {} minutes, or now with Restart, on its page, which restarts the \
             whole box",
            names.len(),
            if names.len() == 1 { "box is" } else { "boxes are" },
            names.join(", "),
            versions::IDLE_GRACE.as_secs() / 60,
        ),
        };
    let mut check = if !in_depot(entry) {
        HealthCheck::unsatisfied(
            format!(
                "versions.json rolls out {entry}, and the fleet's depot does not hold it{moving}"
            ),
            format!(
                "the next box start repairs it: a box's start fetches {floor} into the depot, \
                 tests skein's mod against it, and rolls out the newest Claude Code there \
                 that passes"
            ),
            "Every box started until then waits while that fetch and test run, and does not \
             come up if they fail.",
        )
    } else if versions::passes_now(&r.tested, entry) {
        let said = format!("{entry}, rolled out, in the depot and passing skein's test of its mod");
        match behind {
            [] => {
                HealthCheck::satisfied(format!("{said}; no running box is waiting to move onto it"))
            }
            _ => HealthCheck::unknown(format!("{said}{moving}")),
        }
    } else if let Some(failed) = r.tested.get(entry).filter(|t| !t.ok) {
        let checks: Vec<&str> = failed
            .checks
            .iter()
            .filter(|c| !c.ok)
            .map(|c| c.name.as_str())
            .collect();
        HealthCheck::unsatisfied(
            format!(
                "{entry} is rolled out, and failed skein's test of its mod ({}){moving}",
                checks.join(", ")
            ),
            "Settings → Update shows what each check said. A newer Claude Code that passes rolls \
             out by itself, and a fix to skein's mod arrives as a skein upgrade",
            format!(
                "Every box goes on running {entry}, a Claude Code skein's own mod failed against, \
                 until a version that passes is rolled out."
            ),
        )
    } else {
        HealthCheck::unknown(format!(
            "{entry} is rolled out and in the depot, and has not been tested against this build \
             of skein's mod yet; the server's version watch tests it on its next pass{moving}"
        ))
    };
    check.boxes = behind.to_vec();
    check
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::versions::{Rolled, Tested};

    fn rolled_out(entry: &str) -> Rollouts {
        let mut r = Rollouts::default();
        r.current.insert(
            "claude".into(),
            Rolled {
                entry: entry.into(),
                previous: None,
                at: 0,
            },
        );
        r
    }

    /// A record that passed against what a test would use now.
    fn passing(r: &mut Rollouts, entry: &str) {
        r.tested.insert(
            entry.into(),
            Tested {
                ok: true,
                typescript: Some(versions::typescript_entry()),
                plugin: Some(versions::plugin_build()),
                ..Default::default()
            },
        );
    }

    const ENTRY: &str = "claude@2.1.314";

    /// **No rollout is not a fault**: the next start makes one, and the line says so. What would
    /// make this fail: reading a missing rollout as all-clear, or as a fault with a fix.
    #[test]
    fn a_fleet_with_nothing_rolled_out_says_the_next_start_makes_one() {
        let v = box_agent_verdict(&Rollouts::default(), &|_| true, &[]);
        assert_eq!(v.level, Level::Unknown, "{}", v.detail);
        assert!(
            v.detail.contains("no Claude Code is rolled out yet"),
            "{}",
            v.detail
        );
    }

    /// **A rollout the depot does not hold is a fault**, however well it tested. What would make
    /// this fail: the depot not being asked, as the sandbox's npm prefix never was.
    #[test]
    fn a_rollout_whose_depot_entry_is_missing_is_a_fault() {
        let mut r = rolled_out(ENTRY);
        passing(&mut r, ENTRY);
        let v = box_agent_verdict(&r, &|e| e != ENTRY, &[]);
        assert_eq!(v.level, Level::Unsatisfied, "{}", v.detail);
        assert!(v.detail.contains("does not hold it"), "{}", v.detail);
        assert!(v.fix.contains("a box's start fetches"), "{}", v.fix);
    }

    /// **A running box on another entry is named**, from the same census Settings → Update lists.
    /// What would make this fail: the boxes being dropped, or the line reading all-current.
    #[test]
    fn a_box_on_an_older_entry_is_named() {
        let mut r = rolled_out(ENTRY);
        passing(&mut r, ENTRY);
        let v = box_agent_verdict(&r, &|_| true, &["web".into()]);
        assert_eq!(v.level, Level::Unknown, "{}", v.detail);
        assert!(
            v.detail
                .contains("1 running box is still on another Claude Code: web"),
            "{}",
            v.detail
        );
        assert_eq!(v.boxes, vec!["web".to_string()]);
    }

    /// **All current is the one pass.** What would make this fail: an untested or stale-tested
    /// entry passing, or a pass that names no entry.
    #[test]
    fn a_tested_rollout_every_box_is_on_passes() {
        let mut r = rolled_out(ENTRY);
        let untested = box_agent_verdict(&r, &|_| true, &[]);
        assert_eq!(untested.level, Level::Unknown, "{}", untested.detail);
        passing(&mut r, ENTRY);
        let v = box_agent_verdict(&r, &|_| true, &[]);
        assert_eq!(v.level, Level::Satisfied, "{}", v.detail);
        assert!(v.detail.starts_with(ENTRY), "{}", v.detail);
        assert!(v.boxes.is_empty());
    }

    /// **A rolled-out entry whose test failed is a fault**, and names the checks that failed.
    #[test]
    fn a_rollout_that_failed_its_test_is_a_fault() {
        let mut r = rolled_out(ENTRY);
        r.tested.insert(
            ENTRY.into(),
            Tested {
                ok: false,
                checks: vec![versions::CheckResult {
                    name: "mod".into(),
                    ok: false,
                    said: String::new(),
                }],
                ..Default::default()
            },
        );
        let v = box_agent_verdict(&r, &|_| true, &[]);
        assert_eq!(v.level, Level::Unsatisfied, "{}", v.detail);
        assert!(
            v.detail.contains("failed skein's test of its mod (mod)"),
            "{}",
            v.detail
        );
    }
}
