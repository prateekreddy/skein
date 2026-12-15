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
/// credential: tokens in the `claudeAiOauth` block, and its refresh token's recorded expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    /// No file, an empty one, or a logout's husk with its tokens blanked.
    Absent,
    Live,
    /// Tokens whose refresh token has died.
    Expired,
}

/// What skein found in the box's home, read at every ask. `None` is a file that could not be
/// judged (not JSON, a link, too large), which is no claim either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observed {
    pub credential: Option<Credential>,
    /// `~/.claude.json`'s `hasCompletedOnboarding` is `true`. A missing or empty file has not
    /// onboarded. Only read for a live credential, since nothing else depends on it.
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
}

impl LoginPrompt {
    /// What it is, after the box's name.
    pub fn says(self) -> &'static str {
        match self {
            LoginPrompt::Absent => "has no Claude login",
            LoginPrompt::Expired => "holds a Claude login whose refresh token has expired",
            LoginPrompt::Onboarding => "has a Claude login but has never finished onboarding",
        }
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every reading of the home has one answer, and what cannot be judged is never a prompt.
    ///
    /// What would make it fail: a live credential reported without asking about onboarding, or an
    /// unreadable file (`None`) taken as a missing login.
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
    }
}
