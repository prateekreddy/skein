//! A GitHub credential's deadline, said before it is one, with the step that renews it.

use super::*;

// ---------- a GitHub credential's deadline, before it is one (SKEIN-928) ----------

/// **How much notice the owner gets before a GitHub credential expires.**
///
/// Thirty days, and the number is chosen against what renewing actually costs rather than against a
/// round figure. Nothing inside the fleet can renew one of these: the token is regenerated on
/// github.com by the person whose account it is, and then re-set against the sandbox from the host.
/// So the window has to be long enough to survive the owner being away from the machine, which a
/// week is not — and short enough that the line is not permanently on the board, which a quarter
/// would be.
///
/// It is a fault rather than a note for the same reason `cover` is: an expiring credential has no
/// symptom at all until the day it has no symptoms left, and on that day every box loses GitHub at
/// once and it reads as an auth bug rather than as a date. If the banner does not say it, nothing
/// does.
pub const RENEW_WINDOW_DAYS: i64 = 30;

/// **What to do about this one**, by where it came from. Prose rather than one command for the
/// sources where a command would be a lie: a token stored in Settings is replaced in Settings, and
/// inventing a CLI for it would send somebody to a prompt that cannot help them.
///
/// The `$GH_TOKEN` arm is, in an sbx sandbox, the fleet's own sandbox-scoped secret, and its recipe
/// carries the two halves that were learned the hard way (SKEIN-928): the permissions the replacement needs, so the
/// new token is not narrower than the one it replaces, and the fact that a fleet rebuild drops it
/// again, because `sbx rm` deletes a sandbox-scoped secret with the sandbox.
pub(crate) fn renew_recipe(source: crate::gitgate::GhToken, fleet: &str) -> String {
    use crate::gitgate::GhToken::*;
    match source {
        Environment => format!(
            "regenerate it on github.com under Settings → Developer settings → personal access \
             tokens, with the same repositories and Contents + Pull requests read/write, then {}",
            match crate::place::Way::here().set_gh_token {
                Some(set) => format!(
                    "on your HOST run:  {}   — and again after any fleet rebuild, because `sbx rm` \
                     deletes a sandbox-scoped secret along with the sandbox",
                    set(fleet)
                ),
                // Not a bare `None`, which is `GhToken::None` here.
                Option::None =>
                    "set it where $GH_TOKEN is set for skein's server, and restart the server"
                        .to_string(),
            }
        ),
        // Each is replaced where it is stored, and a recipe naming the other place would send
        // somebody to a field that does not hold it. A write token is replaced on its own line of
        // the GitHub identities page (SKEIN-1669). The read token is replaced on the same page but
        // not on a line of its own: in its "Read-only token" section beside the identities, whose
        // button says Replace token once one is stored (`idnReadToken`, SKEIN-1728).
        ReadToken => "regenerate it on github.com with the same repositories and permissions, \
                      then open Settings → GitHub identities → Read-only token, press Replace \
                      token and paste the new one"
            .to_string(),
        WritePat => "regenerate it on github.com for the same repositories and permissions, then \
                     open Settings → GitHub identities, press Replace token on that token's own \
                     line and paste the new one: the repositories ticked on it stay ticked"
            .to_string(),
        // The login read is `gh auth token` run by skein's server (`repos::gh_cli_token`), so it is
        // the `gh` of the fleet sandbox the server runs in, under the server's own HOME: not one on
        // the person's machine, and not a box's, whose HOME is its own. And it is asked once per
        // server (`gitgate::gh_login` remembers the answer), so a new login is read only after the
        // server starts again (SKEIN-1939). No page holds it, so this is said in words.
        GhCli => format!(
            "sign gh in again inside the fleet sandbox {fleet} itself (`gh auth login` in that \
             sandbox's own shell, not in a box, whose home is its own), then restart skein's \
             server, which asks gh for its login once each time it starts"
        ),
        // Unreachable from `credential_lives`, which lists only credentials it found. Written out
        // rather than left to a catch-all so that adding a source to `GhToken` fails to compile
        // here instead of silently acquiring the wrong recipe.
        None => String::new(),
    }
}

/// Turn the readings into the line. **Pure**, so every sentence the owner sees — and the threshold
/// that decides whether they see one at all — is proven without a network or a credential.
///
/// The order of the three arms is the order of urgency, and it is the property worth stating: a
/// deadline inside the window is a fault, a reading skein could not take is an `unknown`, and only
/// when neither of those is true is this a pass. An `unknown` can therefore never hide a fault, and
/// a fault can never be downgraded by something else failing to answer.
pub(crate) fn token_expiry_line(
    lives: &[crate::gitgate::CredentialLife],
    fleet: &str,
) -> HealthCheck {
    use crate::gitgate::Life;
    if lives.is_empty() {
        return HealthCheck::satisfied(
            "no GitHub credential is stored, so there is nothing here to expire",
        );
    }
    // The nearest deadline decides the line: it is the one that will strand the fleet first, and a
    // report that leads with anything else buries it.
    let nearest = lives
        .iter()
        .filter_map(|c| match &c.life {
            Life::Expires { when, days } => Some((*days, when, c)),
            _ => None,
        })
        .min_by_key(|(days, _, _)| *days);
    if let Some((days, when, credential)) = nearest {
        if days <= RENEW_WINDOW_DAYS {
            let clock = match days {
                d if d < 0 => format!("expired {} ago, on {when}", days_said(-d)),
                0 => format!("expires today, on {when}"),
                d => format!("expires in {}, on {when}", days_said(d)),
            };
            // A token stored for named repositories strands the boxes of those and no others
            // (SKEIN-1669); anything else is what every repository without its own falls back to.
            let loses = match credential.repos.as_slice() {
                [] => "every box loses GitHub at once".to_string(),
                [one] => format!("the boxes of {one} can no longer reach GitHub with it"),
                [rest @ .., last] => format!(
                    "the boxes of {} and {last} can no longer reach GitHub with it",
                    rest.join(", ")
                ),
            };
            return HealthCheck::unsatisfied(
                format!(
                    "{} {clock}. Nothing inside the fleet can renew it, and when it goes {loses} \
                     — API calls and `git push` alike, which reads as an auth bug rather than as \
                     a date",
                    credential.label
                ),
                renew_recipe(credential.source, fleet),
                match days {
                    d if d < 0 => format!(
                        "it has already gone: {loses}, and that lasts until it is renewed — \
                         pushes, pull requests and reading CI all fail"
                    ),
                    _ => format!(
                        "on {when}, {loses}, and that lasts until it is renewed — pushes, pull \
                         requests and reading CI all fail"
                    ),
                },
            );
        }
    }
    // Something could not be asked. Reported, never counted as a fault — and never as a pass
    // either, which is the arm that matters: GitHub answers a DEAD credential with a 401 and no
    // expiry header at all, so "skein could not tell" is exactly what the worst case looks like.
    if let Some(why) = lives.iter().find_map(|c| match &c.life {
        Life::Unanswered(why) => Some(format!("{}: {why}", c.label)),
        _ => None,
    }) {
        return HealthCheck::unknown(format!(
            "skein could not read an expiry for every credential it holds — {why}"
        ));
    }
    match nearest {
        Some((days, when, credential)) => HealthCheck::satisfied(format!(
            "the nearest deadline is {} in {}, on {when}",
            credential.label,
            days_said(days)
        )),
        Option::None => HealthCheck::satisfied(match lives.len() {
            1 => "1 credential, which GitHub gives no expiry date".to_string(),
            n => format!("{n} credentials, none of which GitHub gives an expiry date"),
        }),
    }
}

/// A count of days as a sentence says it: "1 day", "3 days".
fn days_said(n: i64) -> String {
    match n {
        1 => "1 day".to_string(),
        n => format!("{n} days"),
    }
}

/// The line itself: ask GitHub about every credential skein holds, and say what it answered.
///
/// **Behind a gate, and the gate is not an optimisation.** `/api/health` is polled every fifteen
/// seconds by every open board, and this costs one HTTP request per stored credential — so without
/// one, a fleet with three tokens and four tabs open would spend a thousand requests an hour asking
/// a question whose answer changes once a day. **An hour, not the six that a date's own pace would
/// justify**, because the gate remembers an `unknown` exactly as readily as an answer: a moment's
/// unreachable GitHub would otherwise sit on the board saying so all afternoon.
///
/// **It does not reach out from a test.** Same rule and same reason as `github_reach_health`: a
/// test must not spend the box's shared api.github.com budget, and a unit test that depends on a
/// network is a test that fails for somebody else's reason. The sentences are proven through
/// [`token_expiry_line`], which needs neither.
pub fn token_expiry_health() -> HealthCheck {
    match credential_readings() {
        Some(lives) => token_expiry_line(&lives, &crate::place::fleet_sandbox()),
        Option::None if crate::util::in_test() => HealthCheck::unknown("not asked from a test"),
        Option::None => HealthCheck::unknown("skein has not been able to ask GitHub yet"),
    }
}

/// What GitHub said about every credential skein holds, behind the hourly gate
/// [`token_expiry_health`] describes — one reading, read by the expiry line and by the GitHub line
/// ([`credential_refusal_line`]), so asking it for both costs nothing more (SKEIN-1277).
///
/// **Asked again at once when a credential is stored, replaced or forgotten**: a reading that says
/// a token is refused must not outlive the token, or the person who just replaced it is told for
/// an hour that the new one is refused. `None` from a test, which must not reach GitHub.
pub(crate) fn credential_readings() -> Option<Vec<crate::gitgate::CredentialLife>> {
    static GATE: crate::util::Gate<Vec<crate::gitgate::CredentialLife>> = crate::util::Gate::new();
    static READ_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // Whether the reading the gate holds has a refusal in it, which decides how long it is believed.
    static REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if crate::util::in_test() {
        return Option::None;
    }
    let now = crate::gitgate::credentials_generation();
    if READ_AT.swap(now, std::sync::atomic::Ordering::Relaxed) != now {
        GATE.invalidate();
    }
    let fresh = readings_fresh(REFUSED.load(std::sync::atomic::Ordering::Relaxed));
    GATE.get(fresh, || {
        let lives = crate::gitgate::credential_lives(chrono::Utc::now());
        REFUSED.store(
            lives.iter().any(|c| c.life.refused()),
            std::sync::atomic::Ordering::Relaxed,
        );
        Some(lives)
    })
}

/// How long a credential reading is believed: an hour, or **five minutes when GitHub refused a
/// credential in it** (SKEIN-1277).
///
/// Storing, replacing or forgetting a token in Settings re-reads at once
/// ([`crate::gitgate::credentials_generation`]), but the commonest fix happens where skein cannot
/// see it — `gh auth login` again, a new `$GH_TOKEN` for the sandbox — and an hour-long refusal
/// would go on calling a fixed fleet broken. A healthy reading keeps the hour: it is only an
/// expiry date, and asking every five minutes would spend a request per credential for nothing.
pub(crate) fn readings_fresh(refused: bool) -> std::time::Duration {
    match refused {
        true => std::time::Duration::from_secs(5 * 60),
        false => std::time::Duration::from_secs(60 * 60),
    }
}

/// **The GitHub line is not satisfied while GitHub refuses a credential skein holds** (SKEIN-1277).
///
/// `reach` is the reachability line. It said "the token skein holds is the one GitHub sees" from a
/// connection alone, while that token was being answered 401 — live, on a fleet whose review queue
/// for one repository failed 401 and two more repositories read with the same refused `$GH_TOKEN`.
/// Pure, over the readings and the repositories, so the sentence is proven without a network.
///
/// Only a satisfied reach line is overruled: a blocked GitHub is the more urgent of the two, and a
/// check carries one recipe.
pub(crate) fn credential_refusal_line(
    reach: HealthCheck,
    lives: &[crate::gitgate::CredentialLife],
    slugs: &[String],
    fleet: &str,
) -> HealthCheck {
    if reach.is_fault() {
        return reach;
    }
    let Some(first) = lives.iter().find(|c| c.life.refused()) else {
        return reach;
    };
    let refused: Vec<String> = lives
        .iter()
        .filter(|c| c.life.refused())
        .map(|c| c.label.clone())
        .collect();
    let repos = crate::gitgate::refused_repos(lives, slugs);
    let reach_them = match repos.as_slice() {
        [] => "No managed repository reads with it; anything else that uses it fails".to_string(),
        some => format!(
            "{} repositor{} ha{} no working credential: {}",
            some.len(),
            if some.len() == 1 { "y" } else { "ies" },
            if some.len() == 1 { "s" } else { "ve" },
            some.join(", ")
        ),
    };
    HealthCheck::unsatisfied(
        format!(
            "GitHub is reachable, but it refuses {} (401 Bad credentials). {reach_them}",
            refused.join(" and ")
        ),
        renew_recipe(first.source, fleet),
        match repos.as_slice() {
            [] => "whatever uses it goes on being refused until it is replaced".to_string(),
            some => format!(
                "the boxes of {} cannot push or open a pull request, and their CI cannot be read, \
                 until it is replaced",
                some.join(", ")
            ),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One credential reading, for the expiry tests below. Nothing here reaches GitHub — the whole
    /// point of [`token_expiry_line`] being pure is that the sentence and the threshold are proven
    /// without a network or a credential.
    fn reading(label: &str, life: crate::gitgate::Life) -> crate::gitgate::CredentialLife {
        crate::gitgate::CredentialLife {
            source: crate::gitgate::GhToken::Environment,
            label: label.to_string(),
            id: String::new(),
            repos: Vec::new(),
            life,
        }
    }

    fn expires(label: &str, days: i64) -> crate::gitgate::CredentialLife {
        reading(
            label,
            crate::gitgate::Life::Expires {
                when: "2026-10-15 13:19:49 UTC".into(),
                days,
            },
        )
    }

    /// **The warning fires inside the window and is silent outside it** (SKEIN-928).
    ///
    /// This is the assertion the whole item is for: skein has to see the deadline coming with
    /// enough notice to be acted on, and it has to stay quiet the rest of the time, because a line
    /// that is always on the board is a line nobody reads on the day it matters.
    ///
    /// Counterfactuals, each one named before the assertion was written and each one proven by
    /// sabotage: narrowing `days <= RENEW_WINDOW_DAYS` to `days < 0` — warn only once it is already
    /// too late — makes `a deadline inside the window must be a fault` fail; widening it to
    /// `days <= RENEW_WINDOW_DAYS * 3` makes `a deadline outside the window must be silent` fail.
    /// The boundary day is asserted on purpose: an off-by-one there is a whole day of notice, and
    /// it is exactly the sort of thing that is never noticed from the outside.
    #[test]
    fn a_deadline_inside_the_window_is_a_fault_and_one_outside_it_is_silent() {
        let near = token_expiry_line(
            &[expires("$GH_TOKEN", RENEW_WINDOW_DAYS - 1)],
            "thing-fleet",
        );
        assert!(
            near.is_fault(),
            "a deadline inside the window must be a fault: {near:?}"
        );
        assert!(
            near.detail.contains("$GH_TOKEN") && near.detail.contains("2026-10-15 13:19:49 UTC"),
            "the fault must name the credential and the date: {}",
            near.detail
        );
        assert!(
            !near.fix.is_empty(),
            "an unsatisfied check must never have an empty fix"
        );

        let boundary = token_expiry_line(&[expires("$GH_TOKEN", RENEW_WINDOW_DAYS)], "thing-fleet");
        assert!(
            boundary.is_fault(),
            "the window is inclusive: {RENEW_WINDOW_DAYS} days out must still warn"
        );

        let far = token_expiry_line(
            &[expires("$GH_TOKEN", RENEW_WINDOW_DAYS + 1)],
            "thing-fleet",
        );
        assert_eq!(
            far.level,
            Level::Satisfied,
            "a deadline outside the window must be silent: {far:?}"
        );
        assert!(
            far.fix.is_empty(),
            "a satisfied check must carry no recipe, or the board shows a fix for nothing: {}",
            far.fix
        );
        assert!(
            !far.detail.contains("sbx secret set"),
            "nothing outside the window may print the renewal command: {}",
            far.detail
        );

        // Past the date entirely. Distinguished from "expires today" because they are different
        // sentences and only one of them is still a warning rather than a post-mortem.
        let gone = token_expiry_line(&[expires("$GH_TOKEN", -3)], "thing-fleet");
        assert!(
            gone.is_fault(),
            "an expired credential is a fault: {gone:?}"
        );
        assert!(
            gone.detail.contains("expired 3 days ago"),
            "a credential already past its date must say so, not count down to it: {}",
            gone.detail
        );
    }

    /// **A stored token's warning names the repositories whose boxes lose it, and no others**
    /// (SKEIN-1669). The line reaches the owner as an Inbox row, and "every box loses GitHub" was
    /// said of a token only two repositories use.
    ///
    /// What fails it: saying the fleet-wide sentence for every source (the first assertion); a
    /// stored token's sentence said for `$GH_TOKEN` too (the last).
    #[test]
    fn a_stored_tokens_deadline_names_the_repositories_that_lose_it() {
        let stored = |repos: &[&str]| crate::gitgate::CredentialLife {
            source: crate::gitgate::GhToken::WritePat,
            label: "work-pat".into(),
            id: "work-pat".into(),
            repos: repos.iter().map(|r| r.to_string()).collect(),
            life: crate::gitgate::Life::Expires {
                when: "2026-10-15 13:19:49 UTC".into(),
                days: 3,
            },
        };
        let two = token_expiry_line(&[stored(&["acme/api", "acme/web"])], "thing-fleet");
        assert!(two.is_fault(), "{two:?}");
        assert!(
            two.detail.contains("work-pat expires in 3 days,")
                && two
                    .detail
                    .contains("the boxes of acme/api and acme/web can no longer reach GitHub")
                && !two.detail.contains("every box"),
            "{}",
            two.detail
        );
        let three = token_expiry_line(&[stored(&["a/one", "a/two", "a/three"])], "thing-fleet");
        assert!(
            three
                .detail
                .contains("the boxes of a/one, a/two and a/three can"),
            "{}",
            three.detail
        );
        let one = token_expiry_line(&[stored(&["a/one"])], "thing-fleet");
        assert!(
            one.detail.contains("the boxes of a/one can"),
            "{}",
            one.detail
        );
        let fleet = token_expiry_line(&[expires("$GH_TOKEN", 3)], "thing-fleet");
        assert!(
            fleet.detail.contains("every box loses GitHub at once")
                && !fleet.detail.contains("the boxes of"),
            "{}",
            fleet.detail
        );
    }

    /// **GitHub reachable is not GitHub working: a refused credential makes the GitHub line a
    /// fault, naming the repositories left with nothing that works** (SKEIN-1277).
    ///
    /// Live: `$GH_TOKEN` answered 401 while this line read "the token skein holds is the one
    /// GitHub sees", and two repositories with no token of their own fell back to it. Here three
    /// repositories, one with a stored token of its own; `$GH_TOKEN` is refused.
    ///
    /// What makes this fail: returning `reach` whatever the readings say (`a refused credential is
    /// a fault`); naming every repository rather than the ones reading with the refused credential
    /// (`a repository with its own working token is not named`); or a `refused()` that does not
    /// recognise GitHub's 401 sentence.
    #[test]
    fn a_credential_github_refuses_is_a_fault_on_the_github_line_naming_its_repositories() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("GH_TOKEN", "skein-test-gho-refused")
            .unset("GITHUB_TOKEN");
        crate::gitgate::set_write_credential("own", "", &["acme/own".into()]).unwrap();
        crate::gitgate::set_credential_token("own", "skein-test-pat-own").unwrap();
        let slugs: Vec<String> = ["acme/own", "acme/other", "acme/third"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let reachable = HealthCheck::satisfied("available");
        let refused = [reading(
            "$GH_TOKEN",
            crate::gitgate::Life::Unanswered("GitHub answered 401: Bad credentials".into()),
        )];

        let line = credential_refusal_line(reachable.clone(), &refused, &slugs, "thing-fleet");
        assert!(line.is_fault(), "a refused credential is a fault: {line:?}");
        assert!(
            line.detail.contains("$GH_TOKEN")
                && line.detail.contains("acme/other")
                && line.detail.contains("acme/third"),
            "it names the credential and the repositories reading with it: {}",
            line.detail
        );
        assert!(
            !line.detail.contains("acme/own"),
            "a repository with its own working token is not named: {}",
            line.detail
        );
        assert!(line.fix.contains("sbx secret set github"), "{}", line.fix);

        let slow = [reading(
            "$GH_TOKEN",
            crate::gitgate::Life::Unanswered("GitHub did not answer within 10s".into()),
        )];
        assert!(
            !credential_refusal_line(reachable, &slow, &slugs, "thing-fleet").is_fault(),
            "a GitHub that did not answer has refused nothing"
        );
    }

    /// **A refusal is re-read within minutes; a healthy reading keeps the hour** (SKEIN-1277).
    ///
    /// A token fixed outside skein — `gh auth login`, a new `$GH_TOKEN` — bumps nothing skein can
    /// see, so a refused reading must age out on its own and soon. What makes this fail: one TTL for
    /// both (either assertion, depending on which), e.g. `true => 60 * 60`.
    #[test]
    fn a_refused_reading_is_re_read_within_minutes_and_a_healthy_one_keeps_the_hour() {
        use std::time::Duration;
        assert!(
            readings_fresh(true) <= Duration::from_secs(5 * 60),
            "a refusal must not stand for an hour after the token is fixed outside skein"
        );
        assert!(
            readings_fresh(false) >= Duration::from_secs(60 * 60),
            "a healthy reading is only an expiry date, and keeps the hourly gate"
        );
    }

    /// **A reading skein could not take is never a pass, and never hides a fault** (SKEIN-928).
    ///
    /// GitHub answers a dead credential with a 401 and no expiry header at all, so "no header" is
    /// what the worst case looks like as well as the best. The three arms are ordered fault →
    /// unknown → pass, and both directions of that order are asserted here.
    ///
    /// Counterfactual: moving the `Unanswered` arm above the deadline arm makes
    /// `a fault outranks an unknown` fail; returning `satisfied` instead of `unknown` for an
    /// unanswered reading makes `an unanswered reading must never read as a pass` fail.
    #[test]
    fn an_unanswered_reading_is_never_a_pass_and_never_outranks_a_fault() {
        let unsure = token_expiry_line(
            &[reading(
                "$GH_TOKEN",
                crate::gitgate::Life::Unanswered("GitHub said 401: Bad credentials".into()),
            )],
            "thing-fleet",
        );
        assert_eq!(
            unsure.level,
            Level::Unknown,
            "an unanswered reading must never read as a pass: {unsure:?}"
        );
        assert!(
            unsure.detail.contains("Bad credentials"),
            "the reason skein could not tell is the only useful part of an unknown: {}",
            unsure.detail
        );

        let both = token_expiry_line(
            &[
                reading(
                    "the read token in Settings",
                    crate::gitgate::Life::Unanswered("GitHub did not answer within 20s".into()),
                ),
                expires("$GH_TOKEN", 2),
            ],
            "thing-fleet",
        );
        assert!(
            both.is_fault(),
            "a fault outranks an unknown — a credential skein could not ask about must not hide \
             one it could: {both:?}"
        );

        let endless = token_expiry_line(
            &[reading("$GH_TOKEN", crate::gitgate::Life::Endless)],
            "thing-fleet",
        );
        assert_eq!(
            endless.level,
            Level::Satisfied,
            "a token GitHub gives no expiry for is a supported state, not a fault: {endless:?}"
        );
        assert!(
            token_expiry_line(&[], "thing-fleet").level == Level::Satisfied,
            "holding no GitHub credential at all is not a fault either"
        );
    }

    /// **Each source gets the recipe that would actually replace it** (SKEIN-928).
    ///
    /// The fleet's own sandbox-scoped secret is renewed with a host command naming the sandbox, and
    /// a token stored in Settings is pasted back into Settings. One recipe for both would send
    /// somebody to the wrong place at the moment they are already blocked.
    ///
    /// Counterfactual: collapsing `renew_recipe` to a single string for every source makes
    /// `must not be told to run an sbx command` fail; dropping `{fleet}` from the environment arm
    /// makes `must name the sandbox` fail — and a recipe with a placeholder in it is the half of
    /// the answer nobody can copy.
    #[test]
    fn the_recipe_names_the_step_that_replaces_this_credential() {
        use crate::gitgate::GhToken;
        let fleet = renew_recipe(GhToken::Environment, "thing-fleet");
        assert!(
            fleet.contains("sbx secret set github --sandbox thing-fleet"),
            "the fleet secret's recipe must name the sandbox, copyable: {fleet}"
        );
        assert!(
            fleet.contains("Contents") && fleet.contains("Pull requests"),
            "a replacement narrower than what it replaces breaks pushes a week later: {fleet}"
        );
        assert!(
            fleet.contains("sbx rm"),
            "a fleet rebuild drops a sandbox-scoped secret, and that is the half people are bitten \
             by twice: {fleet}"
        );

        for stored in [GhToken::ReadToken, GhToken::WritePat] {
            let recipe = renew_recipe(stored, "thing-fleet");
            assert!(
                !recipe.contains("sbx secret set"),
                "a token stored in Settings must not be told to run an sbx command: {recipe}"
            );
        }
        // And each stored token is sent to the field that holds it (SKEIN-1179, SKEIN-1669,
        // SKEIN-1728): the read token to the "Read-only token" section of the GitHub identities
        // page, a write token to its own line of that page, which replaces it keeping its ticks.
        // One sentence for both arms, or either naming another page, makes one of these fail.
        let read = renew_recipe(GhToken::ReadToken, "thing-fleet");
        assert!(
            read.contains("Settings → GitHub identities → Read-only token")
                && read.contains("Replace token")
                && !read.contains("GitHub & keys")
                && !read.contains("Your GitHub identity"),
            "the read token's recipe names somewhere else: {read}"
        );
        let repo = renew_recipe(GhToken::WritePat, "thing-fleet");
        assert!(
            repo.contains("Settings → GitHub identities")
                && repo.contains("Replace token")
                && !repo.contains("Read-only token")
                && !repo.contains("GitHub & keys")
                && !repo.contains("Settings → Repositories"),
            "a write token's recipe names somewhere else: {repo}"
        );
    }
}
