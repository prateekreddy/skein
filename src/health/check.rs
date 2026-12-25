//! What one check answered — the three-valued `Level` and the `HealthCheck` it is carried in —
//! and the revision this binary was built from.

use super::*;

/// What a check answered. **Three states, and the third is the point.**
///
/// A binary check makes "the daemon is wedged" and "the fleet is absent" indistinguishable, and
/// anything that reconciles answers that ambiguity by doing the work again — creating a fleet that
/// already exists. The codebase already knew this in one place and said so:
/// [`crate::fleet::fleet_exists`] returns `Option<bool>` with exactly this comment. This is that
/// knowledge, everywhere a check is made.
///
/// The revision this binary was built from: `git describe --always --dirty`, stamped by build.rs.
///
/// This is the answer to "which build is serving?", and it exists because the question was
/// unanswerable twice at real cost: a restart mis-diagnosed as a stale fleet agent because nothing
/// could name the binary, and "is the fix deployed" settled only by grepping served HTML for marker
/// strings. `--dirty` is load-bearing — a binary from an edited tree is the other thing that looks
/// like a clean deploy and is not. "unknown" when git was absent at build time; never the package
/// version, which changes only at a release and answers a different question.
pub const BUILD_REVISION: &str = env!("SKEIN_BUILD_REVISION");

/// **`Unknown` may never drive a doer.** It may only be reported. Whatever would act on
/// `Unsatisfied` must do nothing at all on `Unknown` — the honest response to "I could not tell" is
/// to say so and wait, never to guess in the direction that happens to be cheap to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Checked, and it holds.
    Satisfied,
    /// Checked, and it does not. This is the only state that is a fault.
    Unsatisfied,
    /// Could not be checked. Not a fault, and not a pass either.
    Unknown,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct HealthCheck {
    pub level: Level,
    /// What is true. The diagnosis, and only the diagnosis.
    pub detail: String,
    /// **What would clear it** — docs/decisions/five-nouns-replace-the-primitives.md's `recipe`, and the reason the parent property
    /// holds at all: skein can only be blocked in a way it can explain if the check that found the
    /// block carries the way out with it.
    ///
    /// A command where there is one, so it can be copied rather than transcribed. Prose where the
    /// answer is a place in the UI rather than a command, because "Settings → Fleet → memory" is
    /// the honest recipe for a setting and inventing a CLI for it would not be.
    ///
    /// Empty for a satisfied check, and for an unknown one unless a step would settle the question:
    /// `signals` for a box whose record does not say which side of the wall it is on, where a
    /// restart writes the answer (SKEIN-1915). Such a step is reported, never driven, as nothing
    /// acts on `Unknown` ([`Level`]). **Never empty for an unsatisfied one**, which the tests
    /// enforce rather than trust.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fix: String,
    /// **What leaving the fault costs** — the third part every command skein proposes carries
    /// (SKEIN-452, SKEIN-1839), beside the command (`fix`) and why it is wanted (`detail`).
    ///
    /// What concretely stops working or gets worse, for whom, and for how long, if the person does
    /// not run the fix: "every box started from now has no agent", never "the fault stays". A
    /// person who cannot see the cost of "no" has not been given a choice, and a fault whose cost
    /// is unsaid reads as equally urgent as every other one on the list.
    ///
    /// Empty exactly when `fix` is: a check that proposes nothing has nothing to decline, and an
    /// unknown one that proposes a step says what not taking it leaves unknown. **Never empty for an unsatisfied one** — [`HealthCheck::unsatisfied`]
    /// and [`HealthCheck::fails_also`] take it as an argument, and
    /// `every_fault_names_only_listed_commands_and_says_what_leaving_it_costs` builds every fault
    /// and reads what it says.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub if_declined: String,
    /// Would running the fix destroy something? architecture §2.5's `destructive` class.
    ///
    /// A destructive recipe is **printed and never run**. Nothing auto-drives one however
    /// unsatisfied its check is, because the cost of being wrong is not a wasted minute — it is a
    /// sandbox with every box's unpushed work on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
    /// **The failing part of `detail` alone**, where `detail` also says what is fine (SKEIN-1298).
    ///
    /// A check that holds and is then found failing for one more reason keeps both halves in
    /// `detail` — "installed for 3 managed repos; no signals from running boxes: a, b" — because
    /// the diagnostics pane and `skein doctor` print the whole diagnosis. The banner has room for
    /// one clause and must lead with the problem, so the failing clauses are kept here as well,
    /// by [`HealthCheck::fails_also`]. Empty means `detail` is all problem (or there is none),
    /// which is every check built faulty by [`HealthCheck::unsatisfied`].
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub problem: String,
    /// **The boxes the fault is about, by name**, where a surface can act on each (SKEIN-1760):
    /// `agent_login`'s boxes at the sign-in screen, which the Inbox offers a Restart for. `detail`
    /// names them too, but as prose for a person, and a page that split it back into names would
    /// break the first time the sentence changed. Empty for every check that names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<String>,
    /// When the look this came from began, RFC 3339 ([`Look`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<String>,
}

/// What clears a fault, indented under the line that names it, and what leaving it costs.
pub fn way_out(fix: &str, if_declined: &str) -> String {
    let pad = " ".repeat(14);
    format!("\x1b[2m{pad}→ {fix}\x1b[0m\n\x1b[2m{pad}  if you don't: {if_declined}\x1b[0m")
}

impl HealthCheck {
    pub fn satisfied(detail: impl Into<String>) -> HealthCheck {
        HealthCheck {
            level: Level::Satisfied,
            detail: detail.into(),
            fix: String::new(),
            if_declined: String::new(),
            destructive: false,
            problem: String::new(),
            boxes: Vec::new(),
            read_at: None,
        }
    }

    /// A fault, what would clear it, and what leaving it costs. All three, always — the second and
    /// third arguments exist so that a fault with no way out, or a way out with no reason to take
    /// it, cannot be written without noticing.
    pub fn unsatisfied(
        detail: impl Into<String>,
        fix: impl Into<String>,
        if_declined: impl Into<String>,
    ) -> HealthCheck {
        HealthCheck {
            level: Level::Unsatisfied,
            detail: detail.into(),
            fix: fix.into(),
            if_declined: if_declined.into(),
            destructive: false,
            problem: String::new(),
            boxes: Vec::new(),
            read_at: None,
        }
    }

    /// Could not be answered — `detail` says why it could not, not what is wrong.
    pub fn unknown(detail: impl Into<String>) -> HealthCheck {
        HealthCheck {
            level: Level::Unknown,
            detail: detail.into(),
            fix: String::new(),
            if_declined: String::new(),
            destructive: false,
            problem: String::new(),
            boxes: Vec::new(),
            read_at: None,
        }
    }

    /// Make this a fault for one more reason: `clause` is added to `detail` after `joined_by`, and
    /// to [`HealthCheck::problem`], which then holds only what is failing. A check that was
    /// already a fault brings its whole `detail` into `problem` first, since all of it was the
    /// problem. A reason added here brings its own way out, and what leaving it costs, which
    /// replace whatever the check carried: a check carries one recipe.
    pub fn fails_also(
        &mut self,
        joined_by: &str,
        clause: &str,
        fix: impl Into<String>,
        if_declined: impl Into<String>,
    ) {
        if self.problem.is_empty() && self.is_fault() {
            self.problem = self.detail.clone();
        }
        self.level = Level::Unsatisfied;
        self.detail.push_str(joined_by);
        self.detail.push_str(clause);
        if !self.problem.is_empty() {
            self.problem.push_str(joined_by);
        }
        self.problem.push_str(clause);
        self.fix = fix.into();
        self.if_declined = if_declined.into();
    }

    /// Mark the fix as one that destroys something, so nothing drives it.
    pub fn destroys(mut self) -> HealthCheck {
        self.destructive = true;
        self
    }

    /// The check as `skein doctor` prints it under `label`: a mark, what is so, and under it the way
    /// out with what leaving it costs.
    pub fn printed(&self, label: &str) -> String {
        let mark = match self.level {
            Level::Satisfied => "\x1b[32m✓",
            Level::Unsatisfied => "\x1b[31m✗",
            Level::Unknown => "\x1b[33m!",
        };
        let said = format!("{mark}\x1b[0m {label:<13} {}", self.detail);
        match self.fix.is_empty() {
            true => said,
            false => format!("{said}\n{}", way_out(&self.fix, &self.if_declined)),
        }
    }

    /// Is this a fault? `Unknown` is not one — see [`Level`].
    pub fn is_fault(&self) -> bool {
        self.level == Level::Unsatisfied
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running skein must say which build it is — with a revision, not a version number.
    ///
    /// The package version changes only at a release, so a `--version` or health field carrying it
    /// cannot tell two builds apart; and "unknown" is the honest fallback for a build outside git, which this repo is
    /// not. Both mis-answers cost real time: a restart mis-diagnosed as a stale fleet agent, and
    /// "is the fix deployed" settled by grepping served HTML for marker strings. This test runs in
    /// a git checkout by construction, so a placeholder here means the stamp in build.rs broke.
    #[test]
    fn the_build_names_a_real_revision() {
        assert!(
            !BUILD_REVISION.trim().is_empty(),
            "the build stamp is empty — nothing skein serves can say which build it is"
        );
        assert_ne!(
            BUILD_REVISION, "unknown",
            "built inside a git checkout, yet the stamp is the no-git fallback"
        );
        assert_ne!(
            BUILD_REVISION,
            env!("CARGO_PKG_VERSION"),
            "the package version masquerading as a revision — it changes only at a release and \
             identifies no build"
        );
        // A commit id, never a tag: `git describe` without `--exclude=*` answered "v0.2.0" on the
        // release tag's own build. Building on a tagged commit makes this fail if the exclusion goes.
        let sha = BUILD_REVISION
            .strip_suffix("-dirty")
            .unwrap_or(BUILD_REVISION);
        assert!(
            sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "the build stamp {BUILD_REVISION:?} is not a commit id (with -dirty for an edited tree)"
        );
    }

    /// **A check found failing on top of what holds keeps the failing part apart** (SKEIN-1298).
    ///
    /// The banner leads with `problem`; `detail` stays the whole diagnosis for the pane. What would
    /// make it fail: `fails_also` copying `detail` into `problem` (the banner leads with "installed
    /// for 3 managed repos" again), or not bringing an existing fault's detail along (a second
    /// reason would hide the first).
    #[test]
    fn a_check_failing_on_top_of_what_holds_keeps_the_failing_part_apart() {
        let mut probes = HealthCheck::satisfied("installed for 3 managed repos");
        probes.fails_also(
            "; ",
            "no signals from running boxes: a, b",
            "`skein restart a`",
            "a and b go on looking idle to the cockpit whatever they are doing",
        );
        assert!(probes.is_fault());
        assert_eq!(
            probes.detail,
            "installed for 3 managed repos; no signals from running boxes: a, b"
        );
        assert_eq!(probes.problem, "no signals from running boxes: a, b");

        let mut broken =
            HealthCheck::unsatisfied("a's probe file is missing", "restart it", "a stays dark");
        broken.fails_also(
            "; ",
            "no signals from running boxes: b",
            "`skein restart b`",
            "b goes on looking idle to the cockpit whatever it is doing",
        );
        assert_eq!(
            broken.problem,
            "a's probe file is missing; no signals from running boxes: b"
        );
        assert_eq!(broken.problem, broken.detail);
        // The reason added brings its own way out and its own cost, rather than leaving the first
        // reason's under a diagnosis that now leads with another.
        assert_eq!(broken.fix, "`skein restart b`");
        assert!(broken.if_declined.starts_with("b goes on"));
    }

    /// The three states, and what each one is allowed to cause.
    ///
    /// `Unknown` is the whole point of the type: a check that could not be answered is not a pass
    /// and not a fault, and treating it as either is a bug with a name. As a fault it cries wolf —
    /// telling somebody `sbx` is broken because a listing timed out once sends them to reinstall a
    /// working tool. As a pass it is worse: whatever would have acted on `Unsatisfied` does nothing,
    /// silently, and the thing that was actually wrong is never reported.
    #[test]
    fn only_a_fault_is_a_fault() {
        assert!(HealthCheck::unsatisfied("x", "do y", "z stops").is_fault());
        assert!(!HealthCheck::satisfied("x").is_fault());
        assert!(
            !HealthCheck::unknown("x").is_fault(),
            "a question skein could not put is not an answer it got"
        );
        // A satisfied check has nothing to fix, and an unknown one has nothing KNOWN to fix —
        // offering a remedy for a question skein could not put is how a diagnostic sends somebody
        // to change a working setting. An unknown one built with a step is below.
        assert!(HealthCheck::satisfied("x").fix.is_empty());
        assert!(HealthCheck::unknown("x").fix.is_empty());
        // Nor anything to decline: what leaving a fault costs is said only where a fault is.
        assert!(HealthCheck::satisfied("x").if_declined.is_empty());
        assert!(HealthCheck::unknown("x").if_declined.is_empty());
        assert_eq!(
            HealthCheck::unsatisfied("x", "do y", "z stops").if_declined,
            "z stops"
        );
        assert_eq!(HealthCheck::unsatisfied("x", "do y", "z stops").fix, "do y");
        // Destructive is off unless said, and saying it does not change the level: a destructive
        // fix is still the fix, it just may not be driven.
        let destructive = HealthCheck::unsatisfied("x", "do y", "z stops").destroys();
        assert!(destructive.destructive && destructive.is_fault());
        assert!(!HealthCheck::unsatisfied("x", "do y", "z stops").destructive);
    }

    /// **An unknown check may carry the step that would settle it, and then also what not taking it
    /// leaves unknown; it is still no fault** (SKEIN-1915). `signals` over a running box whose
    /// record does not say which side of the wall it is on is the one built that way.
    ///
    /// **What would make this fail:** the unrecorded box counted as behind the wall or as a fault,
    /// its restart dropped, or a step offered with nothing said about declining it.
    #[test]
    fn an_unknown_check_with_a_step_says_what_declining_it_leaves_and_is_no_fault() {
        let wall = crate::health::SignalWall {
            unscoped: Vec::new(),
            unrecorded: vec!["acme-fox".to_string()],
            workshop: Vec::new(),
        };
        let check = crate::health::signals_health(&wall);
        assert_eq!(check.level, Level::Unknown, "{}", check.detail);
        assert!(!check.is_fault());
        assert!(
            check
                .fix
                .contains("stop acme-fox with Stop, in Settings on its page"),
            "{}",
            check.fix
        );
        assert!(
            check.if_declined.contains("acme-fox"),
            "a step with nothing said about declining it: {:?}",
            check.if_declined
        );
    }

    /// The three states reach the cockpit under the names it renders.
    ///
    /// The page switches on this string: the identities page's expiry row reads an `unsatisfied`
    /// `token_expiry` (`idnHealthRow`, which cockpit/test/identities.test.mjs and
    /// tests/ui/next-identities.mjs drive with this name).
    #[test]
    fn the_wire_names_are_the_names_the_page_switches_on() {
        for (level, name) in [
            (Level::Satisfied, "satisfied"),
            (Level::Unsatisfied, "unsatisfied"),
            (Level::Unknown, "unknown"),
        ] {
            let json = serde_json::to_string(&HealthCheck {
                level,
                detail: String::new(),
                fix: String::new(),
                if_declined: String::new(),
                destructive: false,
                problem: String::new(),
                boxes: Vec::new(),
                read_at: None,
            })
            .unwrap();
            assert!(
                json.contains(&format!("\"level\":\"{name}\"")),
                "{level:?} does not serialise as {name}: {json}"
            );
        }
    }
}
