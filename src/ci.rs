//! Whether CI on each repository's default branch is red, and the one Inbox row that says so
//! (SKEIN-1554).
//!
//! The owner keeps pushing straight to `master`, and a red `master` is fixed before anything else
//! (TARGET §7a, answer 3, 2026-11-24). This is the alert half of that: skein asks GitHub what the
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
//! - **unreadable** is its own state, never red or green: `failing` is left as it was, and the row
//!   says skein cannot read it. Said once: one row while it lasts, one log line when it starts.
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
}

type Watches = BTreeMap<String, Watch>;

/// Beside skein's other state. Losing it costs one red commit said again at the next pass.
fn watch_path() -> PathBuf {
    crate::config::skein_home().join("ci.json")
}

fn watches() -> Watches {
    std::fs::read_to_string(watch_path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Every registered repository with a GitHub remote, as `(repo id, owner/name)`, each slug once.
fn watched() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for repo in crate::repos::load_repos() {
        if let Some(slug) = crate::gitgate::repo_slug(&repo) {
            if !out.iter().any(|(_, s)| s.eq_ignore_ascii_case(&slug)) {
                out.push((repo.id, slug));
            }
        }
    }
    out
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
/// the server's log per change. A repository no longer registered is forgotten.
pub fn watch_pass() -> Vec<String> {
    let readings: Vec<(String, String, String, Reading)> = watched()
        .into_iter()
        .map(|(repo, slug)| {
            let (branch, reading) = read(&slug);
            (repo, slug, branch, reading)
        })
        .collect();
    let now = chrono::Utc::now().to_rfc3339();
    let said = crate::util::update_json_lossy(&watch_path(), |kept: &mut Watches| {
        kept.retain(|slug, _| readings.iter().any(|(_, s, ..)| s == slug));
        let mut said = Vec::new();
        for (repo, slug, branch, reading) in readings.iter().cloned() {
            let watch = kept.entry(slug.clone()).or_default();
            watch.repo = repo;
            said.extend(apply(watch, &slug, branch, reading, &now));
        }
        Ok(said)
    });
    said.unwrap_or_else(|why| vec![format!("could not keep what CI said: {why}")])
}

/// What the Inbox is told about one repository's CI: a red commit, or CI skein cannot read.
/// `queue::ci_rows` makes each a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    /// `owner/name`.
    pub slug: String,
    /// The registered repo's id.
    pub repo: String,
    /// True for a red commit; false for CI skein cannot read, which is never red or green.
    pub red: bool,
    pub headline: String,
    /// What clears it.
    pub fix: String,
    /// The first failing run's page on GitHub, when GitHub said one. Empty when unreadable.
    pub url: String,
    /// How long ago the commit was first read red; `None` for unreadable.
    pub secs: Option<i64>,
}

/// One alert per repository whose default branch is red, and one per repository whose CI skein
/// cannot read — both, for a repository red before it became unreadable. Reads `ci.json` only; no
/// network.
pub fn alerts() -> Vec<Alert> {
    let mut alerts = Vec::new();
    for (slug, watch) in watches() {
        if !watch.unreadable.is_empty() {
            alerts.push(Alert {
                slug: slug.clone(),
                repo: watch.repo.clone(),
                red: false,
                headline: format!("skein cannot read CI for {slug}: {}", watch.unreadable),
                fix: format!(
                    "skein asks again {ASKED_EVERY}, and says nothing about red or green until it \
                     can read it."
                ),
                url: String::new(),
                secs: None,
            });
        }
        if let Some(failing) = &watch.failing {
            let branch = match watch.branch.as_str() {
                "" => "its default branch",
                b => b,
            };
            alerts.push(Alert {
                slug: slug.clone(),
                repo: watch.repo.clone(),
                red: true,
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
            .set("SKEIN_FLEET_ROOT", root.join("boxes"))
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

        let said = watch_pass();
        let red: Vec<Alert> = alerts();
        assert_eq!(red.len(), 1, "one red commit is one row: {red:?}");
        assert!(red[0].red);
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
        let again = watch_pass();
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
        let cleared = watch_pass();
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
        watch_pass();
        assert!(alerts().is_empty(), "a repository with no CI shows a row");

        api.answer_with(
            CHECKS,
            200,
            &runs(&[run("test", RED, "completed", Some("failure"))]),
        );
        watch_pass();
        api.answer_with(
            CHECKS,
            200,
            &runs(&[
                run("test", GREEN, "in_progress", None),
                run("lint", GREEN, "completed", Some("success")),
            ]),
        );
        watch_pass();
        assert_eq!(
            alerts().iter().map(|a| a.red).collect::<Vec<_>>(),
            [true],
            "a commit still running cleared the red one"
        );
        api.answer_with(CHECKS, 200, &runs(&[]));
        watch_pass();
        assert_eq!(
            alerts().len(),
            1,
            "a commit with no checks yet cleared the red one"
        );
    }

    /// **CI skein cannot read is its own state, said once**: one row saying it cannot read it, not
    /// a red one and not a cleared one, and the red commit it knew of before is still there.
    ///
    /// What fails it: [`apply`] treating unreadable as green (the red row goes), or as red (a second
    /// red row); [`alerts`] not drawing it (no unreadable alert); [`apply`] saying it every pass (the
    /// second pass's log).
    #[test]
    fn ci_that_cannot_be_read_is_its_own_state_and_said_once() {
        let _hold = crate::github::HoldClear::new();
        let api = github();
        let (_lock, _home, _env) = fleet(&api);
        api.answer_with(
            CHECKS,
            200,
            &runs(&[run("test", RED, "completed", Some("failure"))]),
        );
        watch_pass();

        api.answer_with(
            CHECKS,
            403,
            r#"{"message":"Resource not accessible by personal access token"}"#,
        );
        let first = watch_pass();
        let second = watch_pass();
        let now = alerts();
        let red: Vec<bool> = now.iter().map(|a| a.red).collect();
        assert_eq!(
            red,
            [false, true],
            "unreadable, and the red commit kept: {now:?}"
        );
        let unreadable = &now[0];
        assert!(
            unreadable.headline.contains("cannot read CI for acme/web")
                && unreadable.headline.contains("Resource not accessible"),
            "the row says it cannot read it, and GitHub's reason: {}",
            unreadable.headline
        );
        assert_eq!(first.len(), 1, "becoming unreadable is said: {first:?}");
        assert!(second.is_empty(), "unreadable was said again: {second:?}");

        // Readable again and green: both rows go.
        api.answer_with(
            CHECKS,
            200,
            &runs(&[run("test", GREEN, "completed", Some("success"))]),
        );
        watch_pass();
        assert!(alerts().is_empty(), "{:?}", alerts());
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
}
