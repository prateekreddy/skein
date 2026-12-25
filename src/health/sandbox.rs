//! The sandbox the boxes run in: the host warden, the isolation cover every running box should be
//! under, and the git scope a box holds.

use super::*;

/// Whether the host warden is answering, and what that changes — which is **information, not a
/// verdict** (SKEIN-1184).
///
/// The warden is optional (`docs/decisions/warden-audits-and-observes.md`): it records what skein
/// reports, lists the host's sandboxes, and keeps the SSH tunnels a person approves. Every other
/// host act is a command skein shows the person. So no warden is a supported state with an
/// ordinary path through it, and this line says what this fleet has rather than grading it.
///
/// **Why no warden is not a fault**: nothing skein offers waits on one. A fleet is created by the
/// person on the host before skein exists (`README.md`, "Getting started"), a resize from inside
/// the fleet is always the line to run on the host (`fleet_lifecycle_refusal`), and a tunnel the
/// warden will not keep is a prompt carrying the command, why, and what declining costs. A fault
/// would also need a fix, and the only one is to compile Rust on a host the install deliberately
/// keeps free of it (`docs/decisions/warden-audits-and-observes.md`).
///
/// **Something answering and refusing is still a fault**, because that is a warden somebody tried
/// to run and got wrong — a port the two ends disagree about — and it has one fix. It does not
/// reach the banner (`OnBanner::NotCounted` in `report.rs`); it stays on the diagnostics pane,
/// where a person looking at their warden will see it.
pub(super) fn warden_health(seen: Option<crate::warden_client::Sighting>) -> HealthCheck {
    // Said whichever way the check goes, because setting the warden's own variable on a client is a
    // mistake even when something happens to answer: it means this process is not asking where the
    // person thinks it is. It rides on the check rather than being a line of its own — a reader
    // looking at the warden is exactly the reader who needs it.
    let misdirected = crate::warden_client::misdirected();
    let note = |text: String| match &misdirected {
        Some(said) => format!("{text}\n{said}"),
        None => text,
    };
    match seen {
        Some(sighting) => HealthCheck::satisfied(note(format!(
            "answering on {}: it records what skein reports and keeps the SSH tunnels you approve \
             ({} sandbox(es) in view)",
            crate::warden_client::where_it_asks(),
            sighting.sandboxes.len()
        ))),
        None => match crate::warden_client::sighting_trouble() {
            // It answered, and it is not a warden this skein can use. Do not send anybody to a
            // compiler: the detail stays the client's own words and the fix is about the port.
            Some(crate::warden_client::Unseen::Answered) => not_a_warden(
                note(crate::warden_client::sighting_failure().unwrap_or_else(|| {
                    "the host warden did not answer, and no reason was recorded".into()
                })),
                &crate::warden_client::where_it_asks(),
            ),
            // Nothing there: the ordinary state of an install that never ran one. Where it looked
            // is still said, because somebody who IS running a warden and reads this needs the
            // address to see why this one cannot reach it.
            _ => HealthCheck::satisfied(note(format!(
                "none answering at {} \u{2014} that is fine. When skein needs something done on \
                 the host, it shows you the command to run. `skein-warden`, running on the host, \
                 keeps an SSH tunnel to another machine open for you instead, after you approve it \
                 in its terminal.",
                crate::warden_client::where_it_asks()
            ))),
        },
    }
}

/// The warden line when something answers at `asked` and it is not a warden this skein can use;
/// `said` is the client's own words for what came back.
pub(super) fn not_a_warden(said: String, asked: &str) -> HealthCheck {
    HealthCheck::unsatisfied(
        said,
        format!(
            "something is answering on {asked} and it is not a warden this skein can use. Check \
             what is on that port, and that both ends agree about which one it is: \
             `$SKEIN_WARDEN` moves the client, `$SKEIN_WARDEN_PORT` moves the warden, and setting \
             only one of them aims skein at whatever else happens to be listening."
        ),
        "skein hands nothing to a warden while that port answers this way: a tunnel to another \
         machine is shown for you to run by hand, as every other host command already is",
    )
}

/// The warden line on its own, for `skein doctor`.
///
/// Public for the same reason [`health_report_gitgate`] is: the CLI builds its own list rather than
/// rendering the whole report, so a check that is only reachable through `health_report` is one the
/// terminal never shows.
pub fn warden_report() -> HealthCheck {
    warden_health(crate::warden_client::sighting())
}

/// The isolation line: whether every running box is as its next start would make it.
///
/// A fault rather than a note, and the argument had two sides. Against: the fix costs whatever the
/// agent in that box had half-finished, so somebody may reasonably put it off, and a red mark they
/// cannot clear without losing work is the shape of an alarm people learn to ignore. For, and it
/// wins: every other thing on this panel is skein failing at something, and this is the fleet being
/// less isolated than the person running it believes. That belief is exactly what a per-box cover
/// was built to make safe, and a quiet note is how the gap went unnoticed long enough to be found
/// by looking at a box rather than by reading the board.
///
/// Each box is named with what it started before (`fleet::restart_reasons_said`), the page's own
/// words for it, because a rolled-out CLI and a cover that hides less are different reasons to put
/// a restart off (SKEIN-1518). What a restart costs is said too, since this is a decision about
/// somebody's unfinished work rather than an instruction.
pub fn cover_health(uncovered: &[RestartToApply]) -> HealthCheck {
    let Some(first) = uncovered.first() else {
        return HealthCheck::satisfied("every running box is as its next start would make it");
    };
    // The box the fix and its cost speak of: one that may be less isolated, when there is one, so
    // that no box waiting for something else hides it.
    let less_isolated = uncovered
        .iter()
        .find(|b| b.stale.is_empty() || b.stale.iter().any(|k| ISOLATION.contains(&k.as_str())));
    let mut by_reason: Vec<(String, Vec<&str>)> = Vec::new();
    for b in uncovered {
        let said = crate::fleet::restart_reasons_said(&b.stale);
        match by_reason.iter_mut().find(|(s, _)| *s == said) {
            Some((_, names)) => names.push(&b.name),
            None => by_reason.push((said, vec![&b.name])),
        }
    }
    let said: Vec<String> = by_reason
        .iter()
        .map(|(why, names)| format!("{} (started before {why})", names.join(", ")))
        .collect();
    let name = &less_isolated.unwrap_or(first).name;
    HealthCheck::unsatisfied(
        format!(
            "waiting for a restart to pick up what changed: {}",
            said.join("; ")
        ),
        // Restart on its page is the whole box here, not the agent alone: these are exactly the
        // rows whose `cover` is "older" ([`RestartToApply::of`]), which `boxRestartPlan` restarts
        // whole (SKEIN-1939).
        format!(
            "Restart, on {name}'s page, which restarts the whole box: that starts it as skein \
             would now, isolation included. Its checkout and its branch are untouched; whatever \
             the agent was part-way through is not, so pick the moment"
        ),
        match less_isolated.is_some() {
            false => format!(
                "{name} runs on as it was started, without that change, until its next start; its \
                 isolation is the current one"
            ),
            true => format!(
                "{name} keeps the isolation it was started with for as long as it runs, so it may \
                 still see what this skein's covers hide from a box; its next start puts it under \
                 the current one"
            ),
        },
    )
}

/// The reasons to restart a box that are about what it can see (`fleet::RESTART_REASONS`), so one
/// stale for the others alone is not said to be less isolated than it is.
const ISOLATION: [&str; 5] = ["launcher", "home", "workshop", "exposure", "mounts"];

/// A running box that a restart would change, and the keys of what (`board::BoxView::stale`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartToApply {
    pub name: String,
    pub stale: Vec<String>,
}

impl RestartToApply {
    /// The boxes among these rows that are running and not as a start would make them now.
    pub fn of(views: &[crate::board::BoxView]) -> Vec<RestartToApply> {
        views
            .iter()
            .filter(|view| view.cover == "older")
            .map(|view| RestartToApply {
                name: view.name.clone(),
                stale: view.stale.clone(),
            })
            .collect()
    }
}

/// Running boxes with no memory ceiling on them, for the CLI, which prints its lines one at a time
/// rather than from a report.
pub fn uncapped_boxes() -> Vec<String> {
    crate::board::load_views()
        .into_iter()
        .filter(|view| !view.ceiling.is_empty() && !crate::fleet::is_capped(&view.ceiling))
        .map(|view| view.name)
        .collect()
}

/// Which running boxes are not behind the signal wall, read from their rows (SKEIN-1901): each one
/// outside it that nobody chose, with why; each one no launcher answered for (SKEIN-1915); and the
/// workshop box, which is outside it by design.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SignalWall {
    /// `(name, why)` for each `unscoped` row, `why` as [`crate::fleet::signals_unscoped`] gives it.
    pub unscoped: Vec<(String, String)>,
    /// Each running box whose record says nothing either way: it started on a launcher from before
    /// `SKEIN_SIGNALS`, so it is not known to be behind the wall, and is not counted as behind it.
    pub unrecorded: Vec<String>,
    /// Each `workshop` row.
    pub workshop: Vec<String>,
}

/// Running boxes outside the signal wall, or not known to be behind it, for `skein doctor`'s
/// `signals` line.
pub fn unscoped_boxes() -> SignalWall {
    signals_of(&crate::board::load_views())
}

/// [`unscoped_boxes`] over rows already read. A row with no word at all is a stopped box or an
/// unreadable record, and is in none of the three: `board::load_views` gives every running box it
/// can read a word, `unrecorded` when its launcher did not say.
pub fn signals_of(views: &[crate::board::BoxView]) -> SignalWall {
    SignalWall {
        unscoped: views
            .iter()
            .filter_map(|v| {
                crate::fleet::signals_unscoped(&v.signals)
                    .map(|why| (v.name.clone(), why.to_string()))
            })
            .collect(),
        unrecorded: views
            .iter()
            .filter(|v| v.signals == crate::fleet::SIGNALS_UNRECORDED)
            .map(|v| v.name.clone())
            .collect(),
        workshop: views
            .iter()
            .filter(|v| v.signals == "workshop")
            .map(|v| v.name.clone())
            .collect(),
    }
}

/// The sentence for boxes no launcher answered for (SKEIN-1915): not known to be behind the wall,
/// why, and what puts them behind it. Before it, an empty record counted as behind the wall, and
/// the doctor said every running box was while `box isolation` listed boxes started before it.
fn unrecorded_said(names: &[String]) -> String {
    match names {
        [one] => format!(
            "{one} is not known to be behind the signal wall: it started before skein recorded \
             which side of the wall a box is on, and its next start puts it behind it"
        ),
        many => format!(
            "{} are not known to be behind the signal wall: each started before skein recorded \
             which side of the wall a box is on, and its next start puts it behind it",
            many.join(", ")
        ),
    }
}

/// The `signals` line. Satisfied only when every running box's record says it is behind the wall,
/// the workshop box named as outside it by design rather than as a fault. Unsatisfied for any box
/// that is outside it without anyone choosing that, with why and what puts the wall up. Unknown,
/// not satisfied, for a box whose record does not say (SKEIN-1915), with the restart that answers.
pub fn signals_health(wall: &SignalWall) -> HealthCheck {
    let SignalWall {
        unscoped,
        unrecorded,
        workshop,
    } = wall;
    if unscoped.is_empty() && unrecorded.is_empty() {
        return HealthCheck::satisfied(match workshop.as_slice() {
            [] => "every running box is behind the signal wall".to_string(),
            [one] => format!(
                "every running box is behind the signal wall, except the developer box {one}, \
                 which is outside it by design"
            ),
            many => format!(
                "every running box is behind the signal wall, except the developer boxes {}, \
                 which are outside it by design",
                many.join(", ")
            ),
        });
    }
    if unscoped.is_empty() {
        let first = &unrecorded[0];
        return HealthCheck {
            level: Level::Unknown,
            detail: format!(
                "{}{}",
                unrecorded_said(unrecorded),
                match workshop.as_slice() {
                    [] => String::new(),
                    [one] => format!(". The developer box {one} is outside it by design"),
                    many => format!(
                        ". The developer boxes {} are outside it by design",
                        many.join(", ")
                    ),
                }
            ),
            fix: format!(
                "{} — its start puts it behind the wall, and its record then says so. Its \
                 checkout and its branch are untouched; whatever the agent was part-way through \
                 is not, so pick the moment",
                crate::place::stop_and_reopen(first)
            ),
            if_declined: format!(
                "nothing says whether what runs in {first} can stop or kill skein's own processes \
                 and every other box's, until it restarts"
            ),
            ..HealthCheck::unknown("")
        };
    }
    let said: Vec<String> = unscoped
        .iter()
        .map(|(name, why)| format!("{name} ({})", crate::fleet::unscoped_reason(why)))
        .collect();
    let first = &unscoped[0].0;
    let fix = match unscoped.iter().find(|(_, why)| why == "no-skein") {
        Some((name, _)) => format!(
            "install skein again, which puts it in the fleet's .skein folder, then {} to start it \
             behind the wall",
            crate::place::stop_and_reopen(name)
        ),
        None => format!(
            "the sandbox needs a kernel with Landlock ABI 6 or newer (Linux 6.12). Nothing skein \
             can set changes this; on a newer kernel, {} to start it behind the wall",
            crate::place::stop_and_reopen(first)
        ),
    };
    HealthCheck::unsatisfied(
        format!(
            "{} outside the signal wall, so what runs in {} can signal skein and every other box: \
             {}{}",
            match unscoped.len() {
                1 => "one box is".to_string(),
                n => format!("{n} boxes are"),
            },
            match unscoped.len() {
                1 => "it",
                _ => "them",
            },
            said.join("; "),
            match unrecorded.is_empty() {
                true => String::new(),
                false => format!(". {}", unrecorded_said(unrecorded)),
            }
        ),
        fix,
        format!(
            "anything running in {first} can stop or kill skein's own processes and every other \
             box's, until it restarts behind the wall"
        ),
    )
}

/// Running boxes whose last start or relaunch brought them up and then stopped, at provisioning
/// or after (SKEIN-1923), for `skein doctor`'s `starts` line: `(name, where it stopped)`.
pub fn unfinished_starts() -> Vec<(String, String)> {
    unfinished_of(&crate::board::load_views())
}

/// [`unfinished_starts`] over rows already read. The board's own condition, read off the row it
/// made of it (SKEIN-1922): a `failure` on a box that is up, which the board writes only for a last
/// start that stopped at [`crate::fleet::StartStep::Provision`] or later. A `failed` or `starting`
/// row is a box that is not up, or not up yet, and says its start its own way; an `unknown` one is
/// not known to be running, which is what the line says of each it names.
pub fn unfinished_of(views: &[crate::board::BoxView]) -> Vec<(String, String)> {
    views
        .iter()
        .filter(|v| {
            v.failure.is_some()
                && !["failed", "starting", "stale", "unknown"].contains(&v.state.as_str())
        })
        .filter_map(|v| {
            let start = v.start.as_ref()?;
            ["provision", "ready"]
                .contains(&start.step.as_str())
                .then(|| (v.name.clone(), start.doing.clone()))
        })
        .collect()
}

/// The `starts` line: satisfied when no running box's last start stopped part-way, and
/// unsatisfied naming each one that did, with where, and the restart that runs the whole start
/// again: the page's Restart, whole-box for an unfinished start (`boxStartUnfinished`, SKEIN-1939).
pub fn starts_health(unfinished: &[(String, String)]) -> HealthCheck {
    let Some((first, _)) = unfinished.first() else {
        return HealthCheck::satisfied("every running box's last start finished");
    };
    let said: Vec<String> = unfinished
        .iter()
        .map(|(name, doing)| match doing.is_empty() {
            true => name.clone(),
            false => format!("{name} (stopped at: {})", doing.to_lowercase()),
        })
        .collect();
    HealthCheck::unsatisfied(
        format!(
            "{} running, but {} last start did not finish, so {} may be missing its kit and hooks: \
             {}",
            match unfinished.len() {
                1 => "one box is".to_string(),
                n => format!("{n} boxes are"),
            },
            match unfinished.len() {
                1 => "its",
                _ => "each one's",
            },
            match unfinished.len() {
                1 => "it",
                _ => "each",
            },
            said.join("; ")
        ),
        // The page's Restart is the whole box for these rows: a box that is up with a start
        // failure on it is `boxStartUnfinished`, which `boxRestartPlan` restarts whole.
        format!(
            "Restart, on {first}'s page, runs its whole start again, provisioning included. It \
             stops everything running in the box first; its files and conversation stay"
        ),
        format!(
            "{first}'s hooks may not report its turns, so the board can show it idle or quiet \
             while it works, and whatever its kit sets up is missing, until it is restarted"
        ),
    )
}

/// The boxes [`cover_health`] is about.
///
/// A separate entry point because `skein doctor` prints its lines one at a time rather than from a
/// report, and the CLI is where somebody looks when the cockpit is the thing that is not running.
pub fn uncovered_boxes() -> Vec<RestartToApply> {
    RestartToApply::of(&crate::board::load_views())
}

/// The GitHub scope line, unless a repository's identity has more to say: one recorded and gone is a
/// fault, and one not chosen yet a warning (SKEIN-2031). The question itself is a row of the Inbox
/// of its own ([`crate::queue::identity_rows`]). A repository the owner set to no identity is
/// neither.
pub(super) fn git_scope_health() -> HealthCheck {
    let line = scope_line();
    if line.is_fault() {
        return line;
    }
    let gone = crate::gitgate::identities_gone();
    if !gone.is_empty() {
        return identity_gone_row(&gone);
    }
    let asked: Vec<String> = crate::gitgate::identity_questions()
        .into_iter()
        .map(|q| q.says)
        .collect();
    match asked.is_empty() {
        true => line,
        false => identity_row(&asked),
    }
}

/// The fault of repositories recorded under an identity skein no longer has, each `(repo, identity)`.
pub(super) fn identity_gone_row(gone: &[(String, String)]) -> HealthCheck {
    let said: Vec<String> = gone
        .iter()
        .map(|(repo, identity)| {
            format!("{repo} uses GitHub identity {identity:?}, which skein no longer has")
        })
        .collect();
    HealthCheck::unsatisfied(
        said.join("; "),
        "under Settings → GitHub identities, choose another in the Identity column beside each, or \
         No identity",
        "their boxes get no GitHub token until then: they cannot push, use gh or reach a private \
         repository",
    )
}

/// Where an identity is chosen, as a note kept at add says it. The row's fix says it, once, and a
/// question that says it too has that sentence left out (SKEIN-1642).
const CHOSEN_AT: &str = crate::gitgate::CHOOSE_STEP;

/// The warning ([`Level::Unknown`], as a stale login's is) for repositories waiting for an identity:
/// each question its own sentence, and the place to answer them said once, in the fix.
///
/// A question is either `gitgate::identity_questions`' own, which names no place, or the note kept
/// at add, which ends "Choose one in the Identity column beside it, under Settings → GitHub identities".
/// Joined bare, two of them ran into one another with no full stop between, and the fix said the
/// note's last sentence again after each.
pub(super) fn identity_row(asked: &[String]) -> HealthCheck {
    let questions: Vec<String> = asked.iter().map(|q| question_sentence(q)).collect();
    let whose = match asked.len() {
        1 => "the repository",
        _ => "each repository",
    };
    HealthCheck {
        fix: format!(
            "under Settings → GitHub identities, choose one in the Identity column beside {whose}, \
             or No identity if its boxes need no GitHub access"
        ),
        if_declined: format!(
            "the boxes of {whose} get no GitHub token: they cannot push, use gh or reach a private \
             repository. They start, run and commit as usual"
        ),
        ..HealthCheck::unknown(questions.join(" "))
    }
}

/// One question as a sentence, closed with a full stop, without the sentence telling the owner
/// where to choose — unless that is all it says.
pub(crate) fn question_sentence(q: &str) -> String {
    let q = q.trim();
    let kept: Vec<&str> = q
        .split_inclusive(". ")
        .map(str::trim)
        .filter(|s| !s.contains(CHOSEN_AT))
        .collect();
    let text = match kept.is_empty() {
        true => q.to_string(),
        false => kept.join(" "),
    };
    match text.ends_with(['.', '!', '?']) {
        true => text,
        false => format!("{text}."),
    }
}

/// The scope line when nothing can issue a box a token: `why`, and the stored tokens GitHub
/// refused.
pub(super) fn nothing_can_issue(why: &str, refused: &[String]) -> HealthCheck {
    HealthCheck::unsatisfied(
        format!(
            "nothing can issue a token, so {UNSERVED}: {why}.{}",
            match refused.is_empty() {
                true => String::new(),
                false => format!(" Stored tokens refused — {}.", refused.join("; ")),
            }
        ),
        "add a GitHub App, or a write token ticked for each repo in use, to an identity under \
         Settings → GitHub identities",
        "a `git push` or a pull request from inside a box fails, in every repo, until something \
         here can issue a token",
    )
}

/// What a box holds when nothing scopes it.
const UNSERVED: &str = "boxes hold no GitHub credential of their own";

/// Render [`crate::gitgate::ScopeStatus`] as a health line.
///
/// Presentation only — the states themselves belong to `gitgate`, which is the module that knows
/// what they mean. Deriving them here from its internals would give two callers of the same
/// question two answers that can disagree.
fn scope_line() -> HealthCheck {
    use crate::gitgate::ScopeStatus::*;
    // Every line here says what a box HOLDS, and none of them says what a box can REACH ("cannot
    // push", "boxes write only their own repo"), because what it can reach is not known: the sandbox
    // proxy answers a request carrying no credential as the account
    // (SKEIN-548, open; `gitgate`'s module note has the measurement). Every box is scoped
    // (SKEIN-1643), so a box that is not served holds nothing rather than a fleet-wide credential.
    let unserved = UNSERVED;
    match crate::gitgate::scope_status() {
        NotConfigured => HealthCheck::satisfied(format!(
            "not set up — {unserved}. Add a GitHub App, or a write token ticked for each repo, \
             to an identity under Settings → GitHub identities, to scope them"
        )),
        Unread(unread) => HealthCheck::unsatisfied(
            unread.says,
            unread.fix,
            "each box keeps the GitHub tokens it holds and none is renewed, so one from the GitHub \
             App stops working within the hour, and no identity, token or repo's identity can be \
             changed, until skein can read it",
        ),
        Unusable { why, refused } => nothing_can_issue(&why, &refused),
        Active { app, tokens } => HealthCheck::satisfied(format!(
            "scoped — a box's own token writes only its own repo{}.{}{}{}",
            // A shared token is the exception, and the line is untrue without it (SKEIN-1231).
            match crate::gitgate::write_credentials()
                .iter()
                .filter(|c| c.shared && c.repos.len() > 1 && c.problem().is_none())
                .count()
            {
                0 => String::new(),
                n => format!(
                    ", or every repo its token is shared with ({n} token(s) shared on purpose)"
                ),
            },
            match app.is_empty() {
                true => String::new(),
                false => format!(" App {app}"),
            },
            match tokens {
                0 => String::new(),
                n => format!(" {n} stored repo token(s)"),
            },
            // Unless GitHub lets the token push further than it is stored for, which skein found
            // by asking (`gitgate::reach_beyond`). Said, not refused: those boxes push with it.
            match crate::gitgate::write_credentials()
                .iter()
                .filter(|c| c.problem().is_none())
                .filter_map(|c| c.reach_warning())
                .collect::<Vec<_>>()
            {
                found if found.is_empty() => String::new(),
                found => format!(
                    " But GitHub lets some tokens push further: {}. Narrow each on GitHub, or \
                     tick those repos on it on purpose under Settings → GitHub identities.",
                    found.join("; ")
                ),
            }
        )),
    }
}

/// The git-scope check alone, so `skein doctor` can print the one line without building the whole
/// report — which probes the sandbox and takes seconds.
pub fn health_report_gitgate() -> HealthCheck {
    git_scope_health()
}

/// Whether something at `addr` accepts a connection within `within`. Only an accepted connection
/// counts: a firewall's `REJECT` arrives as a refusal (`icmp-port-unreachable`, its default) or as
/// unreachable (`icmp-host-prohibited`, Oracle Cloud's), and both are the rule missing. Each probe
/// points at something that does listen when the path is open — the host's DNS, github.com's https.
pub fn answers(addr: std::net::SocketAddr, within: std::time::Duration) -> bool {
    std::net::TcpStream::connect_timeout(&addr, within).is_ok()
}

/// The default route's gateway, read from a `/proc/net/route` table: in an Incus container that is
/// the host's end of `incusbr0`.
pub fn default_gateway(route_table: &str) -> Option<std::net::Ipv4Addr> {
    route_table.lines().skip(1).find_map(|line| {
        let field: Vec<&str> = line.split_whitespace().collect();
        if field.get(1) != Some(&"00000000") {
            return None;
        }
        // The kernel writes the address as the native-endian hex of a big-endian word.
        let raw = u32::from_str_radix(field.get(2)?, 16).ok()?;
        Some(std::net::Ipv4Addr::from(u32::from_be(raw)))
    })
}

/// The informational line for an Incus fleet whose host is missing the `incusbr0` accept rules
/// (README.md, "Linux without virtualisation"), or `None` when both halves of what they open
/// answer. `host` is whether the host's end of the bridge answered (its DNS, port 53: the `INPUT`
/// rule), `outside` whether github.com did (forwarded traffic: the two `DOCKER-USER` rules).
///
/// Informational, not a fault: the container cannot read the host's firewall, so this is what the
/// rules let through, read from the side they let it through to. Whether they are kept across a
/// reboot stays the person's choice, so the line names `netfilter-persistent save` and runs nothing.
pub fn bridge_rules_line(host: bool, outside: bool) -> Option<String> {
    let missing = match (host, outside) {
        (true, true) => return None,
        (false, _) => {
            "the host's end of incusbr0 did not answer, so the host's INPUT chain is \
                       likely dropping the container's traffic"
        }
        (true, false) => {
            "github.com did not answer though the host did, so the host is likely \
                          not forwarding the container's traffic (Docker's FORWARD chain drops \
                          what it does not know)"
        }
    };
    Some(format!(
        "{missing}. On the host: `sudo iptables -I INPUT -i incusbr0 -j ACCEPT`, `sudo iptables -I \
         DOCKER-USER -i incusbr0 -j ACCEPT` and `sudo iptables -I DOCKER-USER -o incusbr0 -m \
         conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT` (README.md, \"Linux without \
         virtualisation\"). They last until the host reboots; `sudo netfilter-persistent save` \
         keeps them"
    ))
}

/// [`bridge_rules_line`] for this container: the gateway's DNS and github.com, two seconds each.
pub fn incus_bridge_rules_line() -> Option<String> {
    use std::net::ToSocketAddrs;
    let within = std::time::Duration::from_secs(2);
    let table = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let host = default_gateway(&table)
        .map(|gateway| answers((gateway, 53).into(), within))
        .unwrap_or(false);
    let outside = ("github.com", 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut found| found.find(|a| a.is_ipv4()))
        .map(|addr| answers(addr, within))
        .unwrap_or(false);
    bridge_rules_line(host, outside)
}

/// The one-line warning for a fleet whose sandbox shares the host's kernel, or `None` for a VM.
///
/// bwrap, Landlock and cgroups still wall the boxes from each other in an Incus container, but
/// between the fleet and the host there is only the kernel they share, so the person is told, and
/// told what is stronger.
pub fn shared_kernel_warning(root: &std::path::Path) -> Option<&'static str> {
    crate::place::is_lxc_container(root).then_some(
        "this fleet is a system container sharing the host's kernel, a weaker wall than a VM: a \
         kernel flaw would let a box out onto the host. Run skein on a dedicated VM or machine",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **`skein doctor` says what each box started before, in the page's words, and calls a box less
    /// isolated only when it may be** (SKEIN-1518).
    ///
    /// What would make it fail: the boxes named without their reasons, as this line once did; one
    /// sentence for every reason, which told a box waiting on a new CLI that its isolation was old;
    /// a box under no reason at all reading as current; or the first box speaking for the rest, so
    /// that one on older isolation behind it is not said, and is not the one to restart (SKEIN-2083).
    #[test]
    fn the_isolation_line_says_what_each_box_started_before() {
        let row = |name: &str, cover: &str, stale: &[&str]| crate::board::BoxView {
            cover: cover.into(),
            stale: stale.iter().map(|k| k.to_string()).collect(),
            name: name.into(),
            ..Default::default()
        };
        let line = |rows: &[crate::board::BoxView]| {
            serde_json::to_string(&cover_health(&RestartToApply::of(rows))).unwrap()
        };
        let cli = row("api-main", "older", &["agent-cli"]);
        let said = line(&[
            cli.clone(),
            row("web-main", "older", &["launcher", "store"]),
            row("web-two", "older", &[]),
            row("fresh", "", &[]),
        ]);
        for words in [
            "api-main (started before a new agent CLI version was rolled out)",
            "web-main (started before the last update and before where its repository is kept was changed)",
            "web-two (started before the last update)",
            "Restart, on web-main's page",
            "web-main keeps the isolation it was started with",
        ] {
            assert!(said.contains(words), "no {words:?} in {said}");
        }
        assert!(!said.contains("isolation is the current one"), "{said}");
        assert!(!said.contains("fresh"), "{said}");
        let only = line(std::slice::from_ref(&cli));
        assert!(
            only.contains("api-main runs on as it was started")
                && only.contains("its isolation is the current one"),
            "{only}"
        );
        let older = line(&[row("web-main", "older", &["mounts"]), cli]);
        assert!(
            older.contains("keeps the isolation it was started with"),
            "{older}"
        );
        assert!(!cover_health(&RestartToApply::of(&[row("fresh", "", &[])])).is_fault());
    }
    use crate::health::testkit::*;

    /// **A box outside the signal wall is a fault with its reason, and the workshop box is not**
    /// (SKEIN-1901). What would make it fail: a workshop row read as unscoped, an unscoped row
    /// read as fine, a stopped row (no word) read as anything, an `unrecorded` row read as behind
    /// the wall (SKEIN-1915), or the fix for a missing skein given for a kernel that cannot scope.
    #[test]
    fn an_unscoped_box_is_a_fault_and_the_workshop_box_is_not() {
        let row = |name: &str, signals: &str| crate::board::BoxView {
            name: name.into(),
            signals: signals.into(),
            ..Default::default()
        };
        let wall = signals_of(&[
            row("calm", "scoped"),
            row("stopped", ""),
            row("shop", "workshop"),
        ]);
        assert!(wall.unscoped.is_empty() && wall.unrecorded.is_empty());
        let fine = signals_health(&wall);
        assert_eq!(fine.level, Level::Satisfied);
        assert_eq!(
            fine.detail,
            "every running box is behind the signal wall, except the developer box shop, which is \
             outside it by design"
        );

        let bad = signals_health(&signals_of(&[
            row("bare", "unscoped no-skein"),
            row("shop", "workshop"),
        ]));
        assert_eq!(bad.level, Level::Unsatisfied);
        assert_eq!(
            bad.detail,
            "one box is outside the signal wall, so what runs in it can signal skein and every \
             other box: bare (there was no skein in the fleet's .skein folder when it started)"
        );
        assert!(
            bad.fix
                .contains("stop bare with Stop, in Settings on its page, then open its Agent tab"),
            "{}",
            bad.fix
        );

        let why = "this kernel's Landlock is ABI 5, and scoping signals needs ABI 6 (Linux 6.12)";
        let kernel = signals_health(&signals_of(&[row(
            "old-kernel",
            &format!("unscoped {why}"),
        )]));
        assert!(
            kernel.detail.ends_with(&format!("old-kernel ({why})")),
            "{}",
            kernel.detail
        );
        assert!(
            kernel.fix.contains("Nothing skein can set changes this"),
            "{}",
            kernel.fix
        );

        // SKEIN-1915: a box outside the wall and boxes nobody asked, together. The fault leads and
        // the unknown ones follow it, rather than one hiding the other.
        let both = signals_health(&signals_of(&[
            row("bare", "unscoped no-skein"),
            row("old", "unrecorded"),
            row("older", "unrecorded"),
        ]));
        assert_eq!(both.level, Level::Unsatisfied);
        assert!(
            both.detail.ends_with(
                "bare (there was no skein in the fleet's .skein folder when it started). old, older \
                 are not known to be behind the signal wall: each started before skein recorded \
                 which side of the wall a box is on, and its next start puts it behind it"
            ),
            "{}",
            both.detail
        );
    }

    /// **A running box whose last start did not finish is a fault, with the restart that finishes
    /// it** (SKEIN-1923). What would make it fail: a failed or starting row read as one (each says
    /// its start its own way), a running row whose start stopped before provisioning read as one
    /// (the board never puts that on a running row, so it is not this box's), the fix naming
    /// anything but the whole box's restart, or a box with nothing wrong read as a fault.
    #[test]
    fn a_running_box_whose_last_start_did_not_finish_is_a_fault_with_its_restart() {
        let row = |name: &str, state: &str, step: Option<crate::fleet::StartStep>| {
            crate::board::BoxView {
                name: name.into(),
                state: state.into(),
                failure: step.map(|_| "the kit could not be installed".to_string()),
                start: step.map(|s| s.view(true)),
                ..Default::default()
            }
        };
        use crate::fleet::StartStep::{Clone, Provision};
        let views = [
            row("calm", "working", None),
            row("half", "idle", Some(Provision)),
            row("down", "failed", Some(Provision)),
            row("coming", "starting", Some(Provision)),
            row("early", "idle", Some(Clone)),
        ];
        let unfinished = unfinished_of(&views);
        assert_eq!(
            unfinished
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            ["half"]
        );
        let bad = starts_health(&unfinished);
        assert_eq!(bad.level, Level::Unsatisfied);
        assert_eq!(
            bad.detail,
            format!(
                "one box is running, but its last start did not finish, so it may be missing its \
                 kit and hooks: half (stopped at: {})",
                Provision.doing().to_lowercase()
            )
        );
        assert!(
            bad.fix
                .starts_with("Restart, on half's page, runs its whole start again"),
            "{}",
            bad.fix
        );
        assert!(!bad.if_declined.is_empty());

        let fine = starts_health(&unfinished_of(&views[..1]));
        assert_eq!(fine.level, Level::Satisfied);
    }

    /// The warden line, against a warden rather than by reading the code.
    ///
    /// Both arms matter and they fail differently. A warden that is not there is **information,
    /// not a fault** (SKEIN-1184, `docs/decisions/warden-audits-and-observes.md`): the person is shown the
    /// command instead, so nothing is blocked, and the line says what a warden would add without
    /// telling anybody to compile one. A warden that IS there is described by what it does, and
    /// never by `sbx` acts it does not do (SKEIN-1515).
    ///
    /// **The concrete change that makes it fail:** a `HealthCheck::unsatisfied` arm for a warden
    /// that is not there fails `a missing warden
    /// is not a fault`; `cargo build --release --workspace` advice in it fails `nobody is sent to a
    /// compiler`.
    #[test]
    fn a_warden_that_is_not_answering_is_information_that_says_what_one_adds() {
        let _g = crate::testutil::env_lock();

        // A port that refuses: port 1, which nothing in a test binds and no `bind(0)` is handed.
        // A number bound and dropped was back in the ephemeral range at once, where a sibling's
        // server could take it and answer as a warden would (SKEIN-795, SKEIN-1963).
        let dead = "127.0.0.1:1";
        std::env::set_var("SKEIN_WARDEN", dead);
        let missing = warden_health(crate::warden_client::sighting());
        assert!(
            !missing.is_fault(),
            "a missing warden is not a fault — without one skein shows the person the command, \
             which is a supported route and not a broken one: {missing:?}"
        );
        // Not a fault, so no fix: `every_fault_says_what_would_fix_it` holds the other half.
        assert!(
            missing.fix.is_empty(),
            "information with a fix attached: {missing:?}"
        );
        // What it adds, and what happens without it — the two halves of the sentence a first run
        // reads on its checklist.
        for needed in ["skein-warden", "shows you the command"] {
            assert!(
                missing.detail.contains(needed),
                "the line does not say {needed:?}: {:?}",
                missing.detail
            );
        }
        for absent in ["cargo build", "--workspace"] {
            assert!(
                !missing.detail.contains(absent),
                "nobody is sent to a compiler over an optional piece: {:?}",
                missing.detail
            );
        }
        // Where it looked, because somebody who IS running a warden needs the address to see why
        // this one cannot reach it.
        assert!(
            missing.detail.contains(&format!("at {dead} ")),
            "the line does not say where it looked: {:?}",
            missing.detail
        );

        // And one that answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _ = ready_tx.send(());
            for mut stream in listener.incoming().flatten() {
                use std::io::{Read, Write};
                let mut raw = [0u8; 4096];
                let _ = stream.read(&mut raw);
                let body = r#"{"sandboxes":["skein-fleet"]}"#;
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        // Confirmed accepting before the probe starts (SKEIN-1024): `sighting()`'s own budget
        // (`GLANCE`, 2s) is tighter than the injection probe's, so a brand-new thread racing it for
        // a first scheduler slot is, if anything, more exposed to the same guess about load.
        wait_until_accepting(ready_rx);
        std::env::set_var("SKEIN_WARDEN", format!("127.0.0.1:{port}"));
        let answering = warden_health(crate::warden_client::sighting());
        std::env::remove_var("SKEIN_WARDEN");

        assert!(
            !answering.is_fault(),
            "a warden that answered was still reported broken: {answering:?}"
        );
        assert!(
            answering.fix.is_empty(),
            "a satisfied check carries a fix for a problem it does not have: {:?}",
            answering.fix
        );
        // What it does, and no act it does not (SKEIN-1515).
        assert!(
            answering.detail.contains("keeps the SSH tunnels")
                && answering.detail.contains("1 sandbox(es) in view"),
            "the report does not say what the warden does: {:?}",
            answering.detail
        );
        for gone in ["create", "destroy"] {
            assert!(
                !answering.detail.contains(gone),
                "the report says the warden does something it does not do: {:?}",
                answering.detail
            );
        }
    }

    /// Something answering on the warden's port is not the same fault as nothing being there.
    ///
    /// Telling a person watching a warden they just started log to their terminal to go and build one
    /// wastes their afternoon (`cargo build --release --workspace` on every unsatisfied arm). The two
    /// failures send a reader to opposite places — a compiler, or the
    /// question of what is actually on that port — and the advice has to know which it is looking at.
    #[test]
    fn a_warden_that_answers_and_refuses_is_not_told_to_go_and_build_one() {
        let _g = crate::testutil::env_lock();

        // Something on the port that is not a warden: answers, refuses, says nothing useful. That is
        // exactly the shape a wrong port produces, which is now a thing somebody can arrange by
        // setting `$SKEIN_WARDEN_PORT` without `$SKEIN_WARDEN`.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _ = ready_tx.send(());
            for mut stream in listener.incoming().flatten() {
                use std::io::{Read, Write};
                let mut raw = [0u8; 2048];
                let _ = stream.read(&mut raw);
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        // Confirmed accepting before the probe starts -- see SKEIN-1024, noted at the sibling test
        // above.
        wait_until_accepting(ready_rx);
        std::env::set_var("SKEIN_WARDEN", format!("127.0.0.1:{port}"));
        let refused = warden_health(crate::warden_client::sighting());
        std::env::remove_var("SKEIN_WARDEN");

        assert!(
            refused.is_fault(),
            "a warden that would not answer read as fine"
        );
        for absent in ["cargo build", "--workspace"] {
            assert!(
                !refused.fix.contains(absent),
                "the advice tells somebody to build a warden that is plainly running: {:?}",
                refused.fix
            );
        }
        // And it names where it looked, because a wrong port is the likeliest cause and the reader
        // cannot check a number nothing printed.
        assert!(
            refused.fix.contains(&port.to_string()),
            "the advice does not say which address was asked: {:?}",
            refused.fix
        );
        // Both variables, because setting one without the other is how somebody gets here.
        for named in ["$SKEIN_WARDEN", "$SKEIN_WARDEN_PORT"] {
            assert!(
                refused.fix.contains(named),
                "the advice does not name {named}, and the two ends have to agree: {:?}",
                refused.fix
            );
        }
    }

    /// Setting the WARDEN's variable on a CLIENT is said, whichever way the check goes.
    ///
    /// The mistake is invisible from where somebody makes it: `$SKEIN_WARDEN_PORT` on a `skein`
    /// command looks like it moves where skein asks, and moves nothing — skein keeps asking the
    /// default, where something else may well answer. The failure that follows is a refusal from a
    /// stranger, which reads as the warden being broken rather than as being asked the wrong place.
    ///
    /// Said on the satisfied arm too, deliberately. Something answering does not mean it is the
    /// warden the person just started, and "it works" is the reading this has to prevent.
    #[test]
    fn the_wardens_own_variable_set_on_a_client_is_pointed_out() {
        let _g = crate::testutil::env_lock();
        std::env::remove_var("SKEIN_WARDEN");
        std::env::set_var("SKEIN_WARDEN_PORT", "7880");

        // The address it offers is the one this process would have used, not a fixed string: the
        // warden is on the host and skein is not, so that is `host.docker.internal` and a note
        // offering `127.0.0.1` would name the sandbox somebody is already inside.
        //
        // `None` rather than `crate::warden_client::sighting()`, which would ASK — and with
        // `$SKEIN_WARDEN` deliberately unset here, ask `host.docker.internal:7879`: whatever warden
        // the machine running the suite can reach, which `warden_client` refuses in a test process
        // now (SKEIN-762). It cannot be pinned away either, because an unset `$SKEIN_WARDEN` is the
        // condition `misdirected` fires on and the subject of the assertions below. `None` is
        // exactly what a warden that could not be asked gives back, so this is the same arm — and
        // now the same arm on every machine, rather than one that depends on whether whoever ran
        // the tests happens to have a warden up (SKEIN-690's shape, in the check about wardens).
        let said = warden_health(None);
        for needed in [
            "SKEIN_WARDEN_PORT",
            "SKEIN_WARDEN=host.docker.internal:7880",
            "7879",
        ] {
            assert!(
                said.detail.contains(needed),
                "the note does not mention {needed}: {:?}",
                said.detail
            );
        }

        // Both set is somebody who meant it, and the note goes away — otherwise it becomes noise on
        // every run of a fleet that has deliberately moved its warden.
        std::env::set_var("SKEIN_WARDEN", "127.0.0.1:7880");
        let quiet = warden_health(crate::warden_client::sighting());
        assert!(
            !quiet.detail.contains("is the WARDEN's variable"),
            "the note fires at somebody who set both: {:?}",
            quiet.detail
        );

        std::env::remove_var("SKEIN_WARDEN_PORT");
        std::env::remove_var("SKEIN_WARDEN");
    }

    /// **The scope line names a repo's write token by its one name and its one home** (SKEIN-1319):
    /// "write token" (SKEIN-1269), and the cockpit's GitHub identities page, where a token is ticked
    /// for its repos (SKEIN-1733).
    ///
    /// What would make it fail: either arm saying "per-repo token" or naming a repository card, in the detail of a fresh fleet or the fix of one where an App was
    /// tried and cannot work.
    /// **Two repositories waiting for an identity read as two sentences, and the place to choose
    /// is said once** (SKEIN-1642). One question is `identity_questions`' own, the other the note
    /// `choose_identity_with` keeps at add, in its words.
    ///
    /// What would make it fail: the questions joined bare again (no full stop between them, nor at
    /// the end), or the note's own "Choose one in the Identity column beside it, under Settings → GitHub
    /// identities" kept beside the fix that says it; an unanswered question reported as a fault, one
    /// answered "No identity" still asked, or an identity that is gone not a fault (SKEIN-2031).
    #[test]
    fn two_identity_questions_are_two_sentences_and_the_place_is_said_once() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        let note = "Personal and Work can each reach o/other, so skein did not choose which of \
                    them acts for it. Choose one in the Identity column beside it, under Settings → GitHub \
                    identities";
        crate::repos::save_repos(&[
            crate::repos::Repo {
                id: "acme".into(),
                source: "https://github.com/o/acme.git".into(),
                identity_candidates: vec!["me".into(), "work".into()],
                ..Default::default()
            },
            crate::repos::Repo {
                id: "other".into(),
                source: "https://github.com/o/other.git".into(),
                identity_candidates: vec!["me".into(), "work".into()],
                identity_note: note.into(),
                ..Default::default()
            },
        ])
        .unwrap();

        let row = git_scope_health();
        assert_eq!(row.level, Level::Unknown, "a question is a fault: {row:?}");
        assert_eq!(
            row.detail,
            "acme can be reached by more than one of your GitHub identities (me, work); choose \
             which acts for it. Personal and Work can each reach o/other, so skein did not choose \
             which of them acts for it."
        );
        let said = format!("{} {}", row.detail, row.fix);
        assert_eq!(
            said.matches("Identity column beside").count(),
            1,
            "the place to choose is said more than once: {said}"
        );
        assert!(row.fix.starts_with(
            "under Settings → GitHub identities, choose one in the Identity column beside each"
        ));
        assert!(row.fix.contains("or No identity"), "{}", row.fix);

        // One set to no identity is not asked about, and with none left to ask the line is the
        // scope's own. One whose identity is gone is a fault, over any question.
        crate::gitgate::set_repo_identity("acme", "").unwrap();
        let row = git_scope_health();
        assert!(!row.detail.contains("acme"), "{row:?}");
        crate::gitgate::set_repo_identity("other", "").unwrap();
        let row = git_scope_health();
        assert_eq!(row.level, Level::Satisfied, "{row:?}");
        crate::repos::update_repos(|repos| {
            repos[0].identity = Some("left".into());
            repos[1].no_identity = false;
            Ok(())
        })
        .unwrap();
        let row = git_scope_health();
        assert_eq!(row.level, Level::Unsatisfied, "{row:?}");
        assert!(
            row.detail.contains("\"left\", which skein no longer has"),
            "{row:?}"
        );

        // A question that is only the instruction is kept rather than emptied.
        assert_eq!(
            question_sentence(
                "Choose one in the Identity column beside it, under Settings → GitHub identities"
            ),
            "Choose one in the Identity column beside it, under Settings → GitHub identities."
        );
    }

    /// **The App's missing key is a health row that clears itself once the key is there**
    /// (SKEIN-1827). `app_credentials` says to set the App up again with its key; the health poll
    /// asks `scope_status` on every tick, which reads the key's path afresh, so the Inbox row goes
    /// on the next tick after the setup writes it, with nobody asking.
    ///
    /// What would make this fail: `scope_status` remembering an answer between polls, or not
    /// reading the key (the first assertion reads satisfied, or the second still unsatisfied).
    #[test]
    fn the_apps_missing_key_clears_from_health_once_it_is_there() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        let key = home.join("app.pem");
        let mut config = crate::config::load_config();
        config.github_app_id = "12345".into();
        config.github_app_key = key.to_string_lossy().into_owned();
        crate::config::save_config(&config).unwrap();
        let missing = git_scope_health();
        std::fs::write(&key, "skein-test-key").unwrap();
        let placed = git_scope_health();
        assert_eq!(missing.level, Level::Unsatisfied, "{}", missing.detail);
        assert_ne!(placed.level, Level::Unsatisfied, "{}", placed.detail);
    }

    #[test]
    fn the_scope_line_names_the_write_token_and_where_it_goes() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);

        let mut config = crate::config::load_config();
        let fresh = git_scope_health();
        config.github_app_id = "12345".into();
        crate::config::save_config(&config).unwrap();
        let broken = git_scope_health();
        assert_eq!(broken.level, Level::Unsatisfied, "{}", broken.detail);

        for words in [&fresh.detail, &broken.fix] {
            assert!(!words.contains("per-repo token"), "the old name: {words}");
            assert!(
                words.contains("write token ticked for each repo")
                    && words.contains("Settings → GitHub identities")
                    && !words.contains("card"),
                "no write token, or nowhere to put one: {words}"
            );
        }
    }

    /// **An Incus fleet whose host lacks the incusbr0 accept rules is told the rules, and that
    /// `netfilter-persistent save` keeps them; one whose traffic gets through is told nothing.**
    /// The route table read as the kernel writes it, a listener read as answering and a refusal
    /// (what a firewall's default `REJECT` sends) as not, and the line for each outcome.
    ///
    /// What would make it fail: a refusal read as an answer, so a host rejecting the container's
    /// traffic is said to let it through; the gateway mis-read from the table; a line when both
    /// answer; or a line that names no command to run, or not the one that keeps them.
    #[test]
    fn an_incus_fleet_missing_its_bridge_rules_is_told_them_and_how_to_keep_them() {
        let table = "Iface\tDestination\tGateway \tFlags\n\
                     eth0\t0072730A\t00000000\t0001\n\
                     eth0\t00000000\t0172730A\t0003\n";
        assert_eq!(
            default_gateway(table),
            Some(std::net::Ipv4Addr::new(10, 115, 114, 1))
        );
        assert_eq!(default_gateway("Iface\tDestination\tGateway\n"), None);

        let within = std::time::Duration::from_millis(300);
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(answers(open.local_addr().unwrap(), within), "a listener");
        let closed = {
            let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            gone.local_addr().unwrap()
        };
        assert!(
            !answers(closed, within),
            "a refusal is a firewall's REJECT, not an answer"
        );

        assert_eq!(bridge_rules_line(true, true), None);
        for (host, outside) in [(false, false), (false, true), (true, false)] {
            let line = bridge_rules_line(host, outside).expect("a line for missing rules");
            assert!(
                line.contains("iptables -I INPUT -i incusbr0 -j ACCEPT")
                    && line.contains("iptables -I DOCKER-USER -i incusbr0 -j ACCEPT")
                    && line.contains("netfilter-persistent save"),
                "the line does not name the rules and what keeps them: {line}"
            );
        }
        assert!(bridge_rules_line(true, false)
            .unwrap()
            .contains("forwarding"));
        assert!(bridge_rules_line(false, false)
            .unwrap()
            .contains("INPUT chain"));
    }

    /// **A fleet in an Incus container is told it shares the host's kernel; a VM is told nothing.**
    /// What would make it fail: either fact no longer read (the systemd file or LXC's own `/dev`
    /// directory), another container manager's name read as LXC, or a plain VM root warned about.
    #[test]
    fn an_incus_fleet_is_warned_that_it_shares_the_kernel_and_a_vm_is_not() {
        let root = |files: &[(&str, &str)], dirs: &[&str]| {
            let dir = crate::testutil::tempdir();
            for (path, body) in files {
                let at = dir.join(path);
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(at, body).unwrap();
            }
            for path in dirs {
                std::fs::create_dir_all(dir.join(path)).unwrap();
            }
            dir
        };
        let vm = root(&[("proc/meminfo", "MemTotal: 1 kB\n")], &["dev", "run"]);
        assert_eq!(shared_kernel_warning(&vm), None);
        let docker = root(&[("run/systemd/container", "docker\n")], &[]);
        assert_eq!(shared_kernel_warning(&docker), None);

        let incus = root(&[("run/systemd/container", "lxc\n")], &[]);
        let no_systemd = root(&[], &["dev/.lxc"]);
        for fleet in [&incus, &no_systemd] {
            let said = shared_kernel_warning(fleet).expect("an LXC container warned");
            assert!(
                said.contains("shares") || said.contains("sharing"),
                "{said}"
            );
            assert!(said.contains("dedicated VM or machine"), "{said}");
        }
    }

    /// **Identities skein cannot read are a fault naming the file and what to do**, in the line the
    /// health report and `skein doctor` both print: not "not set up", and no repo's identity gone.
    ///
    /// What fails it: `scope_status` without its `Unread` answer.
    #[test]
    fn identities_that_cannot_be_read_are_a_fault_naming_the_file() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "acme".into(),
            source: "https://github.com/o/acme.git".into(),
            identity: Some("work".into()),
            ..Default::default()
        }])
        .unwrap();
        let file = crate::state::home::identities(&home);
        std::fs::write(&file, b"{\"identities\": [").unwrap();
        let row = health_report_gitgate();
        assert_eq!(row.level, Level::Unsatisfied, "{row:?}");
        assert!(row.detail.contains(&file.display().to_string()), "{row:?}");
        assert!(
            row.fix.contains("readable by the user skein runs as"),
            "{row:?}"
        );
        assert!(!row.detail.contains("no longer has"), "{row:?}");
    }
}
