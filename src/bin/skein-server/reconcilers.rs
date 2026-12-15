//! The reconcilers this server runs on `skein::reconcile`'s registry, and `/api/reconcilers`, which
//! lists each with its last run and result (SKEIN-1516, SKEIN-1523). The loops not on it are still
//! started one by one in `main`, and each is named in [`OUTSIDE`], which the Fleet page lists with
//! why it is not on the registry.

use super::*;
use skein::reconcile::Reconciler;

/// **One login anywhere, everywhere.**
///
/// Claude invalidates sessions often, and every invalidation used to cost one interactive login
/// PER BOX — reported as six or seven a day on a fleet of a dozen. The launcher's rule only lets a
/// box's login heal the fleet's when the fleet "holds no login at all", and an invalidated
/// credential still counted as holding one, so nothing could ever heal anything.
///
/// It also only ran at box session start, which is why this is a reconciler rather than a hook: a
/// login typed inside a running box has to reach the others without restarting them.
///
/// A minute: it is a repair, not a probe. The common case is a single script in the sandbox that
/// reads a dozen small files and writes none. The first pass runs at start.
struct Logins;

impl Reconciler for Logins {
    fn name(&self) -> &'static str {
        "logins"
    }
    fn keeps(&self) -> &'static str {
        "a working agent login in every place that has none"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(60)
    }
    fn first(&self) -> Duration {
        Duration::ZERO
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        // A line only when a credential actually moved, which is a thing somebody may want to know
        // happened without having asked for it.
        let healed = skein::fleet::heal_logins()?;
        Ok(match healed.len() {
            0 => Vec::new(),
            n => vec![format!(
                "a working login reached {n} place(s) that had none"
            )],
        })
    }
}

/// **A box's browser request, answered without the owner** (SKEIN-1341, the owner's decision of
/// 2026-10-29). A request names a browser and a Playwright version; skein fetches it into the
/// fleet's read-only store from Playwright's own download, or refuses it with the reason. A pass
/// waits for the fill it starts, minutes for a browser, and the next pass starts thirty seconds
/// after it ends.
struct Browsers;

impl Reconciler for Browsers {
    fn name(&self) -> &'static str {
        "browsers"
    }
    fn keeps(&self) -> &'static str {
        "each box's browser request fetched or refused"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(30)
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        Ok(skein::fleet::browsers::serve(&skein::place::fleet_sandbox()))
    }
}

/// **A write request a standing pair grant covers, answered without the owner** (SKEIN-1634): the
/// owner said "always for this pair of repos" once, and a box of that repository asking for the
/// same one is granted it, told so, and given its token at once rather than at the next
/// twenty-minute refresh. Thirty seconds, as the browser requests: a box that asked is waiting on
/// it, and a pass with no pairs on record reads one small file.
struct Pairs;

impl Reconciler for Pairs {
    fn name(&self) -> &'static str {
        "pairs"
    }
    fn keeps(&self) -> &'static str {
        "each write request a standing pair grant covers, granted"
    }
    fn every(&self) -> Duration {
        Duration::from_secs(30)
    }
    fn pass(&self) -> Result<Vec<String>, String> {
        let granted = skein::gitgate::answer_by_pairs();
        if !granted.is_empty() {
            skein::queue::forget_decisions();
        }
        let mut said = Vec::new();
        for (box_name, what) in granted {
            said.push(what);
            for problem in skein::gitgate::refresh_tokens(&box_name) {
                said.push(format!("git token for {box_name}: {problem}"));
            }
        }
        Ok(said)
    }
}

/// Start every reconciler on the server's registry.
pub(super) fn start_reconcilers() {
    let registry = skein::reconcile::registry();
    for started in [
        skein::reconcile::start(registry, Logins),
        skein::reconcile::start(registry, Browsers),
        skein::reconcile::start(registry, Pairs),
    ] {
        if let Err(why) = started {
            eprintln!("skein: {why}");
        }
    }
}

/// Every reconciler this server runs, with its last run and result: `skein::reconcile::Status`.
pub(super) async fn api_reconcilers() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "reconcilers": skein::reconcile::registry().view() }))
}

/// One loop the server runs by itself that is not on the registry: what it keeps, why it is kept
/// outside, and the text in `main` that starts it.
#[derive(serde::Serialize)]
pub(super) struct Outside {
    pub name: &'static str,
    pub keeps: &'static str,
    pub why: &'static str,
    /// Text that occurs once in `serve`, where the loop is started: how the test below finds it,
    /// and read by nothing else.
    #[serde(skip)]
    #[cfg_attr(not(test), allow(dead_code))]
    site: &'static str,
}

/// A loop that is a plain tick and one blocking pass, which the registry could run as it is.
const NOT_MOVED: &str = "not moved onto it yet: one pass on a timer, which the registry could run";

/// **Every unattended loop `serve` starts besides the registry's**, for the Fleet page (SKEIN-1523):
/// so that what runs with nobody watching is listed in one place, the registry's with its last run
/// and these with why they have none. Four are kept out for a reason of their own; the rest are
/// [`NOT_MOVED`]. What a person starts (a repo move, a terminal, an upload) is not here: it follows
/// that person's request and ends with it. The event stream is not either: it runs only while a
/// page listens.
pub(super) const OUTSIDE: &[Outside] = &[
    Outside {
        name: "fleet owner",
        keeps: "this machine the owner of the fleet's volume",
        why:
            "it stops this server when another machine takes the volume over, which a pass on the \
              registry cannot do",
        site: ".name(\"fleet-owner\".into())",
    },
    Outside {
        name: "docker",
        keeps: "dockerd running for the boxes that use it",
        why:
            "its backoff decides when it looks next, up to five minutes, where the registry waits \
              a fixed time",
        site: ".name(\"docker-watchdog\".into())",
    },
    Outside {
        name: "heavy jobs",
        keeps: "the heavy-work queue: each job granted, started and ended",
        why: "it turns every two seconds on the queue's own clock, and what it did is the jobs \
              list above",
        site: "skein::jobs::watch_jobs(",
    },
    Outside {
        name: "paired machines",
        keeps: "each paired machine told this one's status, and its own heard",
        why: "a look waits on another machine over the network, on a thread of its own",
        site: "start_machine_look(skein::config::skein_home())",
    },
    Outside {
        name: "retries",
        keeps: "revocations that failed tried again; ended moves and old folder uploads removed",
        why: NOT_MOVED,
        site: "skein::tracking::retry_pending_revocations",
    },
    Outside {
        name: "fleet disk",
        keeps: "a note to the owner as the fleet's disk fills",
        why: NOT_MOVED,
        site: "skein::announce::watch_fleet_disk()",
    },
    Outside {
        name: "box resources",
        keeps: "each box's resource file, which its plugin reads",
        why: NOT_MOVED,
        site: "skein::resource_signal::watch_box_resources()",
    },
    Outside {
        name: "inboxes",
        keeps: "each box's inbox holding every answer skein recorded for it",
        why: NOT_MOVED,
        site: "skein::inbox::watch_inboxes()",
    },
    Outside {
        name: "outboxes",
        keeps: "each box's outbox copied, and each new request answered received or refused",
        why: NOT_MOVED,
        site: "skein::inbox::watch_outboxes()",
    },
    Outside {
        name: "granted packages",
        keeps: "each granted package installed",
        why: NOT_MOVED,
        site: "skein::substrate::watch_grants()",
    },
    Outside {
        name: "tool caches",
        keeps: "each running box's tool caches pruned once a day",
        why: NOT_MOVED,
        site: "skein::fleet::watch_tool_caches()",
    },
    Outside {
        name: "clean items",
        keeps: "what each box's git and gh say about its branches and unpushed work",
        why: NOT_MOVED,
        site: "skein::fleet::tidy::watch_facts()",
    },
    Outside {
        name: "usage",
        keeps: "the fleet's usage, and each box's spend from it",
        why: NOT_MOVED,
        site: "health::warm_usage()",
    },
    Outside {
        name: "versions",
        keeps: "new agent CLI and toolchain versions fetched and tested",
        why: NOT_MOVED,
        site: "tokio::spawn(watch_versions())",
    },
    Outside {
        name: "rollouts",
        keeps: "each box behind a rollout restarted onto it once it is idle",
        why: NOT_MOVED,
        site: "tokio::spawn(watch_rollout_restarts())",
    },
    Outside {
        name: "memories",
        keeps: "each repo's memory files committed to their history",
        why: NOT_MOVED,
        site: "tokio::spawn(watch_memories())",
    },
    Outside {
        name: "unowned",
        keeps: "containers no box owns reported, and empty cgroups removed",
        why: NOT_MOVED,
        site: "skein::fleet::watch_unowned()",
    },
    Outside {
        name: "git tokens",
        keeps: "each running box's GitHub token ahead of its expiry, and CI on default branches",
        why: NOT_MOVED,
        site: "for problem in refresh_every_box()",
    },
];

/// [`OUTSIDE`], for the Fleet page: it does not change while the server runs, so the page asks once.
pub(super) async fn api_reconcilers_outside() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "outside": OUTSIDE }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Every loop `serve` starts is on the registry or in [`OUTSIDE`]** (SKEIN-1523). Read from
    /// the source, from `serve` to the router: each statement that starts a loop (`tokio::spawn(`,
    /// a `std::thread::Builder`) and the one call that starts one elsewhere
    /// (`start_machine_look`, in `pairing.rs`). Each entry's site is there once, and there are as
    /// many entries as starts.
    ///
    /// What would make it fail: a loop started in `serve` and not listed (one more start than
    /// entries); an entry for a loop no longer started there (its site gone); two entries naming
    /// one start (a site twice); or two entries with one name.
    #[test]
    fn every_loop_the_server_starts_is_on_the_registry_or_listed_outside_it() {
        let main = include_str!("main.rs");
        let from = main.find("async fn serve(").expect("main.rs has serve");
        let to = main
            .find("let app = Router::new()")
            .expect("serve builds the router");
        let serve = &main[from..to];
        let starts = serve
            .lines()
            .map(str::trim_start)
            .filter(|l| !l.starts_with("//"))
            .filter(|l| {
                l.starts_with("tokio::spawn(")
                    || l.contains("std::thread::Builder::new()")
                    || l.starts_with("start_machine_look(")
            })
            .count();
        for o in OUTSIDE {
            assert_eq!(
                serve.matches(o.site).count(),
                1,
                "{}: its site {:?} is not started once in serve",
                o.name,
                o.site
            );
        }
        assert_eq!(
            starts,
            OUTSIDE.len(),
            "serve starts {starts} loops besides the registry's and OUTSIDE lists {}",
            OUTSIDE.len()
        );
        let mut names: Vec<&str> = OUTSIDE.iter().map(|o| o.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), OUTSIDE.len(), "two entries share a name");
    }
}
