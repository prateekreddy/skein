//! **Claude Code's two setup prompts, as checks** (SKEIN-1628): a box that will stop at "Do you
//! trust the files in this folder?" and a box that will stop at the sign-in screen.
//!
//! Both are skein's own setup faults, not agent states. The launcher marks the box's tree trusted
//! and hands the box the fleet's login (`box-session.sh`), so a box that asks either one is a box
//! where one of those steps did not land, and the person needs the line that clears it, not a
//! state on a row. Both come before Claude Code loads skein's mod, so the engine cannot say them;
//! until this they were known only from the screen (the grammar's `Blocked::Trust` and
//! `Blocked::Auth`), which SKEIN-1523 stopped reading, so these checks are now the only place
//! either is said.
//!
//! What is read instead is the boot record the kit writes at every start (`skein-startup.sh`):
//! `agent_trust` and `agent_login`, read inside the box, as the box, from the two files Claude
//! Code itself decides these from — `~/.claude.json`'s `projects[<dir>].hasTrustDialogAccepted`
//! and `hasCompletedOnboarding`, and `~/.claude/.credentials.json`. That is a prediction made from
//! what Claude Code reads, not an observation of its screen, so it is cleared by the one thing
//! that proves the prediction wrong or out of date: the box's mod reporting after the record was
//! written ([`got_past`]). A session whose mod loaded is past both prompts.
//!
//! The trust half has two overrides in the agent's environment, which the boot record cannot see
//! (measured on Claude Code 2.1.332, docs/inventory.md §9.1): `CLAUDE_CODE_SANDBOXED` opens no
//! dialog even in an untrusted folder, and `CLAUDE_CODE_IGNORE_PERSISTED_TRUST` opens it in a
//! trusted one at every start. The shell that runs the agent records both in its `started` launch
//! record (`box-launch.sh`, `signals::AgentLaunch::trust_env`), and that word beats the boot
//! record's (SKEIN-1705).
//!
//! The quota screen (`usage limit reached`) is not here: nothing in the box's files says it. A
//! session's mod hears it, and the row says it (`signals::engine_limit_line`, SKEIN-1703).

use super::*;
use crate::signals::AgentLaunch;

/// Why a box's Claude Code will ask whether to trust its tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustPrompt {
    /// `~/.claude.json` does not hold the tree as trusted (the boot record's `agent_trust`).
    Untrusted,
    /// The agent's environment sets `CLAUDE_CODE_IGNORE_PERSISTED_TRUST`, so it asks at every
    /// start whatever `~/.claude.json` says.
    IgnoresTrust,
}

/// What a box's boot record says Claude Code will ask about its login before it can start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginPrompt {
    /// No credential at all in the box.
    Absent,
    /// A credential whose refresh token has died.
    Expired,
    /// A working credential, and `hasCompletedOnboarding` not set, which shows the login screen
    /// over it all the same.
    Onboarding,
}

impl LoginPrompt {
    fn of(value: &str) -> Option<LoginPrompt> {
        match value {
            "absent" => Some(LoginPrompt::Absent),
            "expired" => Some(LoginPrompt::Expired),
            "onboarding" => Some(LoginPrompt::Onboarding),
            // `live`, `unknown`, empty (another runtime) and anything a newer kit writes: no claim.
            _ => None,
        }
    }

    fn says(self) -> &'static str {
        match self {
            LoginPrompt::Absent => "has no Claude login",
            LoginPrompt::Expired => "holds a Claude login whose refresh token has expired",
            LoginPrompt::Onboarding => "has a Claude login but has never finished onboarding",
        }
    }
}

/// What one box's boot record predicts Claude Code will ask: the trust question, and which login
/// screen, if any. `unknown` and absent fields are no claim, never a fault.
///
/// `launch` is the box's launch record ([`crate::signals::agent_launch`]). A `started` one that
/// says the agent's environment and is not older than the boot record decides the trust half: a
/// sandboxed agent is not asked, and one that ignores persisted trust is, whatever the boot record
/// says. Both set was not measured; sandboxed is taken to win, since it skips the dialog itself.
pub fn prompts_of(
    boot: &serde_json::Value,
    launch: Option<&AgentLaunch>,
) -> (Option<TrustPrompt>, Option<LoginPrompt>) {
    let field = |key: &str| boot.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let booted = boot
        .get("ts")
        .and_then(|v| v.as_str())
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.timestamp());
    let env = launch
        .filter(|l| booted.is_none_or(|booted| l.at >= booted))
        .and_then(|l| l.trust_env);
    let trust = match env {
        Some(env) if env.sandboxed => None,
        Some(env) if env.ignore_persisted_trust => Some(TrustPrompt::IgnoresTrust),
        _ => (field("agent_trust") == "asks").then_some(TrustPrompt::Untrusted),
    };
    (trust, LoginPrompt::of(field("agent_login")))
}

/// Whether the box's own mod has reported since its boot record was written: then its session
/// loaded, which it does only past both prompts, and the record is history. A record with no
/// readable `ts` is not history, since nothing says it is older than the mod's word.
pub fn got_past(engine: &crate::signals::EngineRead, boot: &serde_json::Value) -> bool {
    use crate::signals::EngineRead;
    let seen = match engine {
        EngineRead::Fresh(sig) | EngineRead::Stale(sig) => sig.seen.as_str(),
        EngineRead::Absent => return false,
    };
    let at = |text: &str| {
        chrono::DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|t| t.timestamp())
    };
    match (
        at(seen),
        boot.get("ts").and_then(|v| v.as_str()).and_then(at),
    ) {
        (Some(seen), Some(booted)) => seen >= booted,
        _ => false,
    }
}

fn named(boxes: &[String]) -> String {
    boxes.join(", ")
}

/// **The folder-trust check**: the boxes whose Claude Code will ask whether to trust their
/// own tree before it does anything, and why each will.
pub fn trust_health(asking: &[(String, TrustPrompt)]) -> HealthCheck {
    let Some((first, why)) = asking.first() else {
        return HealthCheck::satisfied("no box is waiting at Claude Code's folder-trust question");
    };
    let of = |kind: TrustPrompt| -> Vec<String> {
        asking
            .iter()
            .filter(|(_, why)| *why == kind)
            .map(|(name, _)| name.clone())
            .collect()
    };
    let (untrusted, ignoring) = (of(TrustPrompt::Untrusted), of(TrustPrompt::IgnoresTrust));
    let their = |boxes: &[String]| match boxes.len() {
        1 => "its",
        _ => "their",
    };
    let mut said = Vec::new();
    if !untrusted.is_empty() {
        said.push(format!(
            "{} will ask \"Do you trust the files in this folder?\" before starting: skein could \
             not mark {} own tree trusted in ~/.claude.json",
            named(&untrusted),
            their(&untrusted)
        ));
    }
    if !ignoring.is_empty() {
        said.push(format!(
            "{} will ask \"Do you trust the files in this folder?\" at every start: {} agent's \
             environment sets CLAUDE_CODE_IGNORE_PERSISTED_TRUST, which makes Claude Code ignore \
             the trust skein wrote",
            named(&ignoring),
            their(&ignoring)
        ));
    }
    let costs = format!(
        "{first} waits at that question {} and does no work until someone answers Yes in its \
         terminal",
        match why {
            TrustPrompt::Untrusted => "when it next starts",
            TrustPrompt::IgnoresTrust => "every time it starts",
        }
    );
    HealthCheck::unsatisfied(
        said.join("; "),
        match why {
            TrustPrompt::Untrusted => format!(
                "answer Yes in {first}'s terminal (it is the tree skein cloned for it), or {}: \
                 its start writes the trust again and says why if it cannot",
                crate::place::stop_and_reopen(first)
            ),
            TrustPrompt::IgnoresTrust => format!(
                "answer Yes in {first}'s terminal at each start, or remove \
                 CLAUDE_CODE_IGNORE_PERSISTED_TRUST from wherever {first}'s agent gets its \
                 environment and {}",
                crate::place::stop_and_reopen(first)
            ),
        },
        costs,
    )
}

/// **The agent-login check**: the boxes whose Claude Code will open on a sign-in screen.
/// `fleet_live` is the shared-login half: whether the fleet itself holds a login that works, which
/// decides whether a restart can fix the box or the fleet's own login has to come first.
pub fn login_health(asking: &[(String, LoginPrompt)], fleet_live: bool) -> HealthCheck {
    let Some((first, _)) = asking.first() else {
        return HealthCheck::satisfied("no box is waiting at Claude Code's sign-in screen");
    };
    let detail = asking
        .iter()
        .map(|(name, prompt)| format!("{name} {}", prompt.says()))
        .collect::<Vec<_>>()
        .join("; ");
    let check = HealthCheck::unsatisfied(
        format!("{detail}, so Claude Code will ask to sign in before starting"),
        match fleet_live {
            // Restart on the box's page, or on this row in the Inbox, is the whole box here: a box
            // at the sign-in screen while the fleet holds a working login is `loginRestartAlso`'s
            // `login`, which `boxRestartPlan` restarts whole (cockpit/src/login.mjs).
            true => format!(
                "Restart, on {first}'s page or on this row of the Inbox — the fleet holds a \
                 working login, and a start hands it to the box"
            ),
            false => format!(
                "Log in to claude, on this row of the Inbox, then Restart on {first}'s page — \
                 the fleet holds no working login, so there is none to hand the box"
            ),
        },
        match fleet_live {
            true => format!(
                "{first} waits at Claude Code's sign-in screen and does no work until it is \
                 restarted or someone signs it in from its terminal"
            ),
            false => format!(
                "{first}, and every box started after it, opens on the sign-in screen and does no \
                 work until the fleet holds a login"
            ),
        },
    );
    // By name as well as in `detail`, for the Inbox to offer each one a Restart (SKEIN-1760).
    HealthCheck {
        boxes: asking.iter().map(|(name, _)| name.clone()).collect(),
        ..check
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signals::{EngineRead, EngineSignal, LaunchEvent, TrustEnv};

    fn boot(trust: &str, login: &str) -> serde_json::Value {
        serde_json::json!({
            "ts": "2026-12-10T10:00:00Z",
            "agent_trust": trust,
            "agent_login": login,
        })
    }

    /// **Each prompt the kit can name is a claim, and every other value is none.** What would make
    /// it fail: `unknown` (a `~/.claude.json` the kit could not read) read as a prompt, which cries
    /// wolf over a box that may be fine; or `onboarding` dropped, the case where a box holds a good
    /// login and still opens on the sign-in screen.
    #[test]
    fn only_what_the_kit_saw_is_a_prompt() {
        let asks = Some(TrustPrompt::Untrusted);
        assert_eq!(prompts_of(&boot("asks", "live"), None), (asks, None));
        assert_eq!(prompts_of(&boot("accepted", "live"), None), (None, None));
        assert_eq!(prompts_of(&boot("unknown", "unknown"), None), (None, None));
        assert_eq!(
            prompts_of(&boot("accepted", "absent"), None),
            (None, Some(LoginPrompt::Absent))
        );
        assert_eq!(
            prompts_of(&boot("accepted", "expired"), None),
            (None, Some(LoginPrompt::Expired))
        );
        assert_eq!(
            prompts_of(&boot("accepted", "onboarding"), None),
            (None, Some(LoginPrompt::Onboarding))
        );
        // A kit from before SKEIN-1628, or a box of another runtime: no fields, no claim.
        assert_eq!(
            prompts_of(&serde_json::json!({"ts": "x"}), None),
            (None, None)
        );
    }

    /// **The agent's environment decides the trust question over the boot record** (SKEIN-1705):
    /// `CLAUDE_CODE_SANDBOXED` opens no dialog in an untrusted tree, and
    /// `CLAUDE_CODE_IGNORE_PERSISTED_TRUST` opens it in a trusted one. What would make it fail:
    /// the launch record's `trust_env` not consulted (a sandboxed box is a fault, an ignoring one
    /// is not); a record from before this boot believed, which describes a start that is over;
    /// or a record with no `env` (an older guard) read as both unset, overruling the boot record.
    #[test]
    fn the_agents_environment_decides_the_trust_question() {
        let launched = |sandboxed: bool, ignore: bool, at: &str| AgentLaunch {
            agent: "claude".into(),
            event: LaunchEvent::Started,
            at: chrono::DateTime::parse_from_rfc3339(at)
                .unwrap()
                .timestamp(),
            trust_env: Some(TrustEnv {
                sandboxed,
                ignore_persisted_trust: ignore,
            }),
            resume_failed: None,
        };
        // Launched 30s after the boot record, as a start does.
        let now = "2026-12-10T10:00:30Z";
        let untrusted = boot("asks", "live");
        let trusted = boot("accepted", "live");
        assert_eq!(
            prompts_of(&untrusted, Some(&launched(true, false, now))).0,
            None,
            "a sandboxed agent is not asked, in an untrusted tree"
        );
        assert_eq!(
            prompts_of(&trusted, Some(&launched(false, true, now))).0,
            Some(TrustPrompt::IgnoresTrust),
            "an agent ignoring persisted trust is asked, in a trusted tree"
        );
        assert_eq!(
            prompts_of(&trusted, Some(&launched(true, true, now))).0,
            None
        );
        assert_eq!(
            prompts_of(&untrusted, Some(&launched(false, false, now))).0,
            Some(TrustPrompt::Untrusted),
            "neither set: the boot record's word"
        );
        let before = launched(true, false, "2026-12-10T09:59:00Z");
        assert_eq!(
            prompts_of(&untrusted, Some(&before)).0,
            Some(TrustPrompt::Untrusted),
            "a launch from before this boot says nothing of this start"
        );
        let older_guard = AgentLaunch {
            trust_env: None,
            ..launched(false, false, now)
        };
        assert_eq!(
            prompts_of(&untrusted, Some(&older_guard)).0,
            Some(TrustPrompt::Untrusted)
        );
        // The check says which of the two it is, and the fix for the first box's.
        let ignoring = trust_health(&[("web-main".into(), TrustPrompt::IgnoresTrust)]);
        assert!(ignoring.is_fault());
        assert!(
            ignoring
                .detail
                .contains("CLAUDE_CODE_IGNORE_PERSISTED_TRUST")
                && ignoring.fix.contains("web-main")
                && !ignoring.fix.contains('\n'),
            "{ignoring:?}"
        );
    }

    /// **The mod reporting after the record is what clears it**, and nothing older does. What would
    /// make it fail: any engine signal clearing the record (a session from before this start), or
    /// none doing so (a box that got past the prompt stays a fault until its next restart).
    #[test]
    fn a_session_that_reported_since_the_boot_is_past_both_prompts() {
        let record = boot("asks", "absent");
        let seen = |at: &str| {
            EngineRead::Stale(EngineSignal {
                seen: at.into(),
                ..Default::default()
            })
        };
        assert!(!got_past(&EngineRead::Absent, &record));
        assert!(!got_past(&seen("2026-12-10T09:59:59Z"), &record));
        assert!(got_past(&seen("2026-12-10T10:00:30Z"), &record));
        assert!(!got_past(&seen("not a time"), &record));
    }

    /// **Each check is a fault only with a box to name, and its fix names that box.** What would
    /// make it fail: a check that is satisfied with boxes asking, a fault with no fix, or the login
    /// fix sending somebody to restart a box when the fleet has no login to hand it.
    #[test]
    fn each_prompt_is_a_fault_with_one_line_that_clears_it() {
        assert!(!trust_health(&[]).is_fault());
        assert!(trust_health(&[]).fix.is_empty());
        let trust = trust_health(&[("web-main".into(), TrustPrompt::Untrusted)]);
        assert!(trust.is_fault());
        assert!(trust.detail.contains("web-main"), "{}", trust.detail);
        assert!(trust.fix.contains("web-main"), "{}", trust.fix);
        assert!(!trust.fix.contains('\n'), "one line: {}", trust.fix);

        assert!(!login_health(&[], false).is_fault());
        let asking = [("web-main".to_string(), LoginPrompt::Expired)];
        let healed = login_health(&asking, true);
        assert!(healed.is_fault());
        assert!(healed.detail.contains("web-main"), "{}", healed.detail);
        assert!(
            healed
                .fix
                .starts_with("Restart, on web-main's page or on this row of the Inbox"),
            "{}",
            healed.fix
        );
        assert!(!healed.fix.contains("Log in"), "{}", healed.fix);
        let none = login_health(&asking, false);
        assert!(
            none.fix.starts_with(
                "Log in to claude, on this row of the Inbox, then Restart on web-main's"
            ),
            "{}",
            none.fix
        );
        assert!(!none.fix.contains('\n'), "one line: {}", none.fix);
    }

    /// **The login check names its boxes as names, every one, in the order it says them**
    /// (SKEIN-1760): the Inbox offers a Restart per name from this field, not from `detail`'s
    /// prose. What would make it fail: the field left empty (the Inbox offers nothing to press),
    /// only the first box named (the one the fix spells), or a satisfied check naming any.
    #[test]
    fn the_login_check_names_every_box_it_is_about() {
        let asking = [
            ("web-main".to_string(), LoginPrompt::Expired),
            ("api-fix".to_string(), LoginPrompt::Onboarding),
        ];
        assert_eq!(
            login_health(&asking, true).boxes,
            ["web-main".to_string(), "api-fix".to_string()]
        );
        assert_eq!(login_health(&asking, false).boxes.len(), 2);
        assert!(login_health(&[], true).boxes.is_empty());
        let wire = serde_json::to_value(login_health(&asking, true)).unwrap();
        assert_eq!(wire["boxes"], serde_json::json!(["web-main", "api-fix"]));
        let calm = serde_json::to_value(login_health(&[], true)).unwrap();
        assert!(calm.get("boxes").is_none(), "{calm}");
    }
}
