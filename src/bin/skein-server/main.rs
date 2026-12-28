//! skein-server — the web cockpit. A tiny axum server over `skein` (lib):
//!   GET /                          the dark web board (self-contained, no build)
//!   GET /api/boxes                 fleet snapshot (JSON)
//!   GET /api/events                live fleet stream (SSE)
//!   GET /api/boxes/:name/terminal  WebSocket ↔ PTY ↔ persistent in-box tmux session
//!   GET /api/login/:runtime/terminal  WebSocket ↔ PTY ↔ one-shot `skein login` in the fleet HOME
//!
//! The terminal reuses wheels: portable-pty (server PTY) + xterm.js (browser). We write only the
//! WS↔PTY bridge. Bind is loopback-only by default; for remote access either `tailscale serve`
//! proxies to this loopback port, or `$SKEIN_ADDR` binds off-loopback and the box is reached at its
//! tailnet address directly. The tailnet is the auth boundary either way. See README "Remote access".
//!
//! ## Layout
//!
//! `main` and the router are here, with the few helpers several route files share. Every handler
//! is in a sibling file named for the area it serves, and the `use` of each file below is what
//! lets the router name them as it always did. Tests sit beside the code they test. That the pages
//! ask only for routes and methods this router registers is `tools/route-check.py`'s.

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::Deserialize;
use skein::board::load_views;
use skein::board::BoxView;
use std::collections::HashMap;
use std::convert::Infallible;
use std::io::{Read, Write};
use std::time::Duration;
use tokio_stream::StreamExt;

use skein::cockpit::NEXT;

mod answer;
mod asks;
mod boxes;
mod boxsettings;
mod door;
mod events;
mod fenced;
mod fleet;
mod ghbroker;
mod git;
mod health;
mod letin;
mod memories;
mod pairing;
mod reconcilers;
mod remotejob;
mod reply;
mod repomove;
mod repos;
mod restarts;
mod settings;
mod starting;
mod terminal;
mod update;
mod upload;
mod versions;

use answer::*;
use asks::*;
use boxes::*;
use boxsettings::*;
use door::*;
use events::*;
use fleet::*;
use ghbroker::*;
use git::*;
use health::*;
use memories::*;
use pairing::*;
use reconcilers::*;
use reply::*;
use repomove::*;
use repos::*;
use restarts::*;
use settings::*;
use terminal::*;
use update::*;
use upload::*;
use versions::*;
// Vendored, not CDN-loaded: the terminal must work in the firewalled sbx network the tool lives in.
// `skein::assets` generates the table from the directory, because a build step emits files whose
// names carry content hashes and neither the count nor the names are known here.
const DEFAULT_ADDR: &str = "127.0.0.1:7878";

/// The server takes no subcommands — it is configured entirely by environment ($SKEIN_ADDR et al).
/// Ignoring argv would make `skein-server doctor` boot the cockpit and swallow the word "doctor":
/// a running server and no hint that the command went nowhere. So it refuses, and says where the
/// subcommand actually lives.
fn refuse_unknown_args(args: &[String]) -> Option<String> {
    match args.first().map(String::as_str) {
        None => None,
        Some("--help" | "-h") => Some(format!(
            "skein-server {} — the web cockpit; no subcommands.\n\
             configure with the environment: $SKEIN_ADDR (default {DEFAULT_ADDR}).\n\
             fleet commands live on the other binary: `skein ls`, `skein doctor`, `skein attach <box>`.",
            env!("CARGO_PKG_VERSION")
        )),
        // The revision beside the package version, because the package version changes only at a release:
        // "which build is serving" was twice answerable only by grepping served HTML.
        Some("--version" | "-v") => Some(format!(
            "skein-server {} ({})",
            env!("CARGO_PKG_VERSION"),
            skein::health::BUILD_REVISION
        )),
        Some(other) => Some(format!(
            "skein-server takes no arguments (got {other:?}) — it is the web cockpit, not the CLI.\n\
             did you mean `skein {other}`?   (build both: cargo build --release)"
        )),
    }
}

/// Everything the server does, on the runtime [`main`] builds once the socket's variables are gone.
async fn serve(handed: Result<Option<std::os::fd::RawFd>, String>) {
    // `main` has already withheld the socket from children and cleared its variables.
    // **This is a real skein, whatever `$SKEIN_TEST` says.** `tests/server/` and
    // `tests/ui/harness/server.mjs` both spawn this binary, and it inherits the marker from cargo's
    // `[env]` table — correctly, because `config::skein_home` and `util::fleet_root` still have to
    // refuse it an unpinned path, which is the whole of SKEIN-685. What it cannot do is install a
    // stand-in for its own crossings: that is a Rust closure and the harness is in another process.
    // So it says which side of `Place::spawning`'s guard it is on (SKEIN-530), and what keeps it
    // inside the fixture stays the fleet root it was handed. Held for the whole run.
    let _real = skein::place::seam::real_crossings();
    // **No `util::forward_interrupts()` here, and that is a decision rather than an omission.**
    // `src/bin/skein.rs` installs a `SIGINT` handler that forwards the signal to every bounded
    // child's process group, because a person typing Ctrl-C at a CLI means "stop the command you
    // are running for me". None of that is true of this binary. It has no terminal; it runs bounded
    // children for several browser clients at once on threads of its own, so a `SIGINT` arriving
    // here is not addressed to any one of them and killing all of their children would be wrong;
    // and it is stopped by whatever supervises it, which sends `SIGTERM`. Leaving the default
    // disposition alone means a `SIGINT` ends the server the way it always has.
    // Argv check before the bind and before anything is written: a typo changes nothing on disk.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(msg) = refuse_unknown_args(&args) {
        let help = matches!(args[0].as_str(), "--help" | "-h" | "--version" | "-v");
        if help {
            println!("{msg}");
        } else {
            eprintln!("skein-server: {msg}");
        }
        std::process::exit(if help { 0 } else { 2 });
    }
    // Pick up a local .env so the registry/repo paths needn't be typed each run (real env vars
    // still win; a malformed file is reported, not silently half-applied). See skein::util::load_dotenv.
    skein::util::load_dotenv();
    // Before anything below can write. A fleet that does not own the volume serves the take-over
    // banner from a router of its own, and starts none of the work that follows.
    let home = skein::config::skein_home();
    if let skein::fence::Standing::Fenced(owner) = skein::fence::standing(&home) {
        if let Err(e) = skein::volume::refuse_unusable(&home) {
            eprintln!("skein-server: {e}");
            std::process::exit(1);
        }
        skein::apiauth::never_mint();
        skein::fence::hold_log();
        eprintln!(
            "skein-server: fleet {} on {} owns this volume, so this cockpit only offers a take-over",
            owner.fleet_id, owner.machine
        );
        return listen(fenced::router(), handed, listen_addr()).await;
    }
    skein::fence::release_log();
    // **Still the owner, every five seconds** (SKEIN-1624). A take-over is pressed by a person on
    // the other machine and never happens by itself; this is how the server it was taken from
    // finds out while it is running, rather than at its next start. It stops at once: every loop
    // below writes to the volume, and a process that has exited writes nothing. Behind the
    // doorway it is started again at once and comes up as the fenced cockpit above, which says
    // that this machine stepped back. The same beat is what tells the other machine's take-over
    // page when this one was last heard from. Its own thread, since a pass reads the volume, and
    // not a reconciler on the registry: its pass ends the process, which a pass that is recorded
    // and run again must never do, and a busy runtime must not be able to delay it.
    {
        let home = home.clone();
        let started = std::thread::Builder::new()
            .name("fleet-owner".into())
            .spawn(move || loop {
                // Each beat recorded on the registry, where the loop is listed beside why it runs
                // by itself (`reconcilers::OUTSIDE`, SKEIN-1523).
                let mut lost = None;
                let _ = reconcilers::record("fleet-owner", || match skein::fence::beat(&home) {
                    skein::fence::Beat::Lost(owner) => {
                        let said = format!(
                            "fleet {} on {} took this volume over",
                            owner.fleet_id, owner.machine
                        );
                        lost = Some(owner);
                        Err(said)
                    }
                    _ => Ok(Vec::new()),
                });
                if let Some(owner) = lost {
                    skein::fence::hold_log();
                    eprintln!(
                        "skein-server: fleet {} on {} took this volume over, so this server stops \
                         here and writes nothing more to it{}",
                        owner.fleet_id,
                        owner.machine,
                        if skein::doorway::inherited_only() {
                            "; it comes back as the cockpit that says who owns it"
                        } else {
                            "; start skein-server again to see who owns it"
                        }
                    );
                    std::process::exit(0);
                }
                std::thread::sleep(skein::fence::BEAT_EVERY);
            });
        if let Err(e) = started {
            eprintln!(
                "skein-server: the ownership check could not be started ({e}); if another machine \
                 takes this fleet over, this server will not notice until it is restarted"
            );
        }
    }
    // Before the probe install, the kit and the port: those all write to the volume, and a volume
    // this binary does not understand must be refused rather than written to. `load_dotenv` comes
    // first because $SKEIN_HOME may be in the .env, and checking the wrong volume proves nothing.
    if let Err(e) = skein::volume::ensure_volume() {
        eprintln!("skein-server: {e}");
        std::process::exit(1);
    }
    skein::fleet::tidy_server_log();
    // **The port answers from here on, and nothing it is asked is done until the last repair below
    // has ended** (SKEIN-2120, `starting.rs`). Not sooner: a volume refused above is not served at
    // all. Each step says what a request let in before it could have done:
    //
    // * a box started before the probe and the kit are written runs with the last build's;
    // * a box created or destroyed while the stores are cleared has its records moved from under it;
    // * a box is "departed" while its placement record is not there, which is so of one being
    //   created too: its git and tracker tokens, its grants and its answers would be taken for a
    //   dead box's and removed;
    // * a request that looks for the fleet's token before the stray one is under `private/` makes a
    //   new one, and a login or a token saved then is in two places;
    // * a pairing made while the old secrets go is written over;
    // * a box started before the fleet is healed has a launcher that may not know this build's
    //   words, and does not start.
    //
    // Under a doorway from before it could tell this from a server that works, the port waits for
    // the end instead: that doorway would take a build that never gets there for a good one. And so
    // it does on a fleet's first start, which has no token: no browser is signed in to be told, and
    // a `skein-fleet` that takes any answer for the end of an install would give no link.
    starting::step("setting up what boxes report with");
    let front = starting::Front::default();
    // Resolved before the port is taken: a test's server that names no fleet root is refused here
    // (`util::fleet_root`), and not after it has served.
    let _ = skein::util::fleet_root();
    let (listener, addr) = take_socket(handed, listen_addr()).await;
    let early = skein::doorway::may_answer_while_starting() && skein::apiauth::made();
    let (listener, serving) = match early {
        true => (None, Some(tokio::spawn(accept(listener, front.router())))),
        false => (Some(listener), None),
    };
    // Install skein's turn-state probe into the shared store (idempotent), so every box reports
    // working/waiting/needs-input + task without the repo shipping hooks. Best-effort.
    if let Err(e) = skein::probes::ensure_probe_all() {
        eprintln!("{}", probe_not_installed(&e));
    }
    // The fleet's own kit, refreshed here so an upgraded skein updates the startup hook its
    // sandbox will run — the file is read by sbx at the next start, not by this process.
    if let Err(e) = skein::fleet::ensure_fleet_kit() {
        eprintln!("{}", fleet_kit_not_written(&e));
    }
    starting::step("putting old records where they belong");
    // **What boxes once wrote into their repo's store as they ran, out of it** (SKEIN-1896,
    // SKEIN-1083): what each box says about itself into its own reports, and its journal and token
    // counts into the repo's directory. After the probe install, whose copies in the store no
    // longer write there. A no-op once no store holds any.
    match tokio::task::spawn_blocking(|| {
        // Only a box with a placement record has its reports carried: a reports directory is
        // what says a box is one.
        skein::probes::clear_stores(|name| {
            std::fs::symlink_metadata(skein::state::places::record(
                &skein::config::skein_home(),
                name,
            ))
            .is_ok()
        })
    })
    .await
    {
        Ok(Err(why)) => {
            eprintln!("skein: no record was moved out of the repos' stores: {why}")
        }
        Ok(Ok(cleared)) => {
            if cleared.moved > 0 {
                eprintln!(
                    "skein: {} record(s) moved out of the repos' stores",
                    cleared.moved
                );
            }
            for left in cleared.left {
                eprintln!("skein: {left}");
            }
        }
        Err(e) => eprintln!("skein: the move of records out of the repos' stores stopped: {e}"),
    }
    // A no-op once no box's own disk share is 0.
    for line in skein::fleet::zero_disk_shares_are_none() {
        eprintln!("skein: {line}");
    }
    // A no-op once no box has one.
    for line in skein::state::boxes::remove_old_spend(&skein::config::skein_home()) {
        eprintln!("skein: {line}");
    }
    starting::step("clearing what boxes that are gone left behind");
    // What a delete could not remove, or an older skein's did not. A no-op once none is left.
    match tokio::task::spawn_blocking(skein::fleet::sweep_departed_boxes).await {
        Ok(Ok(said)) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Ok(Err(e)) => eprintln!(
            "skein: what boxes that are gone left was not removed ({e}); it is tried again at the \
             next start"
        ),
        Err(e) => eprintln!("skein: the removal of what gone boxes left stopped: {e}"),
    }
    // Before anything is wired up or revoked: which boxes hold a tracker token of the old name.
    if let Ok(Err(why)) = tokio::task::spawn_blocking(skein::tracking::settle_agent_names).await {
        eprintln!("skein: no box can be wired up to its tracker yet: {why}");
    }
    // Tracker tokens departed boxes left unrevoked, queued for the `revocations` reconciler
    // (SKEIN-1351). A no-op once none is left.
    match tokio::task::spawn_blocking(|| {
        skein::fleet::departed_box_names().map(|gone| skein::tracking::queue_departed_tokens(&gone))
    })
    .await
    {
        Ok(Ok(said)) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Ok(Err(e)) => eprintln!(
            "skein: departed boxes' tracker tokens were not looked for ({e}); they are looked for \
             again at the next start"
        ),
        Err(e) => eprintln!("skein: the look for departed boxes' tracker tokens stopped: {e}"),
    }
    // A repo's master copy that was being made when the machine or skein stopped (SKEIN-2142).
    match tokio::task::spawn_blocking(skein::repos::sweep_part_made).await {
        Ok(said) => said.iter().for_each(|line| eprintln!("skein: {line}")),
        Err(e) => eprintln!("skein: the removal of part-made repos stopped: {e}"),
    }
    starting::step("putting old credentials where they belong");
    // Credential files an older skein left at the top of the home, moved under `private/` before
    // any box starts (SKEIN-2002). A no-op once none is left.
    match tokio::task::spawn_blocking(|| {
        skein::secret::move_stray_credentials(&skein::config::skein_home())
    })
    .await
    {
        Ok(said) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Err(e) => eprintln!("skein: the move of stray credential files stopped: {e}"),
    }
    // The old fleet agent's token at the top of the fleet's `.skein`, which every box could read
    // and nothing reads, removed (SKEIN-2014). A no-op once it is gone.
    match tokio::task::spawn_blocking(skein::fleet::remove_dead_agent_token).await {
        Ok(said) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Err(e) => eprintln!("skein: the removal of the old fleet agent's token stopped: {e}"),
    }
    // The secrets each pairing used to keep, which nothing reads, removed (SKEIN-2096). A no-op once
    // they are gone.
    match tokio::task::spawn_blocking(|| {
        skein::machine::pair::remove_old_secrets(&skein::config::skein_home())
    })
    .await
    {
        Ok(said) => said.iter().for_each(|line| eprintln!("skein: {line}")),
        Err(e) => eprintln!("skein: the removal of old pairing secrets stopped: {e}"),
    }
    // The machine port, when its switch is on (SKEIN-2087): other machines, on a listener of its own
    // that serves none of the cockpit's routes. Not waited for: the cockpit does not depend on it.
    // Before the fleet is healed, so that a paired machine too is told that skein is starting
    // (`starting::hold`), and after the two steps above, whose files it reads.
    tokio::spawn(async { letin::settle(&skein::config::skein_home()).await });
    starting::step("getting the fleet ready to run boxes");
    // Bring an existing fleet sandbox into line with this binary: it keeps the launcher and the
    // ceilings it was last given, and an upgrade that changes what skein passes the launcher stops
    // every box in that fleet starting until the copy out there is replaced. A restart is the only
    // moment that mismatch is observable. Skips a sleeping fleet rather than booting a VM to fix it.
    // Its outcome is recorded for the health report as well as printed, so a repair that failed is
    // a failed check in the Inbox and not only a line nobody reads (SKEIN-1591).
    let healed = skein::fleet::heal_fleet();
    skein::health::record_fleet_heal(&healed);
    if let Err(e) = healed {
        eprintln!("{}", fleet_not_healed(&e));
    }
    // **The Docker daemon, watched.** `dockerd` runs in this sandbox with pid 1 for a parent and
    // nothing supervising it, so a container that gets it killed costs a rebuild of the whole fleet
    // to recover one process (`src/dockerd.rs`).
    //
    // This is where it lives because `skein-server` is the long-lived in-sandbox process. It used
    // to be the agent's, on exactly that reasoning, and moved here rather than being deleted with
    // it (SKEIN-573): the agent existed to survive a host-to-guest hop, and watching a daemon on
    // the same machine never was that.
    //
    // Its own OS thread rather than a tokio task, because a pass BLOCKS for the grace period — up
    // to five minutes once the backoff has opened — and that is a worker the async runtime would
    // rather have back. The loop owns its own sleeping, and records each look on the registry
    // (`reconcilers::OUTSIDE`, SKEIN-1523).
    std::thread::Builder::new()
        .name("docker-watchdog".into())
        .spawn(|| loop {
            let _ = reconcilers::record("docker", reconcilers::look_after_docker);
            std::thread::sleep(skein::dockerd::POLL);
        })
        .map(|_| ())
        .unwrap_or_else(|e| eprintln!("{}", watchdog_not_started(&e)));
    // The loops on `skein::reconcile`'s registry, each listed by `/api/reconcilers` with its last
    // run and result (SKEIN-1516). The three `reconcilers::OUTSIDE` names run on clocks of their
    // own, started here, and record each pass on it too (SKEIN-1523).
    start_reconcilers();
    // **The warden, said at boot.** Optional (SKEIN-1184, `docs/decisions/warden-audits-and-observes.md`):
    // without one skein shows the person the command instead, so this is one line saying which
    // route this fleet is on — the health check's own sentence — and never a reason not to start.
    if skein::warden_client::sighting().is_none() {
        eprintln!("skein: {}", skein::health::warden_report().detail);
    }
    // The fleet's heavy-work queue (SKEIN-1388): every 2 s. Not a reconciler: its look is timed
    // while it runs (`jobs::pulse::timed`), so a sandbox that stops answering is said mid-pass.
    tokio::spawn(skein::jobs::watch_jobs(
        skein::remotejob::dispatcher(),
        // The cockpit asks the jobs list again when the queue moved, rather than every 30 s.
        || skein::stream::stale("/api/fleet/jobs"),
        // Each tick recorded on the registry, beside why it runs by itself (SKEIN-1523).
        || {
            if let Some(entry) = reconcilers::outside("heavy-jobs") {
                skein::reconcile::begin(&entry);
            }
        },
        |ran| {
            if let Some(entry) = reconcilers::outside("heavy-jobs") {
                skein::reconcile::end(&entry, &ran.map(|()| Vec::new()));
            }
        },
    ));
    // The GitHub broker (SKEIN-2002): a box whose switch is on holds placeholders and this process
    // swaps its tokens in at GitHub's door.
    start_gh_broker(skein::config::skein_home());
    front.ready(announced(guarded(routes()), &addr));
    match (serving, listener) {
        (Some(serving), _) => {
            let _ = serving.await;
        }
        (None, Some(listener)) => accept(listener, front.router()).await,
        (None, None) => unreachable!("the socket is served, or held here until now"),
    }
}

/// Every route the cockpit's port serves.
fn routes() -> Router {
    vendored()
        .route("/", get(index))
        .route("/api/boxes/:name/files", get(api_files))
        .route("/api/boxes/:name/file", get(api_file))
        .route(
            "/api/boxes/:name/rules",
            get(api_box_rules).post(api_change_box_rules),
        )
        .route("/api/boxes", get(api_boxes))
        .route("/api/health", get(api_health))
        // What the fleet has spent. Beside the health report rather than under `/api/boxes`
        // because it is one reading of the whole fleet, not a per-box one (SKEIN-835).
        .route("/api/usage", get(api_usage))
        .route("/api/repos", get(api_repos).post(api_add_repo))
        .route("/api/repos/:id", axum::routing::delete(api_remove_repo))
        .route("/api/repos/:id/archive", post(api_archive_repo))
        // A machine-only repo's master copy moved backwards (SKEIN-1695): look at it again, or
        // accept its new history for one branch.
        .route("/api/repos/:id/check-master", post(api_check_master))
        .route("/api/repos/:id/accept-history", post(api_accept_history))
        // A repo moved to another machine, and one moved here (SKEIN-1774): the two codes, and
        // the copy left behind brought back or deleted, through the functions the commands use.
        .route("/api/repos/:id/record-arrival", post(api_record_arrival))
        .route("/api/repos/:id/finish-arrival", post(api_finish_arrival))
        .route("/api/repos/:id/copy-left-behind", get(api_copy_left_behind))
        .route("/api/repos/:id/bring-back", post(api_bring_back))
        .route("/api/repos/:id/delete-copy", post(api_delete_copy))
        // Moving a repo from its page (SKEIN-1750): what it carries, the move by file with its
        // progress and Cancel, the sealed file to download, and its import on the other machine.
        .route("/api/repos/:id/move-plan", get(api_move_plan))
        .route("/api/repos/:id/move-to-file", post(api_move_to_file))
        .route("/api/repos/:id/move-to-machine", post(api_move_to_machine))
        .route("/api/repos/:id/move-progress", get(api_move_progress))
        .route("/api/repos/:id/move-cancel", post(api_move_cancel))
        .route("/api/repos/:id/move-file", get(api_move_file))
        .route("/api/repo-imports", post(api_receive_import))
        .route(
            "/api/repo-imports/:ticket",
            post(api_import_repo).delete(api_forget_import),
        )
        .route(
            "/api/github/repos",
            get(api_identity_repos).post(api_create_github_repo),
        )
        .route("/api/repos/:id/settings", post(api_set_repo_settings))
        .route("/api/repos/:id/kinds", get(api_repo_kinds))
        .route("/api/repos/:id/memory", get(api_memory))
        .route(
            "/api/repos/:id/rules",
            get(api_shared_rules).post(api_change_shared_rules),
        )
        .route(
            "/api/repos/:id/memory/file",
            get(api_memory_file)
                .post(api_write_memory)
                .delete(api_delete_memory),
        )
        .route("/api/repos/:id/box-name", get(api_suggest_box_name))
        .route(
            "/api/repos/:id/ci-builds",
            get(api_repo_ci_builds).post(api_set_repo_ci_builds),
        )
        .route("/api/settings", get(api_settings).post(api_set_settings))
        .route("/api/fleet/owner", get(fenced::api_fleet_owner))
        .route("/api/fleet/take-over", post(fenced::api_take_over))
        // What this machine is called, asked at first run and on Fleet (SKEIN-1714).
        .route(
            "/api/fleet/machine",
            get(fenced::api_machine).post(fenced::api_name_machine),
        )
        .route("/api/fleet/plan", get(api_fleet_plan))
        .route("/api/fleet/limits", post(api_fleet_limits))
        .route("/api/fleet/resources", get(api_fleet_resources))
        .route("/api/fleet/load", get(api_fleet_load))
        // The Claude 5-hour and weekly limits, from the boxes' status lines (SKEIN-1631).
        .route("/api/fleet/claude-limits", get(api_claude_limits))
        // The fleet's heavy jobs, the owner's stop of one (SKEIN-1422), and the owner's move of a
        // waiting one to the front of the fleet (SKEIN-1890).
        .route("/api/fleet/jobs", get(api_fleet_jobs))
        .route("/api/fleet/jobs/:name/:id/stop", post(api_fleet_job_stop))
        .route("/api/fleet/jobs/:name/:id/front", post(api_fleet_job_front))
        // This machine's name and its two switches, Holds repos and boxes and Takes jobs from
        // other machines (SKEIN-1739): what a paired machine will be answered with.
        .route("/api/machine/status", get(api_machine_status))
        // Pairing with another machine (SKEIN-1740): a code opened here, or one typed here from
        // the other machine's page, and the machines this one is paired with.
        .route(
            "/api/machine/let-in",
            get(letin::api_let_in).post(letin::api_turn_let_in),
        )
        .route("/api/machine/pair/offer", post(api_pair_offer))
        .route("/api/machine/pair/join", post(api_pair_join))
        .route("/api/machine/peers", get(api_machine_peers))
        // A machine reached through SSH (SKEIN-1752): whether the tunnel to one being paired is
        // up, each paired one's tunnel, and opening one by the warden or by the person.
        .route("/api/machine/tunnel/up", post(api_tunnel_up))
        .route("/api/machine/tunnels", get(api_machine_tunnels))
        .route("/api/machine/tunnels/:fleet_id", post(api_open_tunnel))
        // Forget one of them, here only (SKEIN-1767).
        .route(
            "/api/machine/peers/:fleet_id",
            axum::routing::delete(api_forget_peer),
        )
        .route("/api/machine/doorstep", get(api_machine_doorstep))
        .route("/api/fleet/substrate", get(api_substrate))
        .route("/api/fleet/packages", get(api_packages))
        .route("/api/fleet/packages/remove", post(api_package_remove))
        .route("/api/fleet/browsers", get(api_browsers))
        .route("/api/fleet/versions", get(api_versions))
        // Every unattended loop on the reconciler registry, with its last run and result.
        .route("/api/reconcilers", get(api_reconcilers))
        .route("/api/fleet/versions/rollout", post(api_versions_rollout))
        .route("/api/fleet/versions/clean", post(api_versions_clean))
        // "Restart them all" (SKEIN-1428): the run, what it would restart, and its two presses.
        .route("/api/restarts", get(api_restarts).post(api_restarts_begin))
        .route("/api/restarts/old", get(api_restarts_old))
        .route("/api/restarts/now", post(api_restarts_now))
        .route("/api/restarts/cancel", post(api_restarts_cancel))
        // A box's questions for its owner (SKEIN-1061); each is answered by its ref, as every row
        // of the queue is (`POST /api/queue/:ref`).
        .route("/api/fleet/asks", get(api_asks))
        // A box's asks to change a standing rule, as it filed them (SKEIN-1664).
        .route("/api/fleet/rule-asks", get(api_rule_asks))
        .route("/api/fleet/git-grants", get(api_git_grants))
        // One standing grant for a pair of repos withdrawn, the boxes' own grants kept (SKEIN-1702).
        .route("/api/fleet/git-pairs/withdraw", post(api_git_pair_withdraw))
        .route(
            "/api/fleet/git-grants/:name/:repo",
            axum::routing::delete(api_git_grant_revoke),
        )
        .route("/api/fleet/git-probe", post(api_git_probe))
        .route("/api/fleet/git-credentials", post(api_git_credential))
        .route("/api/fleet/identities", post(api_identity_create))
        .route("/api/fleet/identities/:id", post(api_identity_edit))
        .route("/api/fleet/identities/:id/app", post(api_identity_app))
        // A GitHub App set up from its id and private key, checked with GitHub first (SKEIN-1683).
        .route("/api/fleet/github-app", post(api_github_app_setup))
        .route("/api/fleet/git-read-token", post(api_git_read_token))
        .route(
            "/api/fleet/git-credentials/:id",
            axum::routing::delete(api_git_credential_remove),
        )
        .route("/api/sync", get(api_sync_status))
        .route("/api/sync/connections", post(api_save_connection))
        .route(
            "/api/sync/connections/:id",
            axum::routing::delete(api_remove_connection),
        )
        .route(
            "/api/sync/connections/:id/token",
            axum::routing::delete(api_forget_connection_token),
        )
        // Every box's disk ask, decided ones included, for the Inbox's "Answered today" (SKEIN-1634).
        .route("/api/fleet/disk-asks", get(api_disk_asks))
        .route(
            "/api/boxes/:name/settings",
            get(api_box_settings).post(api_set_box_setting),
        )
        .route("/api/boxes/:name/egress", get(api_box_egress))
        .route("/api/boxes/:name/sync", post(api_sync_provision))
        .route("/api/boxes/:name/unpushed", get(api_unpushed))
        .route("/api/boxes/:name/bundle", post(api_bundle))
        .route("/api/mailbox", get(api_mailbox))
        .route("/api/boxes/:name/transcript", get(api_transcript))
        .route(
            "/api/boxes/:name/transcript/search",
            get(api_transcript_search),
        )
        .route("/api/boxes/:name/restart-agent", post(api_restart_agent))
        .route("/api/boxes/:name/restart", post(api_restart_box))
        .route("/api/boxes/:name/stop", post(api_stop))
        // The owner's words to a box, and a finished box dismissed, from the Inbox (SKEIN-2085).
        .route("/api/boxes/:name/say", post(api_say))
        .route("/api/boxes/:name/set-aside", post(api_set_aside))
        .route("/api/inbox/visit", post(api_inbox_visit))
        .route("/api/boxes/:name/destroy", post(api_destroy))
        .route(
            "/api/boxes/:name/upload",
            // Attachments (screenshots, PDFs, videos, whole folders) are bigger than the 2 MB axum
            // stops at, which it does only for a handler that asks for its body whole. This one
            // takes the stream, and `upload_cap` is its limit as the bytes go past.
            post(api_upload),
        )
        // The files of a folder a repo is to be started from, one a request, before the add
        // that names their ticket (SKEIN-1660). Streamed to disk, under the ticket's own limits
        // (`repos::FOLDER_MAX_BYTES`) as the bytes go past.
        .route(
            "/api/repo-folders/:ticket",
            post(api_upload_repo_folder)
                // A folder the add dialog gave up on, removed at once (SKEIN-1690).
                .delete(api_forget_repo_folder),
        )
        // Creating a box, for a surface that is not a terminal. The WebSocket path below still
        // works and still creates — this is beside it, not instead of it.
        .route("/api/boxes/:name/create", post(api_create_box))
        .route("/api/acts/:id", get(api_act))
        // Everything waiting on you, boxes and pull requests in one ordering.
        .route("/api/queue", get(api_queue))
        // The one reply path: any row of it answered by its short ref (SKEIN-1563).
        .route("/api/queue/:ref", post(api_queue_answer))
        .route("/api/events", get(api_events))
        // Settings -> Update (SKEIN-1037); `restart` POSTs SKEIN-1029's press, GETs the holder.
        .route("/api/update", get(api_update))
        .route("/api/update/release", get(api_update_release))
        .route("/api/update/start", post(api_update_start))
        .route("/api/update/log", get(api_update_log))
        .route("/api/update/cancel", post(api_update_cancel))
        .route("/api/update/restart", get(api_holder).post(api_restart))
        // The Update pane's Roll back and Roll forward (SKEIN-1877).
        .route("/api/update/rollback", post(api_rollback))
        .route("/api/update/seal", post(api_seal))
        .route("/api/login/:runtime/terminal", get(login_terminal))
        .route("/api/boxes/:name/terminal", get(terminal))
}

/// `app` behind the check on who may drive it, with the headers every answer carries.
fn guarded(app: Router) -> Router {
    // Everything above is routed; this decides who may drive it.
    //
    // A layer over the whole router rather than a check per handler, because the failure mode of
    // per-handler auth is a route added later that nobody remembers to guard — and this API grows a
    // route most weeks. What it lets through is named in one place, in `open_to_all`, which is a
    // list a reader can check against the router above.
    let app = app.layer(axum::middleware::from_fn(gate));

    // The headers every answer carries, for the same reason `gate` is a layer: a route added next
    // week inherits them without anybody remembering.
    //
    // `nosniff` is the one that pairs with `api_file`'s content types. Naming a type is only half
    // the fix — a browser that is allowed to sniff will still decide for itself that something is
    // HTML — and between them a box's file cannot become a document in this origin.
    //
    // The CSP is deliberately partial, and it is worth saying which half is missing. `object-src`,
    // `base-uri`, `frame-ancestors` and `form-action` are absolute: nothing in the cockpit uses a
    // plugin, rewrites its own base, is meant to be framed, or posts a form. `script-src` cannot yet
    // drop `'unsafe-inline'`, because the page IS one 600 KB inline script — and until it can, CSP
    // does not block a `javascript:` URL, which is why `cockpit/src/links.mjs` closes that directly
    // rather than leaning on this. What `script-src 'self'` does buy today is real: an injected
    // `<script src="https://elsewhere/">` is refused, and so is every `connect-src` off this origin,
    // which is the exfiltration half of any XSS that does get in.
    //
    // Dropping `'unsafe-inline'` is the security half of the front-end extraction the audit
    // recommends: every function lifted into `cockpit/src/` is a line of inline script that stops
    // needing it.
    app.layer(axum::middleware::from_fn(security_headers))
}

/// The name a destructive press carries, `{"name": <typed>}`, or `None` for a body without one
/// (SKEIN-1944). Read from the raw bytes so a call with no body at all is refused by its route's
/// own sentence rather than by a JSON extractor's.
fn typed_name(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string))
}

/// `$SKEIN_ADDR`, or the default. An inherited socket overrides it in [`take_socket`], because the
/// address printed has to be the one a browser can reach.
///
/// Bind is loopback-only by default; $SKEIN_ADDR overrides it — e.g. `SKEIN_ADDR=0.0.0.0:7878`
/// to listen on every interface (reachable at the box's tailnet IP/hostname), or a specific host
/// like `SKEIN_ADDR=<tailnet-ip>:7878`. The door already expects `*.ts.net` names and
/// tailnet IPs, so either the `tailscale serve` hostname or a raw off-loopback bind works with no
/// per-host config; the tailnet is the auth boundary in both cases (see README "Remote access").
fn listen_addr() -> String {
    std::env::var("SKEIN_ADDR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_ADDR.into())
}

/// Take the socket and serve `app` on it for ever.
async fn listen(app: Router, handed: Result<Option<std::os::fd::RawFd>, String>, addr: String) {
    let (listener, addr) = take_socket(handed, addr).await;
    accept(listener, announced(app, &addr)).await
}

/// The cockpit's socket, and the address it is bound to.
async fn take_socket(
    handed: Result<Option<std::os::fd::RawFd>, String>,
    mut addr: String,
) -> (tokio::net::TcpListener, String) {
    // The socket, and who opened it. `skein::doorway` says why this is not simply a bind: one
    // network namespace plus a port mapping that outlives skein means a box that binds the
    // cockpit's port *first* becomes the cockpit, and the browser hands it the fleet's token on the
    // first request (architecture §3). A socket opened before any box exists and inherited across
    // restarts is the only thing that closes it, since the token cannot.
    let listener = match skein::doorway::inherited(handed) {
        Ok(Some(handed)) => {
            let bound = handed
                .local_addr()
                .map(|a| a.to_string())
                .unwrap_or_else(|_| addr.clone());
            addr = bound;
            tokio::net::TcpListener::from_std(handed)
                .unwrap_or_else(|e| panic!("skein-server: the socket passed in is unusable: {e}"))
        }
        // Nobody passed one. Whether that is a normal start or a broken one is a deployment
        // question, not this line's — see `doorway::inherited_only`.
        Ok(None) if skein::doorway::inherited_only() => {
            eprintln!("{}", skein::doorway::missing());
            std::process::exit(1);
        }
        Ok(None) => tokio::net::TcpListener::bind(&addr)
            .await
            .unwrap_or_else(|e| panic!("skein-server: cannot bind {addr}: {e}")),
        // A caller that meant to pass a socket and got it wrong. Binding here would be the race
        // this exists to close, run by the one process that was supposed to have closed it — so it
        // is refused whichever mode this is, and the reason names the descriptor.
        Err(why) => {
            eprintln!("{}", skein::doorway::refused(&why));
            std::process::exit(1);
        }
    };
    (listener, addr)
}

/// Say on stdout where the cockpit is, with its key only to a terminal, record what this start came
/// to, and hand back what to serve:
/// `app`, or only the refusal where auth is switched off and may not be.
fn announced(app: Router, addr: &str) -> Router {
    // **architecture §7's "the switch is refused" happens here** (SKEIN-962): served, the switch
    // would hand the whole API — git grants included — to every box in the namespace.
    // `apiauth::off_switch_refused` says where the refusal applies and why a box cannot put the
    // cockpit into it.
    //
    // **The refusal stays up and answers, rather than exiting.** The doorway restarts whatever it
    // started, two seconds later, for ever (the `main` loop in `src/server-doorway.py`), so a
    // refusal that exited would be a restart storm writing this sentence into a tmux pane nobody is
    // reading — SKEIN-645's shape exactly. Exiting would not even free the port: the door belongs
    // to the doorway and stays open, so every arrival would be accepted into its backlog and never
    // answered, which is a browser that hangs instead of one that is told what is wrong.
    let app = if skein::apiauth::off_switch_refused() {
        println!(
            "skein-server → http://{addr}\n  \
             REFUSING TO SERVE — $SKEIN_NO_API_AUTH is set and this server is under the fleet's \
             doorway, where the switch is refused (architecture §7). Every request is answered with the reason."
        );
        eprintln!("{}", skein::apiauth::off_switch_refusal());
        refusal_only()
    } else {
        match skein::apiauth::disabled() {
            true => println!(
                "skein-server → http://{addr}\n  \
                 API AUTH OFF ($SKEIN_NO_API_AUTH) — anything that can reach this port drives the \
                 fleet, boxes included"
            ),
            // This URL is how a browser gets a session, so a person who starts the server in a
            // terminal is shown it whole. Anything else that reads what a server prints keeps it,
            // as the doorway's log does, so there the line says how to make the link instead.
            false => match skein::apiauth::token() {
                // `expose()` — see the note on `apiauth::token`. The URL is the delivery channel.
                Ok(t) if std::io::IsTerminal::is_terminal(&std::io::stdout()) => {
                    println!("skein-server → http://{addr}/?t={}", t.expose())
                }
                Ok(_) => {
                    // No doorway started this one, so its address and its token file are its own.
                    let here = || {
                        let file = skein::apiauth::token_path();
                        let file = skein::util::sh_quote(&file.to_string_lossy());
                        format!("open \"http://{addr}/?t=$(cat {file})\"")
                    };
                    let way_in = match skein::doorway::inherited_only() {
                        true => skein::apiauth::OPEN_FROM_THE_HOST.to_string(),
                        false => here(),
                    };
                    println!("skein-server → http://{addr}\n  open it with its token: {way_in}")
                }
                Err(e) => println!(
                    "skein-server → http://{addr}\n  \
                     no API token could be created ({e}) — every API call will be refused until \
                     ~/.skein is writable"
                ),
            },
        }
        app
    };
    // Flag an off-loopback bind so it's never a surprise that the port is reachable from the network.
    let host = addr.rsplit_once(':').map(|(h, _)| h).unwrap_or(addr);
    if !matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]") {
        println!(
            "  bound off-loopback — reachable from the network; rely on the tailnet/ACLs as the auth boundary"
        );
    }
    // Before `app` is served, so anything it has answered can read what this start's fleet repair
    // came to (`health::record_start`).
    if let Err(e) = skein::health::record_start(addr) {
        eprintln!(
            "skein-server: could not write {} in skein's home ({e}); the server runs, and whether \
             this start repaired the fleet is in the health report",
            skein::health::START_RECORD
        );
    }
    app
}

/// Serve `app` on `listener` for ever.
async fn accept(listener: tokio::net::TcpListener, app: Router) {
    // Our own accept loop instead of `axum::serve`, solely so we can set TCP_NODELAY per
    // connection. The terminal sends one keystroke per packet; with Nagle's algorithm on, those
    // tiny writes get held back and coalesced with the next, which shows up as the echo arriving
    // in bursts. `serve_connection_with_upgrades` keeps the WebSocket upgrade path intact.
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use hyper_util::server::conn::auto::Builder as ConnBuilder;
    use hyper_util::service::TowerToHyperService;
    use tower::Service;
    let mut make = app.into_make_service();
    // The doorstep (`skein::knock`): the only place a cap can be **pre**-auth, because everything
    // else in this file has already accepted. See architecture §7 — the port is reachable from every box, and
    // connecting is not authenticating, which answers reading and did not answer exhausting.
    let door = skein::knock::doorstep();
    let grace = skein::knock::grace();
    let mut refused = 0u32;
    // Whether this listener has ever worked. It is the one thing that tells a wrong descriptor
    // apart from a full one: `EMFILE` happens to a server that has been serving, and waiting it out
    // is right; a socket that is not a listening socket fails identically and forever, and waiting
    // that out is a process that is up, quiet, and will never answer. `doorway::adopt` catches the
    // two cases the standard library can see; this catches the rest without having to name them.
    let mut ever_served = false;
    loop {
        let (stream, _peer) = match listener.accept().await {
            Ok(v) => {
                refused = 0;
                ever_served = true;
                v
            }
            // **Backed off, not retried immediately.** `continue` on an error that persists — the
            // ordinary one is `EMFILE`, the process out of descriptors — is a tight loop calling
            // `accept` and failing, which spends the control plane's CPU at exactly the moment it
            // has none to spare. The condition that causes it is also the condition a flood
            // produces, so the loop that exists to survive a flood was the loop that would burn on
            // one.
            Err(e) => {
                refused = refused.saturating_add(1);
                if refused == COMPLAIN_AFTER {
                    eprintln!(
                        "skein-server: cannot accept connections ({e}) — {refused} in a row. The \
                         usual cause is running out of file descriptors; the cockpit keeps trying."
                    );
                }
                if !ever_served && refused >= GIVE_UP {
                    eprintln!(
                        "skein-server: {refused} consecutive accept failures ({e}) and not one \
                         connection ever served, so this socket is not one anybody can arrive on. \
                         If it was passed in, whatever passed it passed the wrong descriptor; if it \
                         was bound here, the port was taken between the bind and now. Exiting \
                         rather than sitting up and quiet, which is indistinguishable from working."
                    );
                    std::process::exit(1);
                }
                tokio::time::sleep(slow_down(refused)).await;
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let svc = match make.call(()).await {
            Ok(s) => s,
            Err(e) => match e {}, // IntoMakeService is Infallible — this arm is unreachable
        };
        // Admitted, never refused: over the limit this evicts the oldest connection that still has
        // not authenticated, which is why a flood displaces itself instead of the next arrival.
        let knock = std::sync::Arc::new(door.admit());
        let mine = knock.clone();
        tokio::spawn(KNOCK.scope(knock, async move {
            let io = TokioIo::new(stream);
            // The builder is bound rather than chained: the connection borrows it, so a temporary
            // would be dropped at the end of the statement that created the future.
            let builder = ConnBuilder::new(TokioExecutor::new());
            let conn = builder.serve_connection_with_upgrades(io, TowerToHyperService::new(svc));
            tokio::pin!(conn);
            let deadline = tokio::time::sleep(grace);
            tokio::pin!(deadline);
            // Two ways this connection ends early, and one loop because the deadline has to be
            // *disarmed* rather than obeyed: a proven connection outlives the grace period by
            // definition — a terminal or an event stream is open for hours — so the timer firing on
            // one is a no-op and not a close.
            let mut watching = true;
            loop {
                tokio::select! {
                    _ = &mut conn => break,
                    _ = mine.ousted() => break,
                    _ = &mut deadline, if watching => {
                        watching = false;
                        if !mine.proven() {
                            break;
                        }
                    }
                }
            }
        }));
    }
}

/// **A plain `fn`, and the runtime built by hand, so that two things happen while this process has
/// one thread and no children** (SKEIN-1089): the handed-in socket is withheld from children, and
/// the two variables that describe it are read and cleared. `#[tokio::main]` built the multi-thread
/// runtime before the first line of `main`, so by the time the variables were cleared its worker
/// threads existed, and `heal_fleet`'s tmux and the watchers had already started with both in their
/// environment. `doorway::from_environment` says why they are cleared at all.
fn main() {
    few_heap_arenas();
    skein::doorway::keep_from_children();
    // An answer is late once the session that asked has ended, which the box's engine says
    // (SKEIN-1566, `transcript::ENGINE_SESSION`).
    let _ = skein::transcript::ENGINE_SESSION.set(skein::signals::engine_session);
    let handed = skein::doorway::from_environment();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            eprintln!("skein-server: could not start the async runtime: {e}");
            std::process::exit(1);
        });
    runtime.block_on(serve(handed));
}

/// How many heaps glibc's malloc may keep for this process.
///
/// Its default is eight per core, and every thread that allocates while the others' heaps are busy
/// gets one of its own. The server's work runs on tokio's workers and its blocking pool, a few
/// dozen threads that each take a turn at a tick, so each heap gets a share of every kind of
/// allocation, and what one heap frees, no other can reuse. Measured over nine idle minutes on a
/// 20-box fleet (`tests/server/idle.rs`): about 2 MB/min of RSS growth with the default and none
/// past the first minute with two heaps, at no extra CPU. On the owner's fleet the same growth,
/// about 3.5 MB/min, took the server to 3.8 GB (SKEIN-2022).
#[cfg_attr(not(all(target_os = "linux", target_env = "gnu")), allow(dead_code))]
const HEAP_ARENAS: libc::c_int = 2;

/// Cap the process's malloc heaps at [`HEAP_ARENAS`]. First in `main`, before any thread exists to
/// have made a heap of its own. glibc only: musl's malloc has no arenas, and no other libc is built.
fn few_heap_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `mallopt` takes two integers and touches no memory of ours; one thread runs here.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, HEAP_ARENAS);
    }
}

/// After how many consecutive failures to accept a connection the operator is told.
///
/// Not the first: a single `ECONNABORTED` is ordinary — a client that hung up between the handshake
/// and the accept — and a line of log for it would be noise that teaches people to ignore the line.
const COMPLAIN_AFTER: u32 = 32;

/// After how many consecutive failures a server that has **never** served anything stops trying.
///
/// Twice [`COMPLAIN_AFTER`], so the line above is always printed before this one — a process that
/// exited without first saying why would be the same silence in a different shape. At
/// [`slow_down`]'s ceiling that is a handful of seconds, which is long enough for a transient
/// `EMFILE` at startup to pass and short enough that nobody is waiting on a page that will never
/// load.
const GIVE_UP: u32 = 64;

/// How long to wait after `accept` failed, given how many times in a row it has.
///
/// Doubling from a millisecond to a quarter of a second, and no further: the ceiling is what makes
/// this a **pause rather than a shutdown**. The condition is usually temporary — descriptors come
/// back when connections close — and a control plane that gave up would need somebody to notice and
/// restart it, at the moment they are least able to see anything.
fn slow_down(consecutive: u32) -> Duration {
    const CEILING: Duration = Duration::from_millis(250);
    let doubled = Duration::from_millis(1u64 << consecutive.min(8));
    doubled.min(CEILING)
}

tokio::task_local! {
    /// The connection the request being served arrived on.
    ///
    /// A task-local rather than a request extension because the service is built per connection by
    /// `IntoMakeService` and every request on it is polled inside this task — so the connection is
    /// already the scope, and threading a layer through the router to say so would add a wrapper
    /// per route to carry a fact the task already has.
    static KNOCK: std::sync::Arc<skein::knock::Knock>;
}

#[cfg(test)]
/// `SKEIN_HOME`, `SKEIN_GITHUB_API` and `GH_TOKEN` are PROCESS-wide, and `cargo` runs these
/// tests as threads in one process. Two of them point skein at different GitHubs at the same
/// time and one gets the other's — which is SKEIN-307, and the reason this is a lock rather
/// than a comment asking people to be careful.
///
/// **At file scope, not inside a test module.** This binary has a test module in most of its
/// files, and they are threads of one process. A lock inside one serialises that module against
/// itself and nothing else, which is how `origin_guard_honours_allowlist`
/// came to write `$SKEIN_ALLOWED_ORIGINS` with three siblings in the other module holding a
/// lock it could not take (SKEIN-307).
///
/// Not `#[serial]`: this crate has no such dependency, and a `Mutex` held for the body of the
/// test is the same guarantee. Poisoning is recovered from rather than propagated — a test
/// that already failed must not turn every other test in this module red as well.
fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A minimal, file-local copy of `src/testutil.rs::EnvPins` (SKEIN-711): this binary cannot
/// reach that one, since `testutil` is `#[cfg(test)] mod testutil` inside the LIBRARY crate and
/// `skein-server` is a separate `[[bin]]` that only sees the library's `pub` surface —
/// `tests/common/mod.rs` carries the same copy for the same reason, for the integration
/// binaries. Restores from `Drop`, so a test that panics still puts these back, which the
/// `for key in [..] { remove_var(key) }` loop this replaces did not survive. At file scope, beside
/// [`env_lock`], so every route file's tests pin through it rather than growing a copy each.
#[cfg(test)]
pub(crate) struct EnvPins(Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>);

#[cfg(test)]
pub(crate) fn env_pins() -> EnvPins {
    EnvPins(Vec::new())
}

#[cfg(test)]
impl EnvPins {
    pub(crate) fn set(&mut self, name: &str, value: impl AsRef<std::ffi::OsStr>) -> &mut EnvPins {
        self.0.push((name.into(), std::env::var_os(name)));
        std::env::set_var(name, value);
        self
    }
}

#[cfg(test)]
impl Drop for EnvPins {
    fn drop(&mut self) {
        // Reverse, so the FIRST pin of a name is the last one undone — see the doc comment on
        // `src/testutil.rs::EnvPins::drop`, which this mirrors.
        for (name, prior) in self.0.drain(..).rev() {
            match prior {
                Some(v) => std::env::set_var(&name, v),
                None => std::env::remove_var(&name),
            }
        }
    }
}

#[cfg(test)]
/// A scratch directory for this binary's tests, named so that what looks after the library's test
/// scratch recognises it too (SKEIN-1007).
///
/// `testutil::tempdir()` itself is out of reach, for the reason [`EnvPins`] gives:
/// `testutil` is `#[cfg(test)]` inside the LIBRARY, and this is a separate `[[bin]]`. So what is
/// shared is the NAME. `skein-test-` at the head is the prefix `tests/ui/harness/leaks.mjs` derives
/// from `tempdir()`, so a process carrying this path is a fixture process to it; and it is the one
/// `testutil::sweep_stale_runs` removes once it is over an hour old, so a directory a panicking test
/// here leaves behind is reaped like one of the library's own.
///
/// The fixed head comes FIRST: spelt `skein-{what}-{pid}`, the literal cut at the first `{` would be
/// the bare stem `skein-` — a derived prefix that would match this repository's own checkout path
/// on every process that names it.
///
/// Emptied first: the name is pid-unique, not run-unique, and a recycled pid finds a crashed run's
/// leftovers.
fn scratch_dir(what: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("skein-test-server-{}-{what}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory for this test");
    dir
}

/// The startup lines below are what the server's log says when one of its own installs or repairs
/// fails. Each names what broke, what it costs, and ends on what a person does about it
/// (SKEIN-752). "Restart skein's server" is the step the `repairs` check gives for the
/// same kind of failure, because every one of these runs again as the server starts.
fn probe_not_installed(e: &str) -> String {
    format!(
        "skein: turn-state probe not installed ({e}); boxes will show live/stale only. Fix what \
         it names, then restart skein's server, which installs it again as it starts"
    )
}

/// See [`probe_not_installed`].
fn fleet_kit_not_written(e: &str) -> String {
    format!(
        "skein: could not write the fleet kit ({e}); the fleet sandbox reads it as it starts, so \
         its next start may run an older one or none. Fix what it names, then restart skein's \
         server, which writes it again as it starts"
    )
}

/// See [`probe_not_installed`]. The `repairs` check carries the same failure to the Inbox
/// (`health::record_fleet_heal`), so this line says so rather than being the only word on it.
fn fleet_not_healed(e: &str) -> String {
    format!(
        "skein: could not heal the fleet sandbox ({e}); boxes may start with a stale launcher or \
         stale ceilings. Restart skein's server to run this repair again; the Inbox shows it as a \
         failed check until one works"
    )
}

/// See [`probe_not_installed`]. Nothing else reports this: the `repairs` check reads the watchdog's
/// state, and a watchdog that never started has none, so this line is the only place it is said.
fn watchdog_not_started(e: &std::io::Error) -> String {
    format!(
        "skein: the docker watchdog could not be started ({e}); a dockerd that dies will stay \
         dead and cost a fleet rebuild. Restart skein's server to start it again; if this \
         repeats, the reason above is what to fix"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A control plane that cannot accept must wait, and must not give up.
    ///
    /// The failure this replaces is a tight loop: `accept` failing and being retried immediately
    /// spends the CPU of the process that has just run out of descriptors, and the condition that
    /// causes it — many connections at once — is the condition the accept loop exists to survive.
    #[test]
    fn a_failing_accept_pauses_and_keeps_trying() {
        // The first failure is nearly free: one aborted connection must not cost a real client a
        // measurable wait.
        assert!(slow_down(1) <= Duration::from_millis(2));
        // It grows.
        assert!(slow_down(4) > slow_down(2));
        // And it stops growing, which is what makes this a pause rather than a shutdown: the
        // descriptors come back when connections close, and nobody has to restart anything.
        let ceiling = slow_down(8);
        assert_eq!(slow_down(1_000), ceiling);
        assert_eq!(slow_down(u32::MAX), ceiling);
        assert!(
            ceiling <= Duration::from_millis(250),
            "a cockpit that waited longer than this would read as hung rather than busy"
        );
    }

    #[test]
    fn a_cli_subcommand_typed_at_the_server_is_refused_not_swallowed() {
        let arg = |s: &str| vec![s.to_string()];
        // No args is the real invocation: boot the cockpit.
        assert_eq!(refuse_unknown_args(&[]), None);
        // A CLI subcommand must not silently start a server; it must name the binary that has it.
        let msg = refuse_unknown_args(&arg("doctor")).expect("must refuse");
        assert!(msg.contains("skein doctor"), "{msg}");
        assert!(refuse_unknown_args(&arg("attach"))
            .expect("must refuse")
            .contains("skein attach"));
        assert!(refuse_unknown_args(&arg("--help"))
            .expect("help")
            .contains("no subcommands"));
    }
}
