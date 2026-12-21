//! A box's Claude login: the credential in the box's own home, whether Claude Code there has
//! finished onboarding, and the one answer for which sign-in screen, if any, Claude Code will open
//! on, derived from those two.
//!
//! The answer is never read from a record written at the box's start. The kit used to judge both
//! files once, at every start, and write the verdict into the box's boot record as `agent_login`,
//! and the agent-login check read that word for as long as the box ran. So a box whose login the
//! fleet shared into its home after it started (`fleet::share_login_with_boxes`, which every
//! `skein login` runs) went on being reported as having "no Claude login", and a box whose login
//! died after its start was never reported at all. [`derive`] reads what is in the home now.
//!
//! The observing is `health::box_login`, which reads the box's files without following a link
//! below its home.

/// What the box's `~/.claude/.credentials.json` holds, judged as `fleet::login_state` judges a
/// credential: tokens in the `claudeAiOauth` block, its refresh token's recorded expiry, and its
/// last successful refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    /// No file, an empty one, or a logout's husk with its tokens blanked.
    Absent,
    Live,
    /// Tokens whose refresh token has not died, last refreshed `hours_ago` hours ago: long enough
    /// that another box may have refreshed since and replaced it (`fleet::LoginState::Stale`).
    Stale {
        hours_ago: i64,
    },
    /// Tokens whose refresh token has died.
    Expired,
}

/// What skein found in the box's home, read at every ask. `None` is a file that could not be
/// judged (not JSON, a link, too large), which is no claim either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observed {
    pub credential: Option<Credential>,
    /// `~/.claude.json`'s `hasCompletedOnboarding` is `true`. A missing or empty file has not
    /// onboarded. Only read for a credential that is not dead, since nothing else depends on it.
    pub onboarded: Option<bool>,
}

/// Which sign-in screen Claude Code in the box will open on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginPrompt {
    /// No credential at all in the box.
    Absent,
    /// A credential whose refresh token has died.
    Expired,
    /// A working credential, and `hasCompletedOnboarding` not set, which shows the login screen
    /// over it all the same.
    Onboarding,
    /// A credential that last worked `hours_ago` hours ago, with no fresher copy anywhere the heal
    /// could hand the box, which may have been replaced: Claude Code opens on the sign-in screen
    /// if it was, and skein cannot tell which. The one answer here that is a doubt rather than a
    /// prediction.
    Stale { hours_ago: i64 },
}

impl LoginPrompt {
    /// What it is, after the box's name.
    pub fn says(self) -> String {
        match self {
            LoginPrompt::Absent => "has no Claude login".to_string(),
            LoginPrompt::Expired => {
                "holds a Claude login whose refresh token has expired".to_string()
            }
            LoginPrompt::Onboarding => {
                "has a Claude login but has never finished onboarding".to_string()
            }
            LoginPrompt::Stale { hours_ago } => format!(
                "has a Claude sign-in that last worked {} ago, and no box holds a newer one, so it \
                 may have been replaced by a sign-in made somewhere else",
                hours_words(hours_ago)
            ),
        }
    }

    /// Whether Claude Code will certainly open on the sign-in screen, rather than may.
    pub fn is_certain(self) -> bool {
        !matches!(self, LoginPrompt::Stale { .. })
    }
}

/// A number of hours in the words a sentence about a login uses: hours under two days, whole days
/// after that, and "less than an hour" below one.
pub fn hours_words(hours: i64) -> String {
    match hours.max(0) {
        0 => "less than an hour".to_string(),
        1 => "1 hour".to_string(),
        h if h < 48 => format!("{h} hours"),
        h => format!("{} days", h / 24),
    }
}

/// The one answer for a box's login: the prompt Claude Code will show, or `None` when it shows
/// none or skein cannot tell.
pub fn derive(observed: &Observed) -> Option<LoginPrompt> {
    match observed.credential? {
        Credential::Absent => Some(LoginPrompt::Absent),
        Credential::Expired => Some(LoginPrompt::Expired),
        Credential::Live => match observed.onboarded {
            Some(false) => Some(LoginPrompt::Onboarding),
            Some(true) | None => None,
        },
        // Not onboarded is a sign-in screen for certain, which says more than the doubt does.
        Credential::Stale { hours_ago } => match observed.onboarded {
            Some(false) => Some(LoginPrompt::Onboarding),
            Some(true) | None => Some(LoginPrompt::Stale { hours_ago }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every reading of the home has one answer, and what cannot be judged is never a prompt.
    ///
    /// What would make it fail: a live credential reported without asking about onboarding, an
    /// unreadable file (`None`) taken as a missing login, or a stale credential reported as live or
    /// ahead of a certain onboarding screen.
    #[test]
    fn the_prompt_follows_the_files_in_the_home() {
        let seen = |credential, onboarded| {
            derive(&Observed {
                credential,
                onboarded,
            })
        };
        use Credential::*;
        assert_eq!(seen(Some(Absent), None), Some(LoginPrompt::Absent));
        assert_eq!(seen(Some(Expired), None), Some(LoginPrompt::Expired));
        assert_eq!(seen(Some(Live), Some(false)), Some(LoginPrompt::Onboarding));
        assert_eq!(seen(Some(Live), Some(true)), None);
        assert_eq!(seen(Some(Live), None), None);
        assert_eq!(seen(None, Some(false)), None);
        let stale = Some(Stale { hours_ago: 14 });
        assert_eq!(
            seen(stale, Some(true)),
            Some(LoginPrompt::Stale { hours_ago: 14 })
        );
        assert_eq!(
            seen(stale, None),
            Some(LoginPrompt::Stale { hours_ago: 14 })
        );
        assert_eq!(seen(stale, Some(false)), Some(LoginPrompt::Onboarding));
    }
}
