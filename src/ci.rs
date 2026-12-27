//! Whether CI on each repository's default branch is red, and the one Inbox row that says so
//! (SKEIN-1554).
//!
//! The owner keeps pushing straight to `master`, and a red `master` is fixed before anything else
//! (TARGET.md §7a, answer 3, 2026-11-24). This is the alert half of that: skein asks GitHub what the
//! checks on each registered repository's default branch say, and a failing commit becomes one row
//! in the queue (`queue::who_needs_you`), naming the jobs that failed and the commit. A later commit
//! whose checks pass clears it.
//!
//! # A reading, and what is kept of it
//!
//! A pass reads one commit per repository — the head of its default branch — and calls it one of
//! four things ([`Reading`]). What is kept on disk ([`Watch`]) is not the reading but what it
//! changed:
//!
//! - **red** puts that commit in `failing`, replacing an older failing commit. The same commit
//!   read red twice is the same record, so it is still one row, and the log says it once.
//! - **green** clears `failing`.
//! - **pending** — checks still running, or none at all — changes nothing. A commit pushed on top of
//!   a red one is not green until its checks say so, and a repository with no CI never has a run
//!   that fails, so it never shows anything.
//! - **unreadable** is its own state, never red or green: `failing` is left as it was, and the
//!   reason is kept for the repository's page ([`not_watched`]). The server's log says it once,
//!   when it starts.
//!
//! # Which of them is an Inbox row, and why
//!
//! **A red commit is a row** ([`alerts`]): it is something to fix, and the owner fixes a red default
//! branch before anything else.
//!
//! **CI skein cannot read is not a row** (SKEIN-1920, the owner, 2026-12-15: "take CI-unreadable
//! repos out of the inbox"). Reading CI is optional for a repository — this alert is the only thing
//! that uses it — so a repository skein cannot read has nothing wrong with it that anyone was
//! waiting on. On the live fleet it was 9 rows of 10 repositories, none of them asking for anything.
//! Instead each repository's page says, quietly, that its CI is not watched and why
//! ([`not_watched`], served on `GET /api/repos` as `ci`); for a token that may not read check runs
//! (GitHub's 403), how to grant **Checks: read** if the alert is wanted. `skein doctor` adds one line
//! counting them ([`not_watched_line`]). A credential GitHub refuses outright (401) is not this
//! module's to report at all: the health report's GitHub line names each refused credential once,
//! however many repositories read with it (`health::credential_refusal_line`, SKEIN-1277).
//!
//! A repository with no GitHub remote is not asked about at all.
//!
//! # As the person, on the clock that already asks GitHub
//!
//! Each repository is asked with the credential [`crate::gitgate::credential_for_repo`] chooses for
//! a read — the one resolver every host-side GitHub call uses
//! (`docs/decisions/one-identity.md`). A stored write token is expected to carry **Checks: read**
//! already (`docs/operating.md`, "What a write token needs").
//!
//! [`watch_pass`] has no timer of its own: the server runs it on the twenty-minute tick that already
//! asks GitHub about every stored token (`src/bin/skein-server/main.rs`), so a red commit is seen
//! within twenty minutes of its checks finishing.
//!
//! Commit statuses (the older `/statuses` API) are not read: check runs are what GitHub Actions and
//! the GitHub Apps that run CI report through.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// How often [`watch_pass`] runs, in the words a row uses. The server's tick is where the number
/// lives; this is what the page says about it.
const ASKED_EVERY: &str = "every 20 minutes";

/// What one commit's check runs say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// At least one check run failed. `jobs` are their names, in GitHub's order, each once.
    Red {
        sha: String,
        jobs: Vec<String>,
        url: String,
    },
    /// Every check run finished and none failed.
    Green { sha: String },
    /// Checks still running, or none at all.
    Pending,
    /// GitHub could not be asked, or did not answer with check runs. The reason, as said.
    Unreadable(String),
}

/// A conclusion that makes a commit red. `cancelled` is not one: a run cancelled because a newer
/// push superseded it says nothing about the commit, and a run that asks for an action waits on a
/// person rather than having failed.
fn failed(conclusion: &str) -> bool {
    matches!(conclusion, "failure" | "timed_out" | "startup_failure")
}

/// One commit's reading, from GitHub's `GET /repos/{o}/{r}/commits/{ref}/check-runs` answer.
///
/// Red as soon as one run has failed, even while others still run: a failure is not undone by a
/// sibling finishing.
pub fn classify(answer: &serde_json::Value) -> Reading {
    let Some(runs) = answer.get("check_runs").and_then(|r| r.as_array()) else {
        return Reading::Unreadable("GitHub answered without a list of check runs".into());
    };
    let str_of = |run: &serde_json::Value, key: &str| {
        run.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let Some(sha) = runs
        .iter()
        .map(|r| str_of(r, "head_sha"))
        .find(|s| !s.is_empty())
    else {
        return Reading::Pending;
    };
    let mut jobs: Vec<String> = Vec::new();
    let mut url = String::new();
    for run in runs.iter().filter(|r| failed(&str_of(r, "conclusion"))) {
        let name = str_of(run, "name");
        if url.is_empty() {
            url = str_of(run, "html_url");
        }
        if !name.is_empty() && !jobs.contains(&name) {
            jobs.push(name);
        }
    }
    if !jobs.is_empty() {
        return Reading::Red { sha, jobs, url };
    }
    match runs.iter().all(|r| str_of(r, "status") == "completed") {
        true => Reading::Green { sha },
        false => Reading::Pending,
    }
}

/// The commit a red row is about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failing {
    pub sha: String,
    pub jobs: Vec<String>,
    /// The first failing run's page on GitHub, when it said one.
    #[serde(default)]
    pub url: String,
    /// When skein first read this commit red, RFC 3339: the row's age.
    pub since: String,
}

/// What skein knows of one repository's CI, by `owner/name`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    /// The registered repo's id, for the row's repo.
    pub repo: String,
    /// The default branch, as GitHub last said it. Empty until it has.
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub failing: Option<Failing>,
    /// Why the last pass could not read it; empty when it could.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unreadable: String,
    /// Which credential the last pass read it with, in [`credential_words`]' words; empty when
    /// skein held none that reaches it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub read_with: String,
}

/// Where the credential a repository is read with lives, as a sentence about it says it: the one
/// place a person would go to change what it may read.
fn credential_words(source: crate::gitgate::GhToken) -> &'static str {
    use crate::gitgate::GhToken::*;
    match source {
        WritePat => "its own token under Settings → GitHub identities",
        ReadToken => "the read-only token under Settings → GitHub identities",
        Environment => "$GH_TOKEN",
        GhCli => "the fleet sandbox's `gh` login",
        None => "",
    }
}

type Watches = BTreeMap<String, Watch>;

/// Beside skein's other state. Losing it costs one red commit said again at the next pass.
fn watch_path() -> PathBuf {
    crate::state::home::ci(&crate::config::skein_home())
}

fn watches() -> Watches {
    std::fs::read_to_string(watch_path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Every registered repository with a GitHub remote, as `(repo id, owner/name)`, each slug once, or
/// why the repo list cannot be read.
fn watched() -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for repo in crate::repos::load_repos()? {
        if let Some(slug) = crate::gitgate::repo_slug(&repo) {
            if !out.iter().any(|(_, s)| s.eq_ignore_ascii_case(&slug)) {
                out.push((repo.id, slug));
            }
        }
    }
    Ok(out)
}

/// Which credential `slug` is read with, in [`credential_words`]' words.
fn read_with(slug: &str) -> String {
    let (source, _) = crate::gitgate::credential_for_repo(slug, crate::gitgate::Need::Read);
    credential_words(source).to_string()
}

/// Ask GitHub about `slug`'s default branch: its name, and what its head commit's checks say.
fn read(slug: &str) -> (String, Reading) {
    let (_, token) = crate::gitgate::credential_for_repo(slug, crate::gitgate::Need::Read);
    let Some(token) = token else {
        return (
            String::new(),
            Reading::Unreadable("skein holds no GitHub credential that reaches it".into()),
        );
    };
    let repo = match crate::github::get_json(&crate::github::repo_path(slug), &token) {
        Ok(repo) => repo,
        Err(why) => return (String::new(), Reading::Unreadable(why)),
    };
    let Some(branch) = repo
        .get("default_branch")
        .and_then(|b| b.as_str())
        .filter(|b| !b.is_empty())
        .map(str::to_string)
    else {
        return (
            String::new(),
            Reading::Unreadable("GitHub did not say which branch is its default".into()),
        );
    };
    let path = format!(
        "{}/commits/{}/check-runs?per_page=100",
        crate::github::repo_path(slug),
        crate::github::path_segments(&branch)
    );
    match crate::github::get_json(&path, &token) {
        Ok(answer) => (branch, classify(&answer)),
        Err(why) => (branch, Reading::Unreadable(why)),
    }
}

/// The first seven characters of a commit, as a person reads it.
fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// `a`, `a and b`, `a, b and c`; past five, the first five and how many more.
fn and_list(jobs: &[String]) -> String {
    let (shown, more) = match jobs.len() > 5 {
        true => (&jobs[..5], jobs.len() - 5),
        false => (jobs, 0),
    };
    let mut parts: Vec<String> = shown.to_vec();
    if more > 0 {
        parts.push(format!("{more} more"));
    }
    match parts.len() {
        0 => String::new(),
        1 => parts.remove(0),
        n => format!("{} and {}", parts[..n - 1].join(", "), parts[n - 1]),
    }
}

/// What a red commit says: the jobs, the branch and the commit.
pub fn red_headline(branch: &str, failing: &Failing) -> String {
    format!(
        "{} failed on {} at {}",
        and_list(&failing.jobs),
        if branch.is_empty() {
            "the default branch"
        } else {
            branch
        },
        short(&failing.sha)
    )
}

/// Fold one reading into what is kept, and say what changed — `None` when nothing did.
fn apply(
    watch: &mut Watch,
    slug: &str,
    branch: String,
    reading: Reading,
    now: &str,
) -> Option<String> {
    if !branch.is_empty() {
        watch.branch = branch;
    }
    if let Reading::Unreadable(why) = reading {
        let said = watch.unreadable.is_empty();
        watch.unreadable = why;
        return said.then(|| format!("cannot read CI for {slug}: {}", watch.unreadable));
    }
    watch.unreadable.clear();
    match reading {
        Reading::Red { sha, jobs, url } => {
            if watch.failing.as_ref().is_some_and(|f| f.sha == sha) {
                return None;
            }
            let failing = Failing {
                sha,
                jobs,
                url,
                since: now.to_string(),
            };
            let said = format!("CI on {slug}: {}", red_headline(&watch.branch, &failing));
            watch.failing = Some(failing);
            Some(said)
        }
        Reading::Green { sha } => watch.failing.take().map(|_| {
            format!(
                "CI on {slug} {} passes again at {}",
                watch.branch,
                short(&sha)
            )
        }),
        Reading::Pending | Reading::Unreadable(_) => None,
    }
}

/// One pass: every GitHub repository's default branch read, what changed kept, and a sentence for
/// the server's log per change. A repository no longer registered is forgotten, and none is while the
/// repo list cannot be read: that pass does nothing, and is an error.
pub fn watch_pass() -> Result<Vec<String>, String> {
    let readings: Vec<(String, String, String, Reading, String)> = watched()?
        .into_iter()
        .map(|(repo, slug)| {
            let (branch, reading) = read(&slug);
            let with = read_with(&slug);
            (repo, slug, branch, reading, with)
        })
        .collect();
    let now = chrono::Utc::now().to_rfc3339();
    let said = crate::state::locks::update_json_lossy(&watch_path(), |kept: &mut Watches| {
        // A repo renamed on GitHub keeps what was known of it.
        for (repo, slug, ..) in &readings {
            let was = kept.iter().find(|(_, w)| w.repo == *repo);
            if let Some(was) = was.map(|(s, _)| s.clone()).filter(|s| s != slug) {
                if let Some(watch) = kept.remove(&was).filter(|_| !kept.contains_key(slug)) {
                    kept.insert(slug.clone(), watch);
                }
            }
        }
        kept.retain(|slug, _| readings.iter().any(|(_, s, ..)| s == slug));
        let mut said = Vec::new();
        for (repo, slug, branch, reading, with) in readings.iter().cloned() {
            let watch = kept.entry(slug.clone()).or_default();
            watch.repo = repo;
            watch.read_with = with;
            said.extend(apply(watch, &slug, branch, reading, &now));
        }
        Ok(said)
    });
    said.map_err(|why| format!("could not keep what CI said: {why}"))
}

/// What the Inbox is told about one repository's CI: a red commit. `queue::ci_rows` makes each a
/// row. CI skein cannot read is never one ([`not_watched`] has it instead; the module doc says why).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    /// `owner/name`.
    pub slug: String,
    /// The registered repo's id.
    pub repo: String,
    pub headline: String,
    /// What clears it.
    pub fix: String,
    /// The first failing run's page on GitHub, when GitHub said one.
    pub url: String,
    /// How long ago the commit was first read red.
    pub secs: Option<i64>,
}

/// One alert per repository whose default branch is red — and only that: a repository skein
/// cannot read is no alert, even when a red commit was kept from before it became unreadable, which
/// stays one. Reads `ci.json` only; no network.
pub fn alerts() -> Vec<Alert> {
    let mut alerts = Vec::new();
    for (slug, watch) in watches() {
        if let Some(failing) = &watch.failing {
            let branch = match watch.branch.as_str() {
                "" => "its default branch",
                b => b,
            };
            alerts.push(Alert {
                slug: slug.clone(),
                repo: watch.repo.clone(),
                headline: red_headline(&watch.branch, failing),
                fix: format!("A later commit on {branch} whose checks pass."),
                url: failing.url.clone(),
                secs: chrono::DateTime::parse_from_rfc3339(&failing.since)
                    .ok()
                    .map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds()),
            });
        }
    }
    alerts
}

/// Why one repository's CI is not watched, for its page (SKEIN-1920).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct NotWatched {
    /// The status GitHub answered with — 401, 403 — or 0 when it did not answer with one.
    pub status: u16,
    /// That it is not watched, and why.
    pub says: String,
    /// For a token that may not read check runs (403) only: how to let it, for someone who wants
    /// the alert. Empty otherwise.
    pub grant: String,
}

/// What one unreadable [`Watch`] says on its repository's page; `None` for one skein can read.
fn not_watched_of(watch: &Watch) -> Option<NotWatched> {
    if watch.unreadable.is_empty() {
        return None;
    }
    let why = watch.unreadable.trim_end_matches('.');
    let with = match watch.read_with.as_str() {
        "" => "the credential skein reads it with",
        w => w,
    };
    let branch = match watch.branch.as_str() {
        "" => "its default branch",
        b => b,
    };
    let status = crate::github::answered_status(why).unwrap_or(0);
    let (says, grant) = match status {
        401 => (
            format!(
                "Not watched: GitHub refuses {with} ({why}). skein's github reach check names \
                 that credential once, with how to replace it; this repository is read again \
                 {ASKED_EVERY}."
            ),
            String::new(),
        ),
        403 => (
            format!(
                "Not watched: {with} may not read check runs here ({why}). Nothing else needs \
                 it; it only means skein cannot tell you when {branch} goes red."
            ),
            format!(
                "If you want that alert, give that token Checks: read on GitHub: Settings → Developer \
                 settings → Personal access tokens → Fine-grained tokens, edit the token, and \
                 under Repository permissions set Checks to Read-only. skein reads it again \
                 {ASKED_EVERY}, and this line goes once it can."
            ),
        ),
        _ => (
            format!("Not watched: skein cannot read its CI ({why}). It asks again {ASKED_EVERY}."),
            String::new(),
        ),
    };
    Some(NotWatched {
        status,
        says,
        grant,
    })
}

/// Every repository whose CI skein cannot read, by `owner/name`, with why. Reads `ci.json` only;
/// no network, so `GET /api/repos` can serve it on every read.
pub fn not_watched() -> BTreeMap<String, NotWatched> {
    watches()
        .iter()
        .filter_map(|(slug, w)| not_watched_of(w).map(|n| (slug.clone(), n)))
        .collect()
}

/// `skein doctor`'s one line about it: how many of the repositories skein reads CI for it cannot,
/// by why, and where each one's reason is. `None` when it reads all of them, or has none.
pub fn not_watched_line() -> Option<String> {
    summary(&watches())
}

fn summary(kept: &Watches) -> Option<String> {
    let not: Vec<NotWatched> = kept.values().filter_map(not_watched_of).collect();
    if not.is_empty() {
        return None;
    }
    let count = |s: u16| not.iter().filter(|n| n.status == s).count();
    let (refused, checks) = (count(401), count(403));
    let other = not.len() - refused - checks;
    let parts: Vec<String> = [
        (refused, "GitHub refuses the credential (401)"),
        (checks, "the token may not read checks (403)"),
        (other, "something else"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, why)| format!("{n} because {why}"))
    .collect();
    Some(format!(
        "not watched on {} of {} repositories: {}. Optional — each repository's page says why",
        not.len(),
        kept.len(),
        parts.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::FakeGithub;

    const RED: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
    const GREEN: &str = "f0e1d2c3b4a5968778695a4b3c2d1e0f12345678";

    fn run(name: &str, sha: &str, status: &str, conclusion: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "name": name,
            "head_sha": sha,
            "status": status,
            "conclusion": conclusion,
            "html_url": format!("https://github.com/acme/web/actions/runs/1/job/{name}"),
        })
    }

    fn runs(runs: &[serde_json::Value]) -> String {
        serde_json::json!({ "total_count": runs.len(), "check_runs": runs }).to_string()
    }

    /// A home with `acme/web` registered, a token in `$GH_TOKEN`, and GitHub pinned to `api`.
    fn fleet(
        api: &FakeGithub,
    ) -> (
        crate::testutil::EnvGuard,
        crate::testutil::TempDir,
        crate::testutil::EnvPins,
    ) {
        let lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        let root: &std::path::Path = home.as_ref();
        env.set("SKEIN_HOME", root)
            .set("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(root))
            .set("SKEIN_GITHUB_API", &api.url)
            .set("GH_TOKEN", "skein-test-ci-token")
            .unset("GITHUB_TOKEN");
        crate::repos::save_repos(&[
            crate::repos::Repo {
                id: "web".into(),
                source: "https://github.com/acme/web.git".into(),
                ..Default::default()
            },
            // No GitHub remote: never asked about, never a row.
            crate::repos::Repo {
                id: "notes".into(),
                source: "https://gitlab.example.com/me/notes.git".into(),
                ..Default::default()
            },
        ])
        .unwrap();
        (lock, home, env)
    }

    fn github() -> FakeGithub {
        FakeGithub::start(vec![(
            "/repos/acme/web".into(),
            200,
            r#"{"default_branch":"master"}"#.into(),
            String::new(),
        )])
    }

    const CHECKS: &str = "/repos/acme/web/commits/master/check-runs";

    /// **A red commit is one row naming its jobs and the commit; read red again it is still one;
    /// a passing commit clears it.** The item's whole "done when", against a fake GitHub.
    ///
    /// What fails it: [`apply`] pushing a row per reading rather than keeping the failing commit
    /// (the second pass's count); [`red_headline`] dropping the job names or the short sha (the
    /// headline's words); a green reading not taking `failing` (the cleared assertion); and
    /// [`watched`] asking about a repository with no GitHub remote (the asked-paths assertion).
    #[test]
    fn a_red_commit_is_one_row_naming_its_jobs_and_a_passing_one_clears_it() {
        let _hold = crate::github::HoldClear::new();
        let api = github();
        let (_lock, _home, _env) = fleet(&api);
        api.answer_with(
            CHECKS,
            200,
            &runs(&[
                run("build", RED, "completed", Some("success")),
                run("clippy", RED, "completed", Some("failure")),
                run("ui tests", RED, "completed", Some("timed_out")),
            ]),
        );

        let said = watch_pass().unwrap();
        let red: Vec<Alert> = alerts();
        assert_eq!(red.len(), 1, "one red commit is one row: {red:?}");
        assert_eq!(red[0].slug, "acme/web");
        assert_eq!(red[0].repo, "web");
        assert_eq!(
            red[0].headline, "clippy and ui tests failed on master at a1b2c3d",
            "the row names the failing jobs, the branch and the short sha"
        );
        assert_eq!(
            said.len(),
            1,
            "the log says a new red commit once: {said:?}"
        );

        // The same red commit, read again: still one row, and nothing new said.
        let again = watch_pass().unwrap();
        assert_eq!(
            alerts().len(),
            1,
            "the same red commit seen twice is still one row"
        );
        assert!(
            again.is_empty(),
            "the same red commit was said again: {again:?}"
        );

        api.answer_with(
            CHECKS,
            200,
            &runs(&[
                run("build", GREEN, "completed", Some("success")),
                run("clippy", GREEN, "completed", Some("success")),
            ]),
        );
        let cleared = watch_pass().unwrap();
        assert!(
            alerts().is_empty(),
            "a passing commit leaves a row: {:?}",
            alerts()
        );
        assert_eq!(cleared.len(), 1, "the clearing is said once: {cleared:?}");

        assert!(
            !api.asked().iter().any(|p| p.contains("notes")),
            "a repository with no GitHub remote was asked about: {:?}",
            api.asked()
        );
    }

    /// **A commit whose checks are still running, or which has none, changes nothing**: a red
    /// commit stays red until a later one passes, and a repository with no CI shows nothing.
    ///
    /// What fails it: [`classify`] calling a commit with a run still in progress green (the red row
    /// would be cleared), or calling an empty list anything but pending (an empty repo would show a
    /// row, or the red one would go).
    #[test]
    fn checks_still_running_or_none_at_all_change_nothing() {
        let _hold = crate::github::HoldClear::new();
        let api = github();
        let (_lock, _home, _env) = fleet(&api);

        api.answer_with(CHECKS, 200, &runs(&[]));
        watch_pass().unwrap();
        assert!(alerts().is_empty(), "a repository with no CI shows a row");

        api.answer_with(
            CHECKS,
            200,
            &runs(&[run("test", RED, "completed", Some("failure"))]),
        );
        watch_pass().unwrap();
        api.answer_with(
            CHECKS,
            200,
            &runs(&[
                run("test", GREEN, "in_progress", None),
                run("lint", GREEN, "completed", Some("success")),
            ]),
        );
        watch_pass().unwrap();
        assert_eq!(
            alerts().iter().map(|a| a.slug.as_str()).collect::<Vec<_>>(),
            ["acme/web"],
            "a commit still running cleared the red one"
        );
        api.answer_with(CHECKS, 200, &runs(&[]));
        watch_pass().unwrap();
        assert_eq!(
            alerts().len(),
            1,
            "a commit with no checks yet cleared the red one"
        );
    }

    /// **CI skein cannot read is no Inbox row; a red commit still is one** (SKEIN-1920). Unreadable
    /// is its own state, said once in the log, and the red commit known before it stays a row; it
    /// leaves a line for the repository's page instead.
    ///
    /// What fails it: [`alerts`] making an alert of an unreadable watch again (the alert count, and
    /// the only alert being the red one); [`apply`] treating unreadable as green (the red row goes)
    /// or as red (a second row); [`apply`] logging it every pass (the second pass's log);
    /// [`not_watched`] not listing it, or losing GitHub's reason (the page's line).
    #[test]
    fn ci_that_cannot_be_read_is_no_inbox_row_and_a_red_commit_still_is() {
        let _hold = crate::github::HoldClear::new();
        let api = github();
        let (_lock, _home, _env) = fleet(&api);

        // Unreadable on its own: no row at all.
        api.answer_with(CHECKS, 401, r#"{"message":"Bad credentials"}"#);
        let first = watch_pass().unwrap();
        let second = watch_pass().unwrap();
        assert!(
            alerts().is_empty(),
            "unreadable CI made a row: {:?}",
            alerts()
        );
        assert_eq!(first.len(), 1, "becoming unreadable is logged: {first:?}");
        assert!(second.is_empty(), "unreadable was logged again: {second:?}");

        // Red, then unreadable: the red commit is still the one row.
        api.answer_with(
            CHECKS,
            200,
            &runs(&[run("test", RED, "completed", Some("failure"))]),
        );
        watch_pass().unwrap();
        api.answer_with(
            CHECKS,
            403,
            r#"{"message":"Resource not accessible by personal access token"}"#,
        );
        watch_pass().unwrap();
        let now = alerts();
        assert_eq!(
            now.iter().map(|a| a.headline.as_str()).collect::<Vec<_>>(),
            ["test failed on master at a1b2c3d"],
            "only the red commit is a row: {now:?}"
        );
        let page = not_watched();
        let line = page
            .get("acme/web")
            .expect("the repository's page says nothing");
        assert_eq!(line.status, 403);
        assert!(
            line.says.contains("Resource not accessible") && line.grant.contains("Checks: read"),
            "the page's line loses GitHub's reason or the grant: {line:?}"
        );

        // Readable again and green: the row goes, and so does the page's line.
        api.answer_with(
            CHECKS,
            200,
            &runs(&[run("test", GREEN, "completed", Some("success"))]),
        );
        watch_pass().unwrap();
        assert!(alerts().is_empty(), "{:?}", alerts());
        assert!(not_watched().is_empty(), "{:?}", not_watched());
    }

    /// **A repository's page says, per repository, that its CI is not watched and why; only a
    /// 403 says how to grant Checks: read; and doctor counts them in one line** (SKEIN-1920).
    ///
    /// What fails it: [`not_watched_of`] giving a 401 the Checks: read grant (a permission would
    /// not help a refused credential), or none to a 403; dropping which credential it reads with;
    /// [`summary`] counting the readable repository as not watched, or saying a line when all are
    /// read.
    #[test]
    fn a_repository_page_says_why_its_ci_is_not_watched_and_doctor_counts_them() {
        let watch = |why: &str| Watch {
            repo: "r".into(),
            branch: "main".into(),
            unreadable: why.into(),
            read_with: credential_words(crate::gitgate::GhToken::WritePat).into(),
            ..Default::default()
        };
        let refused = not_watched_of(&watch("GitHub said 401: Bad credentials")).unwrap();
        assert_eq!(refused.status, 401);
        assert!(
            refused.grant.is_empty(),
            "a 401 offered a permission: {refused:?}"
        );
        assert!(
            refused.says.contains("refuses its own token") && refused.says.contains("github reach"),
            "{}",
            refused.says
        );
        let checks = not_watched_of(&watch(
            "GitHub said 403: Resource not accessible by personal access token",
        ))
        .unwrap();
        assert_eq!(checks.status, 403);
        assert!(
            checks.grant.contains("give that token Checks: read")
                && checks
                    .says
                    .contains("its own token under Settings → GitHub identities may not")
                && checks.says.contains("when main goes red"),
            "{checks:?}"
        );
        assert_eq!(not_watched_of(&watch("")), None);

        let mut kept = Watches::new();
        kept.insert("a/one".into(), watch("GitHub said 401: Bad credentials"));
        kept.insert("a/two".into(), watch("GitHub said 401: Bad credentials"));
        kept.insert(
            "a/three".into(),
            watch("GitHub said 403: Resource not accessible by personal access token"),
        );
        kept.insert("a/four".into(), watch(""));
        assert_eq!(
            summary(&kept).as_deref(),
            Some(
                "not watched on 3 of 4 repositories: 2 because GitHub refuses the credential \
                 (401), 1 because the token may not read checks (403). Optional — each \
                 repository's page says why"
            )
        );
        kept.retain(|s, _| s == "a/four");
        assert_eq!(summary(&kept), None, "a line when every repository is read");
    }

    /// A run that was cancelled, skipped or neutral is not a failure; a red commit names each
    /// failing job once.
    ///
    /// What fails it: adding `cancelled` to [`failed`] (the second reading turns red), or dropping
    /// the de-duplication in [`classify`] (`test` listed twice).
    #[test]
    fn cancelled_and_skipped_runs_are_not_failures_and_a_job_is_named_once() {
        let answer = |r: &[serde_json::Value]| serde_json::from_str(&runs(r)).unwrap();
        assert_eq!(
            classify(&answer(&[
                run("test", RED, "completed", Some("failure")),
                run("test", RED, "completed", Some("failure")),
                run("docs", RED, "in_progress", None),
            ])),
            Reading::Red {
                sha: RED.into(),
                jobs: vec!["test".into()],
                url: "https://github.com/acme/web/actions/runs/1/job/test".into(),
            }
        );
        assert_eq!(
            classify(&answer(&[
                run("test", GREEN, "completed", Some("cancelled")),
                run("docs", GREEN, "completed", Some("skipped")),
                run("lint", GREEN, "completed", Some("neutral")),
            ])),
            Reading::Green { sha: GREEN.into() }
        );
        assert!(matches!(
            classify(&serde_json::json!({"message": "Not Found"})),
            Reading::Unreadable(_)
        ));
    }

    #[test]
    fn many_failing_jobs_are_named_up_to_five() {
        let jobs: Vec<String> = (1..=7).map(|i| format!("j{i}")).collect();
        assert_eq!(and_list(&jobs), "j1, j2, j3, j4, j5 and 2 more");
        assert_eq!(and_list(&jobs[..1]), "j1");
        assert_eq!(and_list(&jobs[..3]), "j1, j2 and j3");
    }

    /// **A repo renamed on GitHub keeps the red commit skein knew of**, under its new name.
    ///
    /// What fails it: `watch_pass` forgetting the old name before it looks at whose it was.
    #[test]
    fn a_renamed_repo_keeps_what_its_ci_said() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        let github = crate::testutil::FakeGithub::start(Vec::new());
        env.set("SKEIN_GITHUB_API", &github.url);
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/site.git".into(),
            ..Default::default()
        }])
        .unwrap();
        let red = Watch {
            repo: "web".into(),
            failing: Some(Failing {
                sha: "abc".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let kept = Watches::from([("acme/web".to_string(), red)]);
        std::fs::write(watch_path(), serde_json::to_vec(&kept).unwrap()).unwrap();
        watch_pass().unwrap();
        let now = watches();
        assert_eq!(now.keys().collect::<Vec<_>>(), ["acme/site"]);
        assert_eq!(now["acme/site"].failing.as_ref().unwrap().sha, "abc");
    }

    /// **A repo list that cannot be read clears no red commit** (SKEIN-2174): the row stays, nothing
    /// is asked, and the pass says why.
    ///
    /// What would make it fail: the list read as no repos, whose watches are dropped.
    #[test]
    fn a_repo_list_that_cannot_be_read_keeps_the_red_row() {
        let _hold = crate::github::HoldClear::new();
        let api = github();
        let (_lock, home, _env) = fleet(&api);
        api.answer_with(
            CHECKS,
            200,
            &runs(&[run("clippy", RED, "completed", Some("failure"))]),
        );
        watch_pass().unwrap();
        assert_eq!(alerts().len(), 1);

        std::fs::write(crate::state::home::repos(&home), "[ {").unwrap();
        let why = watch_pass().expect_err("a pass over a list nobody could read");
        assert!(why.contains("cannot read your repo list"), "{why}");
        assert_eq!(alerts().len(), 1, "the red commit's row went away");
    }
}
