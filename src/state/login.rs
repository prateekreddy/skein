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
//! The observing is `fleet::box_login`, which reads the box's files without following a link
//! below its home.

/// What the box's `~/.claude/.credentials.json` holds, judged as `fleet::login_state` judges a
/// credential: tokens in the `claudeAiOauth` block, its refresh token's recorded expiry, and its
/// last successful refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    /// No file, which is what signing out in Claude Code leaves, an empty one, or one with no
    /// tokens Claude Code takes for a login.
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

/// How good one copy of a login is, as the heal's `rank()` reads it inside the fleet sandbox: when
/// it last refreshed (`expiresAt`, the only evidence in the file that it works) and the file's own
/// mtime as the tiebreak. `None` is a copy nothing may be given from: no login in it, or a refresh
/// token past its own expiry. Only these numbers leave the sandbox; the credential never does.
pub type Rank = Option<(i64, f64)>;

/// One copy of the fleet's login, for [`reconcile`].
#[derive(Debug, Clone, PartialEq)]
pub struct Copy {
    /// Where it is, inside the fleet sandbox.
    pub path: String,
    pub rank: Rank,
    /// The fleet's own copy, `$HOME`'s: what seeds every new box and is saved to the host.
    pub fleet: bool,
}

/// What [`reconcile`] says to do: give `source`'s login to each of `give`, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Heal {
    pub source: String,
    pub give: Vec<String>,
}

/// **The login noun's reconcile**: which copy is the fleet's login, and which copies are given it.
///
/// The best copy is the one that refreshed last, ties broken by mtime and then by path; nothing
/// when no copy ranks. Every copy strictly worse is given it, not only the dead ones, so a refresh
/// in one box reaches the boxes whose copy it superseded before they spend a token that is gone
/// (SKEIN-488). **Except the fleet's own copy, which is replaced only when it ranks `None`: no
/// login in it, or a refresh token past its own expiry** (ISO-5): everything a rank says is the file's claim about itself, and a box that won on
/// its own word would hand skein its credential for every box. `fleet::heal_logins` carries the
/// plan out inside the sandbox, and gives a copy only if its rank and the source's are still what
/// they were when the plan was made.
pub fn reconcile(copies: &[Copy]) -> Option<Heal> {
    use std::cmp::Ordering;
    let (top, source) = copies
        .iter()
        .filter_map(|c| c.rank.map(|r| (r, c.path.as_str())))
        .max_by(|(a, pa), (b, pb)| order(a, b).then(pa.cmp(pb)))?;
    let give = copies
        .iter()
        .filter(|c| c.path != source)
        .filter(|c| match &c.rank {
            None => true,
            Some(r) => !c.fleet && order(r, &top) == Ordering::Less,
        })
        .map(|c| c.path.clone())
        .collect();
    Some(Heal {
        source: source.to_string(),
        give,
    })
}

/// Which of two ranks refreshed later: the one order every election here is made in.
fn order(a: &(i64, f64), b: &(i64, f64)) -> std::cmp::Ordering {
    a.0.cmp(&b.0)
        .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
}

/// **The login a box takes with it when it is deleted**: `going`'s, given to the fleet's own copy when
/// it refreshed later than every other copy there is, by [`reconcile`]'s order. `None` when another
/// box holds one as good, or the fleet does: nothing is lost then.
///
/// The one time a box's login replaces a fleet's that has not expired. The refresh that made it
/// superseded the fleet's, and after the delete no copy of it is left to heal from
/// (docs/decisions/login-is-judged-by-its-last-refresh.md).
pub fn last_of(copies: &[Copy], going: &str) -> Option<Heal> {
    let own = copies.iter().find(|c| c.path == going)?.rank?;
    let beaten = |c: &Copy| {
        c.rank
            .is_none_or(|r| order(&r, &own) == std::cmp::Ordering::Less)
    };
    let fleet = copies.iter().find(|c| c.fleet)?;
    copies
        .iter()
        .filter(|c| c.path != going)
        .all(beaten)
        .then(|| Heal {
            source: going.to_string(),
            give: vec![fleet.path.clone()],
        })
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

    fn copy(path: &str, rank: Rank, fleet: bool) -> Copy {
        Copy {
            path: path.into(),
            rank,
            fleet,
        }
    }

    /// **The fleet's own copy, holding a login, is never replaced on a box's word; a box's copy
    /// that only looks alive is.** A box that writes a later `expiresAt` into its own file ranks
    /// best, and its claim is all that rank is, so the fleet's copy keeps what it holds. A box
    /// whose copy was superseded by another's refresh still claims to be alive, and is given the
    /// newer one. A fleet copy that ranks `None`, with no login or an expired refresh token, is
    /// filled: there is nothing to poison.
    ///
    /// What would make it fail: [`reconcile`] replacing every copy strictly worse whoever holds
    /// it (the fleet's copy is in `give`), or replacing only copies with no login (the superseded
    /// box is left out).
    #[test]
    fn the_fleets_copy_is_replaced_only_in_a_vacuum_and_a_superseded_box_is_healed() {
        let copies = [
            copy("/sandbox/fleet", Some((1_000, 5.0)), true),
            copy("/boxes/a", Some((9_000, 1.0)), false),
            copy("/boxes/b", Some((2_000, 9.0)), false),
            copy("/boxes/c", None, false),
            copy("/boxes/d", Some((9_000, 1.0)), false),
        ];
        assert_eq!(
            reconcile(&copies),
            Some(Heal {
                // A tie on rank goes to the later path, as the heal's own `max` breaks it.
                source: "/boxes/d".into(),
                give: vec!["/boxes/b".into(), "/boxes/c".into()],
            })
        );
        let vacuum = [
            copy("/sandbox/fleet", None, true),
            copy("/boxes/a", Some((9_000, 1.0)), false),
        ];
        assert_eq!(
            reconcile(&vacuum),
            Some(Heal {
                source: "/boxes/a".into(),
                give: vec!["/sandbox/fleet".into()],
            })
        );
        assert_eq!(reconcile(&[copy("/boxes/c", None, false)]), None);
    }

    /// **A deleted box's login is the fleet's only when it is the newest there is and no other box has
    /// it.**
    ///
    /// What would make it fail: an older login, or one with nothing in it, given over a newer; or a
    /// box's taken on its word while another box still holds as good a one.
    #[test]
    fn a_deleted_boxs_login_is_kept_only_when_it_is_the_last_of_the_newest() {
        let last = |fleet: Rank, going: Rank, other: Rank| {
            let copies = [
                copy("/sandbox/fleet", fleet, true),
                copy("/boxes/going", going, false),
                copy("/boxes/other", other, false),
            ];
            last_of(&copies, "/boxes/going").map(|h| (h.source, h.give))
        };
        let (old, new) = (Some((1_000, 5.0)), Some((9_000, 1.0)));
        let kept = Some((
            "/boxes/going".to_string(),
            vec!["/sandbox/fleet".to_string()],
        ));
        assert_eq!(last(old, new, None), kept);
        assert_eq!(last(old, new, old), kept);
        assert_eq!(last(None, old, None), kept);
        assert_eq!(last(new, old, None), None);
        assert_eq!(last(old, new, new), None);
        assert_eq!(last(new, new, None), None);
        assert_eq!(last(old, None, None), None);
    }
}
