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
//! lets the router name them as it always did. Tests sit beside the code they test;
//! `cockpit_routes`, which reads the router against the pages, is here because the router is.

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

mod asks;
mod boxes;
mod claude_limits;
mod door;
mod events;
mod fenced;
mod fleet;
mod git;
mod health;
mod memories;
mod pairing;
mod remotejob;
mod reply;
mod repomove;
mod repos;
mod settings;
mod terminal;
mod update;
mod upload;
mod versions;

use asks::*;
use boxes::*;
use claude_limits::*;
use door::*;
use events::*;
use fleet::*;
use git::*;
use health::*;
use memories::*;
use pairing::*;
use reply::*;
use repomove::*;
use repos::*;
use settings::*;
use terminal::*;
use update::*;
use upload::*;
use versions::*;
// Vendored, not CDN-loaded: the terminal must work in the firewalled sbx network the tool lives in.
// They are no longer four constants and four handlers — `skein::assets` generates the table from the
// directory, because a build step emits files whose names carry content hashes and neither the count
// nor the names are known here. The four URLs are unchanged; only the code behind them is.
const DEFAULT_ADDR: &str = "127.0.0.1:7878";

/// The server takes no subcommands — it is configured entirely by environment ($SKEIN_ADDR et al).
/// It used to ignore argv outright, so `skein-server doctor` booted the cockpit and swallowed the
/// word "doctor": you get a running server and no hint that your command went nowhere. Refuse
/// instead, and say where the subcommand actually lives.
fn refuse_unknown_args(args: &[String]) -> Option<String> {
    match args.first().map(String::as_str) {
        None => None,
        Some("--help" | "-h") => Some(format!(
            "skein-server {} — the web cockpit; no subcommands.\n\
             configure with the environment: $SKEIN_ADDR (default {DEFAULT_ADDR}).\n\
             fleet commands live on the other binary: `skein ls`, `skein doctor`, `skein attach <box>`.",
            env!("CARGO_PKG_VERSION")
        )),
        // The revision beside the package version, because the package version is 0.1.0 forever:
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
    // page when this one was last heard from. Its own thread, since a pass reads the volume.
    {
        let home = home.clone();
        let started = std::thread::Builder::new()
            .name("fleet-owner".into())
            .spawn(move || loop {
                if let skein::fence::Beat::Lost(owner) = skein::fence::beat(&home) {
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
    // **Every credential into `private/`** (SKEIN-1152), before anything reads or writes one: the
    // writers refuse any other place, and nothing reads the old one. A no-op after the first start.
    match skein::volume::private::move_into_private() {
        Ok(said) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Err(e) => {
            eprintln!(
                "skein-server: could not move skein's credentials into private/ ({e}); nothing \
                 reads them where they are, so fix that and start again"
            );
            std::process::exit(1);
        }
    }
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
    // **The one-time move to GitHub identities** (SKEIN-1599), before any route can store a token:
    // a token stored first would move everything offline, with every credential in one identity.
    // A no-op once `identities.json` exists. It asks GitHub who each token is, so it is off the
    // async runtime; every secret stays where it is, and a failure leaves the old file in use.
    match tokio::task::spawn_blocking(skein::gitgate::migrate_identities).await {
        Ok(Ok(Some(said))) => eprintln!("skein: {said}"),
        Ok(Ok(None)) => {}
        Ok(Err(e)) => eprintln!(
            "skein: your GitHub credentials were not moved to identities ({e}); the stored \
             tokens are still used as before, and the move is tried again at the next start"
        ),
        Err(e) => eprintln!("skein: the move to GitHub identities stopped: {e}"),
    }
    // **Every inbox's answers to fields** (SKEIN-1517): a box's tools read an answer's fields and
    // never its sentence, so an answer written before the fields existed is given them here, once.
    // A no-op once every answer has them.
    match tokio::task::spawn_blocking(skein::mailbox::type_old_answers).await {
        Ok((_, 0)) => {}
        Ok((_, unread)) => eprintln!(
            "skein: {unread} answer(s) in the boxes' inboxes are in no shape skein wrote, so their \
             boxes will read those requests as still waiting"
        ),
        Err(e) => eprintln!("skein: the move of the boxes' answers to fields stopped: {e}"),
    }
    // And a revocation a box was told before the records carried one, onto its record, so the
    // inbox pass below does not put `granted` back (SKEIN-1517). Before that pass starts.
    if let Err(e) = tokio::task::spawn_blocking(skein::inbox::carry_old_revocations).await {
        eprintln!("skein: the boxes' old revocations were not carried to their records: {e}");
    }
    // **Each box's reports out of the repo's store** (SKEIN-1896): turn state, the engine's word,
    // the agent's launch, its last words and its task, each into the box's own directory, which
    // only that box can write. A no-op once no store holds one.
    match tokio::task::spawn_blocking(skein::probes::carry_old_reports).await {
        Ok(0) => {}
        Ok(n) => eprintln!("skein: {n} box report(s) moved out of the repos' stores"),
        Err(e) => eprintln!("skein: the move of the boxes' reports stopped: {e}"),
    }
    // **The move to HTTPS** (SKEIN-1671): skein speaks only HTTPS to git hosts, so a repo registered
    // by a GitHub SSH address is rewritten to its https one, in `repos.json` and on its mirror,
    // before anything fetches. A no-op once nothing is left to move. A repo on another host's SSH
    // address cannot be carried over, and is put to the owner by the `repairs` check.
    let moved = tokio::task::spawn_blocking(skein::repos::migrate_ssh_sources)
        .await
        .unwrap_or_else(|e| Err(format!("the move stopped: {e}")));
    skein::health::record_ssh_move(&moved);
    match &moved {
        Ok(done) if !done.moved.is_empty() => eprintln!(
            "skein: repos registered by an SSH address now use HTTPS: {}",
            done.moved.join(", ")
        ),
        Ok(_) => {}
        Err(e) => eprintln!(
            "skein: repos registered by an SSH address were not moved to HTTPS ({e}); the move is \
             tried again at the next start"
        ),
    }
    // **Departed boxes' git tokens, swept** (SKEIN-1879): a destroy removes a box's tokens, but
    // boxes destroyed before it did left theirs behind. Which boxes are departed is the same answer
    // `skein doctor` lists, and only `git-tokens/` goes; the conversation beside it stays. A no-op
    // once none is left.
    match tokio::task::spawn_blocking(skein::fleet::sweep_departed_tokens).await {
        Ok(Ok(said)) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Ok(Err(e)) => eprintln!(
            "skein: departed boxes' git tokens were not swept ({e}); the sweep is tried again at \
             the next start"
        ),
        Err(e) => eprintln!("skein: the sweep of departed boxes' git tokens stopped: {e}"),
    }
    // **Start records the fixes came too late for, carried away** (SKEIN-1919): a destroy clears a
    // box's start records since SKEIN-760, and a relaunch forgets a failure since SKEIN-1916, but the
    // records from before each stayed, as failed creates on the board. `sweep_stale_start_records`
    // says which, and why each is safe to take. A no-op once none is left.
    match tokio::task::spawn_blocking(skein::fleet::sweep_stale_start_records).await {
        Ok(said) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Err(e) => eprintln!("skein: the sweep of stale start records stopped: {e}"),
    }
    // **Package decisions from before they were filed per box, moved under their box**, and old
    // token-usage counts nobody can place, dropped (SKEIN-1513). Both a no-op once none is left.
    match tokio::task::spawn_blocking(|| {
        let mut said = skein::substrate::file_old_decisions();
        said.extend(skein::probes::drop_old_usage_offsets());
        said
    })
    .await
    {
        Ok(said) => {
            for line in said {
                eprintln!("skein: {line}");
            }
        }
        Err(e) => {
            eprintln!("skein: the move of old package decisions and usage counts stopped: {e}")
        }
    }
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
    // rather have back. The loop owns its own sleeping.
    std::thread::Builder::new()
        .name("docker-watchdog".into())
        .spawn(skein::dockerd::watch_forever)
        .map(|_| ())
        .unwrap_or_else(|e| eprintln!("{}", watchdog_not_started(&e)));
    // **One login anywhere, everywhere.**
    //
    // Claude invalidates sessions often, and every invalidation used to cost one interactive login
    // PER BOX — reported as six or seven a day on a fleet of a dozen. The launcher's rule only lets
    // a box's login heal the fleet's when the fleet "holds no login at all", and an invalidated
    // credential still counted as holding one, so nothing could ever heal anything.
    //
    // It also only ran at box session start, which is why this is a tick rather than a hook: a login
    // typed inside a running box has to reach the others without restarting them.
    //
    // A minute, for the same reason as the transport repair above: it is a repair, not a probe. The
    // common case is a single script in the sandbox that reads a dozen small files and writes none.
    tokio::spawn(async {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            match tokio::task::spawn_blocking(skein::fleet::heal_logins).await {
                // Silent when there was nothing to do, which is nearly always. A line only when a
                // credential actually moved, because that is a thing somebody may want to know
                // happened without having asked for it.
                Ok(Ok(healed)) if !healed.is_empty() => eprintln!(
                    "skein: a working login reached {} place(s) that had none",
                    healed.len()
                ),
                _ => {}
            }
        }
    });
    // **A token a tracking change could not revoke, tried again** (SKEIN-1333, the owner's
    // decision of 2026-10-26: save and warn). The person was told when they made the change; this
    // is the "skein will try again" half. Five minutes: nothing is waiting on it, and a tracker
    // that was down is usually back by then. A failure says nothing and blocks nothing.
    tokio::spawn(async {
        let mut tick = tokio::time::interval(Duration::from_secs(300));
        loop {
            tick.tick().await;
            if let Ok(done) =
                tokio::task::spawn_blocking(skein::tracking::retry_pending_revocations).await
            {
                for what in done {
                    eprintln!("skein: {what}");
                }
            }
            // On the same tick: a sealed file of a move that arrived, or was called off, from a
            // command run beside this server or a repo removed since (SKEIN-1806).
            if let Ok(gone) = tokio::task::spawn_blocking(skein::volume::sweep_moves).await {
                for name in gone {
                    eprintln!("skein: removed {name} from the moves folder: its move is over");
                }
            }
            // On the same tick: a folder uploaded for a repo that was never added is removed a
            // day after its last file (SKEIN-1673). It says what it removed.
            if let Ok(gone) = tokio::task::spawn_blocking(skein::repos::sweep_folder_uploads).await
            {
                for what in gone {
                    eprintln!("skein: {what}");
                }
            }
        }
    });
    // **A box's browser request, answered without the owner** (SKEIN-1341, the owner's decision of
    // 2026-10-29). A request names a browser and a Playwright version; skein fetches it into the
    // fleet's read-only store from Playwright's own download, or refuses it with the reason. Its
    // own loop, so it is answered with nobody at the cockpit. A pass waits for the fill it starts,
    // minutes for a browser, and the next pass starts thirty seconds after it ends.
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let pass = tokio::task::spawn_blocking(|| {
                skein::fleet::browsers::serve(&skein::place::fleet_sandbox())
            })
            .await;
            for what in pass.unwrap_or_default() {
                eprintln!("skein: {what}");
            }
        }
    });
    // **A write request a standing pair grant covers, answered without the owner** (SKEIN-1634):
    // the owner said "always for this pair of repos" once, and a box of that repository asking for
    // the same one is granted it on this loop, told so, and given its token at once rather than at
    // the next twenty-minute refresh. Thirty seconds, as the browser requests above: a box that
    // asked is waiting on it, and a pass with no pairs on record reads one small file.
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let pass = tokio::task::spawn_blocking(|| {
                let granted = skein::gitgate::answer_by_pairs();
                if !granted.is_empty() {
                    skein::queue::forget_decisions();
                }
                for (box_name, _) in &granted {
                    for problem in skein::gitgate::refresh_tokens(box_name) {
                        eprintln!("skein: git token for {box_name}: {problem}");
                    }
                }
                granted
            })
            .await;
            for (_, what) in pass.unwrap_or_default() {
                eprintln!("skein: {what}");
            }
        }
    });
    // **The warden, said at boot.** Optional (SKEIN-1184, `docs/decisions/warden-audits-and-observes.md`):
    // without one skein shows the person the command instead, so this is one line saying which
    // route this fleet is on — the health check's own sentence — and never a reason not to start.
    if skein::warden_client::sighting().is_none() {
        eprintln!("skein: {}", skein::health::warden_report().detail);
    }
    // The fleet's disk, said out loud rather than waited to be asked about (SKEIN-728, SKEIN-734).
    //
    // **Its own loop, not piggybacked on the per-connection event stream**: a warning that only
    // renders when somebody has the cockpit open is not a warning. `stream.rs` starts its producer
    // at the first client and stops at the last — "a server nobody is watching does no work at
    // all" — and the day this exists for is the day the fleet reached 88% with nobody watching.
    //
    // **The body of that loop is `announce::watch_fleet_disk` and only the spawn is left here**
    // (SKEIN-738). Its period — five minutes, because that is `fleet_disk_usage`'s own gate — its
    // `spawn_blocking`, and its error handling were all written in this file, so the only thing that
    // could assert them was a test reading this file as text. That is
    // `announce::tests::the_server_is_what_runs_the_announcement`, and its own doc comment says
    // what it cannot do: tell whether a running server ever delivers anything. In the library the
    // same loop is driven at a period a test chooses, against a fixture fleet, and what is left
    // here is the one claim a source read is the right tool for — that something in the server
    // starts it at all.
    tokio::spawn(skein::announce::watch_fleet_disk());
    // Each box's resource signal file, which the box plugin's hooks read (SKEIN-1054).
    tokio::spawn(skein::resource_signal::watch_box_resources());
    // Each box's inbox, given back any answer skein's records hold and it lacks (SKEIN-1517).
    tokio::spawn(skein::inbox::watch_inboxes());
    // Each granted package that nothing has installed, installed: one granted just before this
    // server last stopped is otherwise never installed (SKEIN-1894).
    tokio::spawn(skein::substrate::watch_grants());
    // Each box's outbox, copied as it is filed, and each new request answered `received` or
    // `refused` (SKEIN-1517).
    tokio::spawn(skein::inbox::watch_outboxes());
    // Each running box's tools prune their own caches once a day: pnpm's store, uv's (SKEIN-1432).
    tokio::spawn(skein::fleet::watch_tool_caches());
    // What each box's own git and gh say about its clean items (a branch, merged or not, work not
    // committed or pushed), asked off the resource tick (SKEIN-1814).
    tokio::spawn(skein::fleet::tidy::watch_facts());
    // The fleet's heavy-work queue (SKEIN-1388): every 2 s, apart from the minute above.
    tokio::spawn(skein::jobs::watch_jobs(
        skein::remotejob::dispatcher(),
        // The cockpit asks the jobs list again when the queue moved, rather than every 30 s.
        || skein::stream::stale("/api/fleet/jobs"),
    ));
    // The machine port, when `$SKEIN_MACHINE_ADDR` asks for one (SKEIN-1740): pairing with another
    // machine, on a listener of its own that serves none of the cockpit's routes.
    start_machine_port(skein::config::skein_home());
    // Each paired machine's status, every ten seconds (SKEIN-1741), with or without a machine port
    // of this machine's own: a machine that only joined still looks at the ones it joined.
    start_machine_look(skein::config::skein_home());
    // The fleet's usage once an hour, and each box's own spend from it (SKEIN-1384).
    tokio::spawn(health::warm_usage());
    // The fleet's agent CLI and Rust toolchain versions (SKEIN-1372): new ones fetched and tested
    // on skein's own clock, and boxes behind a rollout restarted onto it once they are idle.
    tokio::spawn(watch_versions());
    tokio::spawn(watch_rollout_restarts());
    // Each repo's memory files, committed to their history as boxes change them, whether or not a
    // cockpit is open (SKEIN-1672).
    tokio::spawn(watch_memories());
    // Containers and cgroups no box owns: report the containers, remove the empty cgroups.
    tokio::spawn(skein::fleet::watch_unowned());
    // Keep every running box's GitHub write token ahead of its expiry.
    //
    // An App installation token lives one hour, so this refreshes on a wide margin rather than close
    // to the edge: a token that lapses does not fail loudly, it silently demotes the box to the
    // read-only credential and the next push comes back 403 with nothing to explain it. Twenty
    // minutes gives two clear misses before that happens.
    //
    // It is also the only thing that *withdraws* a token — expiry and revocation both take effect
    // here — so it runs whether or not a browser has the cockpit open, and does nothing at all
    // until a GitHub App is configured.
    tokio::spawn(async {
        let mut tick = tokio::time::interval(Duration::from_secs(20 * 60));
        loop {
            tick.tick().await;
            let _ = tokio::task::spawn_blocking(|| {
                // The board's own list, so a destroyed box is not minted for and a box skein cannot
                // currently see is simply skipped this round rather than losing its token. Skein's
                // boxes only: a sandbox skein did not place has none of this mounted, so a token
                // minted for it is written to a host directory nothing will ever read. The same
                // loop a stored or forgotten token runs (SKEIN-1278).
                for problem in refresh_every_box() {
                    eprintln!("skein: git token for {problem}");
                }
                // A token saved while GitHub could not be asked is asked about here, and its card
                // cleared or told what GitHub said (SKEIN-1239). Nothing is asked when none is.
                for said in skein::gitgate::recheck_unchecked() {
                    eprintln!("skein: {said}");
                }
                // And one GitHub turned down is asked again, one request each and less often the
                // longer it goes on refusing, so authorising it for an organisation's single
                // sign-on on GitHub clears its line without the token being pasted again
                // (SKEIN-1688). After the check above, so a token it has just turned down waits a
                // tick.
                for said in skein::gitgate::recheck_turned_down() {
                    eprintln!("skein: {said}");
                }
                // And every stored token is asked what else it can push to, so a token made for
                // "All repositories", or widened on GitHub since, is shown on its card as one.
                for said in skein::gitgate::recheck_reach() {
                    eprintln!("skein: {said}");
                }
                // And when it expires, kept on its entry as GitHub said it, so its line on the
                // identities page counts the days down without asking (SKEIN-1669).
                for said in skein::gitgate::recheck_expiry() {
                    eprintln!("skein: {said}");
                }
                // And CI on each repository's default branch: a red commit becomes one Inbox row
                // naming its jobs, and a later passing one clears it (SKEIN-1554). This tick rather
                // than a timer of its own, because it is the one that already asks GitHub.
                for said in skein::ci::watch_pass() {
                    eprintln!("skein: {said}");
                }
            })
            .await;
        }
    });
    // Bind is loopback-only by default; $SKEIN_ADDR overrides it — e.g. `SKEIN_ADDR=0.0.0.0:7878`
    // to listen on every interface (reachable at the box's tailnet IP/hostname), or a specific host
    // like `SKEIN_ADDR=<tailnet-ip>:7878`. The terminal's origin guard already trusts `*.ts.net` and
    // tailnet IPs, so either the `tailscale serve` hostname or a raw off-loopback bind works with no
    // per-host config; the tailnet is the auth boundary in both cases (see README "Remote access").
    let addr = listen_addr();
    let app = Router::new()
        .route("/", get(index))
        .route("/vendor/xterm.js", get(|| asset("xterm.min.js")))
        .route("/vendor/xterm.css", get(|| asset("xterm.min.css")))
        .route("/vendor/addon-fit.js", get(|| asset("addon-fit.min.js")))
        .route("/vendor/marked.js", get(|| asset("marked.min.js")))
        // The cockpit's own pure functions, built from `cockpit/src`. Served the same way as the
        // vendored ones because it is the same kind of thing: bytes the page needs, in the binary.
        .route("/vendor/cockpit.js", get(|| asset("cockpit.js")))
        .route("/vendor/fence.js", get(|| asset("fence.js")))
        // One route, no code per file. This is what a built bundle is served by.
        .route("/assets/*path", get(any_asset))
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
        .route(
            "/api/repo-imports",
            post(api_receive_import).layer(axum::extract::DefaultBodyLimit::disable()),
        )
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
        .route("/api/fleet/resize", post(api_fleet_resize))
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
        .route("/api/fleet/browsers", get(api_browsers))
        .route("/api/fleet/versions", get(api_versions))
        .route("/api/fleet/versions/rollout", post(api_versions_rollout))
        .route("/api/fleet/versions/clean", post(api_versions_clean))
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
        .route("/api/boxes/:name/privileged", post(api_set_box_privileged))
        // Starting one box with no mount cover, allowed or not (SKEIN-863).
        .route("/api/boxes/:name/uncovered", post(api_set_box_uncovered))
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
        .route("/api/boxes/:name/tracking", post(api_set_box_tracking))
        .route("/api/boxes/:name/identity", post(api_set_box_identity))
        .route("/api/boxes/:name/disk", post(api_set_box_disk))
        // Every box's disk ask, decided ones included, for the Inbox's "Answered today" (SKEIN-1634).
        .route("/api/fleet/disk-asks", get(api_disk_asks))
        .route("/api/boxes/:name/settings", get(api_box_settings))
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
        .route("/api/boxes/:name/destroy", post(api_destroy))
        .route(
            "/api/boxes/:name/upload",
            // Attachments (screenshots, PDFs, videos, whole folders) dwarf axum's 2 MB default body
            // cap. The handler streams the body straight into the box instead of buffering it, so the
            // cap is disabled here and enforced per-upload by UPLOAD_CAP as the bytes go past.
            post(api_upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        // The files of a folder a repo is to be started from, one a request, before the add
        // that names their ticket (SKEIN-1660). Streamed to disk, under the ticket's own limits
        // (`repos::FOLDER_MAX_BYTES`) as the bytes go past.
        .route(
            "/api/repo-folders/:ticket",
            post(api_upload_repo_folder)
                .layer(axum::extract::DefaultBodyLimit::disable())
                // A folder the add dialog gave up on, removed at once (SKEIN-1690).
                .delete(api_forget_repo_folder),
        )
        // Creating a box, for a surface that is not a terminal. The WebSocket path below still
        // works and still creates — this is beside it, not instead of it.
        .route("/api/boxes/:name/create", post(api_create_box))
        .route("/api/acts/:id", get(api_act))
        .route("/api/acts/:id/stream", get(act_stream))
        // Everything waiting on you, boxes and pull requests in one ordering.
        .route("/api/queue", get(api_queue))
        // The one reply path: any row of it answered by its short ref (SKEIN-1563).
        .route("/api/queue/:ref", post(api_queue_answer))
        .route("/api/events", get(api_events))
        // Settings -> Update (SKEIN-1037); `restart` POSTs SKEIN-1029's press, GETs the holder.
        .route("/api/update", get(api_update))
        .route("/api/update/start", post(api_update_start))
        .route("/api/update/log", get(api_update_log))
        .route("/api/update/cancel", post(api_update_cancel))
        .route("/api/update/restart", get(api_holder).post(api_restart))
        // The Update pane's Roll back and Roll forward (SKEIN-1877).
        .route("/api/update/rollback", post(api_rollback))
        .route("/api/update/seal", post(api_seal))
        .route("/api/login/:runtime/terminal", get(login_terminal))
        .route("/api/boxes/:name/terminal", get(terminal));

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
    let app = app.layer(axum::middleware::from_fn(security_headers));

    listen(app, handed, addr).await
}

/// `$SKEIN_ADDR`, or the default. An inherited socket overrides it in [`listen`], because the
/// address printed has to be the one a browser can reach.
fn listen_addr() -> String {
    std::env::var("SKEIN_ADDR")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_ADDR.into())
}

/// Take the socket and serve `app` on it for ever.
async fn listen(app: Router, handed: Result<Option<std::os::fd::RawFd>, String>, mut addr: String) {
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
    // **architecture §7's "the switch is refused" happens here** (SKEIN-962). The document had
    // said it since it was written and no code did it: `apiauth::disabled` returned a bool, the
    // `true` arm below printed a warning, and the server then served the whole API — git grants
    // included — to every box in the namespace. `apiauth::off_switch_refused` says where the
    // refusal applies and why a box cannot put the cockpit into it.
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
            // The token is printed, not just stored: this URL is how a browser gets a session, and
            // a secret nobody is shown is a secret nobody can use.
            false => match skein::apiauth::token() {
                // `expose()` — see the note on `apiauth::token`. The URL is the delivery channel.
                Ok(t) => println!("skein-server → http://{addr}/?t={}", t.expose()),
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
    let host = addr.rsplit_once(':').map(|(h, _)| h).unwrap_or(&addr);
    if !matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]") {
        println!(
            "  bound off-loopback — reachable from the network; rely on the tailnet/ACLs as the auth boundary"
        );
    }
    // Before the accept loop, so anything that has seen an answer can read what this start's
    // fleet repair came to (`health::record_start`).
    if let Err(e) = skein::health::record_start(&addr) {
        eprintln!(
            "skein-server: could not write {} in skein's home ({e}); the server runs, and whether \
             this start repaired the fleet is in the health report",
            skein::health::START_RECORD
        );
    }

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
/// The fixed head comes FIRST. `home_for` used to spell its home `skein-{what}-{pid}`, whose
/// literal cut at the first `{` is the bare stem `skein-` — a derived prefix that would match this
/// repository's own checkout path on every process that names it.
///
/// Emptied first: the name is pid-unique, not run-unique, and a recycled pid finds a crashed run's
/// leftovers.
fn scratch_dir(what: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("skein-test-server-{}-{what}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory for this test");
    dir
}

#[cfg(test)]
/// This binary's source, EVERY file of it, for the tests that read the server as text.
///
/// It was one file, and they read it with `include_str!` of that file. Re-rooting each to the one
/// file its subject lives in now would read less than it did: a check
/// that counts callers across the whole server must see a second caller in a sibling file
/// (SKEIN-1103). So the directory is read rather than a list
/// of it, and a file added later is read without anybody remembering to add it.
///
/// `main.rs` first and the rest by name. A read that finds `main.rs` alone refuses: a `!contains`
/// over too little text passes, and says nothing.
fn server_source() -> &'static str {
    static SOURCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SOURCE.get_or_init(|| server_files().into_iter().map(|(_, text)| text).collect())
}

#[cfg(test)]
/// `(file name, text)` for every `.rs` file of this binary, `main.rs` first.
fn server_files() -> Vec<(String, String)> {
    let dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/bin/skein-server"));
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".rs"))
        .collect();
    names.sort_by_key(|n| (n != "main.rs", n.clone()));
    assert!(
        names.len() > 1 && names[0] == "main.rs",
        "read {names:?} out of {} — that is not this binary's source, and every source assertion \
         made over it would be about nothing",
        dir.display()
    );
    names
        .into_iter()
        .map(|n| {
            let text = std::fs::read_to_string(dir.join(&n)).unwrap_or_else(|e| panic!("{n}: {e}"));
            (n, text)
        })
        .collect()
}

/// The startup lines below are what the server's log says when one of its own installs or repairs
/// fails. Each used to name what broke and what it costs and stop (SKEIN-752); each now ends on what
/// a person does about it. "Restart skein's server" is the step the `repairs` check gives for the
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

    /// **The probe, not installed, says to restart the server** (SKEIN-752).
    ///
    /// **What would make this fail:** the line going back to naming what broke and what it
    /// costs, and stopping there.
    #[test]
    fn an_install_that_failed_at_startup_says_the_restart_installs_it() {
        let restart = "restart skein's server, which installs it again as it starts";
        assert!(probe_not_installed("e").contains(restart));
    }

    /// **The fleet kit and the fleet repair say what runs them again** (SKEIN-752).
    ///
    /// **What would make this fail:** the fleet kit's line going back to `ensure_fleet_kit: {e}`,
    /// or the repair's no longer pointing at the restart and the Inbox's check.
    #[test]
    fn the_fleet_kit_and_the_fleet_repair_say_what_runs_them_again() {
        assert!(fleet_kit_not_written("e")
            .contains("restart skein's server, which writes it again as it starts"));
        assert!(fleet_not_healed("e").contains(
            "Restart skein's server to run this repair again; the Inbox shows it as a failed check"
        ));
    }

    /// **A watchdog that never started says how to start it** (SKEIN-752): nothing else reports
    /// it. **What would make this fail:** the line stopping at "cost a fleet rebuild" again.
    #[test]
    fn a_watchdog_that_never_started_says_how_to_start_it() {
        let thread = std::io::Error::other("Resource temporarily unavailable");
        assert!(watchdog_not_started(&thread)
            .contains("Restart skein's server to start it again; if this repeats"));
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

/// Does the cockpit only ask for routes this server serves? (SKEIN-246)
///
/// This is the check that would have caught it, and the only one that would: `cockpit/src/change.mjs`
/// built `/api/pr/:repo/:n/shape`, the router registered `/api/repos/:id/review/:number/shape`, and
/// two tests asserted the wrong string — so the suite was green while clicking "change" on a pull
/// request in `/v2` got a 404, `answer.json()` threw on the HTML body, and the catch printed the
/// stand-in "the change could not be read".
///
/// **It only became that check when the bundle went into [`scanned`].** Until then the two HTML
/// files were compared against the router and the file that carried the broken URL was not, which is
/// the hole the two string assertions were sitting in. The URL is fixed and the bundle is scanned;
/// the assertions are gone, and what asserts the URL now is the router's own table.
///
/// It lives here because the route table lives here. A test beside the page can only assert the
/// string the page already has; a test beside the router can compare the two.
#[cfg(test)]
mod cockpit_routes {
    /// Every `/api/…` path the server registers, read from its own router entries.
    ///
    /// Read out of the source rather than out of a built `Router`, because axum's `Router` will not
    /// enumerate its paths — and a list maintained by hand beside the real one is the second
    /// opinion this whole check exists to prevent.
    ///
    /// A candidate carrying `{` or `$` is not a route and is dropped. This file's own tests quote
    /// URLs, and one of them quotes the URL that 404s: without this the table below would contain
    /// the broken path, the gate would find it served, and the check would pass by having read its
    /// own fixture as a router entry. It did, once.
    fn registered(server: &str) -> Vec<&str> {
        entries(server).into_iter().map(|(path, _)| path).collect()
    }

    /// The same entries, each with the HTTP methods it registers — `("/api/x", ["get", "post"])`.
    ///
    /// **Paths alone cannot see a handler whose callers all use another verb** (SKEIN-308).
    /// `POST /api/repos/:id/review/:number/critique` is the standalone drafter, a model call. The
    /// page fetches that exact path twice and both are bare `fetch(url)` — GET, answered by
    /// `api_critique_get`, a free disk read. A path-only scan sees a served path with a caller and
    /// says nothing, so the POST handler sat reachable only by typing the URL.
    ///
    /// Read by walking each router registration to its matching paren, rather than by finding the
    /// next quote: the router spells its longer entries across several lines, and the method sits
    /// below the path.
    ///
    /// **The token is assembled rather than written**, and that is not fussiness: this scan is run
    /// over [`super::server_source`], which is every file of this binary, this test module
    /// included. Spelling the call here — in code OR in a comment — puts a registration in the
    /// text the route gates read as the router, so a fixture's path would read as served, and as
    /// a route nothing asks for.
    fn entries(server: &str) -> Vec<(&str, Vec<&str>)> {
        const VERBS: [&str; 5] = ["get", "post", "put", "delete", "patch"];
        const CALL: &str = concat!(".", "route", "(");
        let mut out = Vec::new();
        let mut at = 0usize;
        while let Some(found) = server[at..].find(CALL) {
            let open = at + found + CALL.len();
            // The whole call, by paren balance. `end` falls back to the end of the source, so a
            // call that never closes still advances the scan rather than spinning on itself.
            let mut depth = 1usize;
            let mut end = server.len();
            for (i, c) in server[open..].char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + i;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            at = end;
            let call = &server[open..end];
            // The path is the call's first string literal; the handlers are everything after it.
            let Some(quote) = call.find('"') else {
                continue;
            };
            let Some(shut) = call[quote + 1..].find('"') else {
                continue;
            };
            let path = &call[quote + 1..quote + 1 + shut];
            // A candidate carrying `{` or `$` is not a route and is dropped. This file's own tests
            // quote URLs, and one of them quotes the URL that 404s: without this the table would
            // contain the broken path, the gate would find it served, and the check would pass by
            // having read its own fixture as a router entry. It did, once.
            if !path.starts_with("/api/") || path.contains('{') || path.contains('$') {
                continue;
            }
            let handlers = &call[quote + 1 + shut..];
            let methods = VERBS
                .into_iter()
                .filter(|verb| {
                    handlers.match_indices(verb).any(|(i, _)| {
                        // A verb, not the tail of a handler's name: `get(api_critique_get)` holds
                        // the word twice and only one of them is the method.
                        handlers[i + verb.len()..].starts_with('(')
                            && !handlers[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                    })
                })
                .collect();
            out.push((path, methods));
        }
        out
    }

    /// The verb a `fetch` of the URL just scanned will actually send.
    ///
    /// `after` is everything following the URL literal — the rest of its line, and the lines below
    /// it, because the options object is written under the call. Two narrowings keep this from
    /// reading somebody else's request: the window is bounded, and it stops at the next `fetch(`,
    /// so two calls close together cannot lend each other a method.
    ///
    /// **Absent means GET**, which is `fetch`'s own rule rather than a guess — so the failure mode
    /// of a missed `method:` is this reporting a POST as a GET. That direction costs a miss; the
    /// other would cost a false accusation, and a false accusation is what gets a gate deleted.
    fn method_at(after: &str) -> &'static str {
        let rest = after.trim_start_matches(['"', '\'', '`']);
        if rest.trim_start().starts_with(')') {
            return "GET";
        }
        // Bounded by CHARS, not bytes: these files are full of em dashes and arrows, and slicing
        // one in half panics.
        let mut window: String = rest.chars().take(400).collect();
        if let Some(next) = window.find("fetch(") {
            window.truncate(next);
        }
        // The FIRST `method:` written, not the first verb of a fixed list found anywhere: a page
        // helper such as `idsSend(url, { method: "DELETE" })` is not a `fetch(`, so the window does
        // not stop at it, and a list searched in order read a DELETE followed by a POST call as a
        // POST (SKEIN-1711).
        ["POST", "PUT", "DELETE", "PATCH", "GET"]
            .into_iter()
            .filter_map(|verb| {
                [format!("method: \"{verb}\""), format!("method:\"{verb}\"")]
                    .iter()
                    .filter_map(|spelled| window.find(spelled.as_str()))
                    .min()
                    .map(|at| (at, verb))
            })
            .min()
            .map_or("GET", |(_, verb)| verb)
    }

    /// `page` with every HTML comment blanked out — same lines, same line numbers, and the code
    /// that shares a line with a comment left standing.
    ///
    /// **What makes a span safe to blank at all is that the opener is anchored where the per-line
    /// filter anchored it**: a `<!--` opens a comment only when it begins its line (after leading
    /// whitespace), which is the exact predicate SKEIN-987 shipped. The swallow SKEIN-991 was left
    /// open for — `page.innerHTML = '<!-- ' + x`, a `<!--` inside a string putting the scanner in a
    /// comment it never leaves and silently dropping every request after it — cannot open one here,
    /// because that line begins with `page`. That direction is worse than the hole being closed: one
    /// excused route against a gate gone quiet over a whole file. So the anchor is what this is
    /// built on rather than something hoped about, and the test plants that exact line into the real
    /// pages and counts.
    ///
    /// **An opener with no `-->` after it anywhere blanks its own line and nothing else** — the
    /// per-line behaviour, exactly. Running to the end of the file is the one thing this must not
    /// do, for the same reason: an unclosed `<!--` is likelier to be this scanner failing to find
    /// the closer than a page with 6,000 commented-out lines. So no input makes this see LESS than
    /// the per-line filter saw, and none makes it blank past a `-->`.
    ///
    /// Blanked rather than deleted, because the gates report the old page's line 1895 and a deleted line
    /// would move every number under it. Measured over [`scanned`]: 17 openers, all of them
    /// multi-line and all of them closed, changing 104 lines of 13,922.
    fn without_html_comments(page: &str) -> String {
        let lines: Vec<&str> = page.lines().collect();
        let mut out: Vec<String> = lines.iter().map(|l| (*l).to_string()).collect();
        let mut i = 0;
        while i < lines.len() {
            let Some(open) = opens_html_comment(lines[i]) else {
                i += 1;
                continue;
            };
            // The first `-->` at or after the opener, on its own line or a later one.
            let closed = lines.iter().enumerate().skip(i).find_map(|(j, line)| {
                let from = if j == i { open + 4 } else { 0 };
                line[from..].find("-->").map(|k| (j, from + k + 3))
            });
            match closed {
                Some((j, end)) => {
                    for (m, text) in out.iter_mut().enumerate().take(j + 1).skip(i) {
                        let from = if m == i { open } else { 0 };
                        let to = if m == j { end } else { text.len() };
                        *text = blanked(text, from, to);
                    }
                    i = j + 1;
                }
                None => {
                    out[i] = blanked(&out[i], open, out[i].len());
                    i += 1;
                }
            }
        }
        out.join("\n")
    }

    /// Where a line's HTML comment opens, if it opens one at all.
    fn opens_html_comment(line: &str) -> Option<usize> {
        let t = line.trim_start();
        t.starts_with("<!--").then(|| line.len() - t.len())
    }

    /// `line` with `from..to` replaced by as many spaces as it held characters.
    fn blanked(line: &str, from: usize, to: usize) -> String {
        format!(
            "{}{}{}",
            &line[..from],
            " ".repeat(line[from..to].chars().count()),
            &line[to..]
        )
    }

    /// `page` with every `/* … */` block comment blanked out, the same way and for the same reason
    /// [`without_html_comments`] blanks `<!--` — same lines, same line numbers, and code that shares
    /// a line with a comment left standing (SKEIN-1014).
    ///
    /// **The opener is anchored exactly where the per-line filter anchored it**: a `/*` opens a span
    /// only when it begins its line (after leading whitespace), or begins what is left of a line after
    /// a span closed on it. That is the whole answer to the swallow this was left open for. A `/*`
    /// inside a string (`"/*"`) or a regex literal (`/\/*/`) is ordinary JavaScript, and an unanchored
    /// span would open a comment there and drop every read after it; neither can begin a line, since a
    /// string begins with its quote and a regex cannot begin with `*`. The closer is the first `*/`
    /// after the opener, which is the language's own rule in both JavaScript and CSS — a comment has
    /// no escape for it.
    ///
    /// **An opener with no `*/` after it blanks its own line and nothing else**, the per-line
    /// behaviour, so no input makes this see less than the per-line filter saw. The one it cannot
    /// answer is a line of a multi-line template literal that begins with `/*` and is never closed; no
    /// page has one — every line-start opener in the scanned pages closes, the longest span is 26
    /// lines (in `cockpit.js`) — and the `<!--` span carries the same exposure.
    ///
    /// Measured over the scanned pages after the `<!--` mask: `index.html` 160 openers blanking 370
    /// lines, 210 of them interiors that do not begin with `*` and were read as code before this;
    /// `v2.html` 6 and 15 (9); `cockpit.js` 5 and 53 (0 — its interiors all begin with `*`).
    fn without_block_comments(page: &str) -> String {
        let lines: Vec<&str> = page.lines().collect();
        // Spans per line in the ORIGINAL coordinates, applied at the end right to left: `blanked`
        // counts characters, so blanking one span would move the byte offsets of the next on its line.
        let mut spans: Vec<Vec<(usize, usize)>> = vec![Vec::new(); lines.len()];
        let (mut i, mut col) = (0usize, 0usize);
        while i < lines.len() {
            let rest = &lines[i][col..];
            let t = rest.trim_start();
            if !t.starts_with("/*") {
                i += 1;
                col = 0;
                continue;
            }
            let open = col + rest.len() - t.len();
            // The first `*/` after the opener, on its own line or a later one.
            let closed = lines.iter().enumerate().skip(i).find_map(|(j, line)| {
                let from = if j == i { open + 2 } else { 0 };
                line[from..].find("*/").map(|k| (j, from + k + 2))
            });
            match closed {
                Some((j, end)) => {
                    for (m, span) in spans.iter_mut().enumerate().take(j + 1).skip(i) {
                        let from = if m == i { open } else { 0 };
                        let to = if m == j { end } else { lines[m].len() };
                        span.push((from, to));
                    }
                    // Carry on from the closer, so `*/ /* next` opens again and the result has no
                    // opener left in it — which is what makes masking twice the same as once.
                    i = j;
                    col = end;
                }
                None => {
                    spans[i].push((open, lines[i].len()));
                    i += 1;
                    col = 0;
                }
            }
        }
        lines
            .iter()
            .zip(&spans)
            .map(|(line, spans)| {
                spans
                    .iter()
                    .rev()
                    .fold((*line).to_string(), |acc, &(from, to)| {
                        blanked(&acc, from, to)
                    })
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Both comment syntaxes blanked: `<!--` first, so a `/*` inside an HTML comment is already gone.
    fn without_comments(page: &str) -> String {
        without_block_comments(&without_html_comments(page))
    }

    /// Every `/api/…` path a page can BUILD, as `(1-based line, path)` with `${…}` left standing.
    ///
    /// Two narrowings, both to keep this from reporting prose as a request. The `/api/` must open a
    /// string literal — a quote or a backtick immediately before it — and a line that starts a
    /// comment is skipped, because these files discuss routes in comments as often as they call
    /// them (`index.html` mentions `/api/repos/undefined/…` in a note about a bug that is fixed).
    ///
    /// **`<!--` is in that list, and leaving it out cost the gate both ways** (SKEIN-987). Two of
    /// the three scanned files are HTML and their comments open `<!--`, which is none of the three
    /// Rust/JS forms: the old page's line 1905 says the usage pane is "Rendered from
    /// `/api/usage`", in backticks, and that sentence read as a request to that route. The visible
    /// direction is a false accusation — with the route deleted, the missing-path gate reported
    /// three asks where the page makes two, and named a line nobody fetches from. The costly
    /// direction is the other one: `every_method_this_router_registers_has_a_caller_or_a_declared_reason`
    /// counts asks through here too, so **a prose mention was enough to make a route nothing calls
    /// read as called** — the defect SKEIN-308 wrote that gate for, inverted.
    ///
    /// **`<!--` has since left that per-line list and become a SPAN** (SKEIN-991), because the
    /// per-line form saw the line a comment opens on and not the interior of one that runs on:
    /// the old page's line 1895 named `/api/fleet/plan` in backticks, three lines inside a comment
    /// that opened at 1880, and counted as a request to it. [`without_html_comments`] blanks the
    /// whole span instead, and carries the argument about the direction that would be worse.
    /// Measured across [`scanned`]: 100 asks before, 97 after — the three it drops are prose
    /// (the old page's lines 1881 `/api/health`, 1895 `/api/fleet/plan` and 1931 `/api/update`), and all
    /// three routes are fetched for real elsewhere in the same page, so nothing became uncalled.
    ///
    /// **`/*` is a span too now** (SKEIN-1014): a block comment whose interior lines do not begin
    /// with `*` was read as code, 210 such lines in `index.html` and 9 in `v2.html`.
    /// [`without_block_comments`] blanks it and says why a `/*` inside a string cannot open one.
    /// `//` stays per line, which is all it ever is.
    fn asked_for(page: &str) -> Vec<(usize, String, &'static str)> {
        let page = without_comments(page);
        let lines: Vec<&str> = page.lines().collect();
        let mut out = Vec::new();
        for (n, line) in lines.iter().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
                continue;
            }
            let b = line.as_bytes();
            for i in 0..b.len() {
                if !matches!(b[i], b'"' | b'\'' | b'`') {
                    continue;
                }
                if line[i + 1..].starts_with("/api/") {
                    let (path, used) = url_at(&line[i + 1..]);
                    // Everything after the URL: the rest of its line, then the lines the options
                    // object is written on. Twelve is comfortably past the longest here.
                    let after = std::iter::once(&line[i + 1 + used..])
                        .chain(lines[n + 1..].iter().take(12).copied())
                        .collect::<Vec<_>>()
                        .join("\n");
                    out.push((n + 1, path, method_at(&after)));
                }
            }
        }
        out
    }

    /// One URL literal, from its first character to whatever ends it.
    ///
    /// `${…}` is copied through as a placeholder — with brace counting, or
    /// `${encodeURIComponent(name)}` ends the path at its own closing paren and every box route in
    /// the cockpit reads as unserved.
    fn url_at(rest: &str) -> (String, usize) {
        let b = rest.as_bytes();
        let mut out = String::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'$' && b.get(i + 1) == Some(&b'{') {
                let mut depth = 0usize;
                let mut j = i + 1;
                while j < b.len() {
                    match b[j] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                out.push_str("${}");
                i = j + 1;
                continue;
            }
            // A query string, a fragment, the closing quote, or anything that cannot be in a path.
            if !b[i].is_ascii()
                || matches!(
                    b[i],
                    b'"' | b'\'' | b'`' | b'?' | b'#' | b' ' | b'\t' | b',' | b')'
                )
            {
                break;
            }
            out.push(b[i] as char);
            i += 1;
        }
        // The offset it stopped at, so the caller can read what follows the URL — which is where
        // `method:` lives, and the whole of what SKEIN-308's gate needs.
        (out, i)
    }

    /// Would this route answer that ask?
    ///
    /// Segment by segment. A `:param` in the route matches anything; a `${…}` in the ask matches a
    /// `:param`, and also matches a literal — `/api/boxes/${name}/${path}` is how the settings panel
    /// posts five different box routes, and it genuinely can be any of them.
    fn serves(route: &str, asked: &str) -> bool {
        let r: Vec<&str> = route.split('/').skip(1).collect();
        let a: Vec<&str> = asked.split('/').skip(1).collect();
        if r.len() != a.len() {
            return false;
        }
        r.iter()
            .zip(a.iter())
            .all(|(rs, as_)| match as_.find("${") {
                Some(0) => true,
                Some(k) => rs.starts_with(':') || *rs == &as_[..k],
                None => rs.starts_with(':') || rs == as_,
            })
    }

    #[test]
    fn the_cockpit_never_asks_for_a_route_this_server_does_not_serve() {
        let routes = registered(super::server_source());
        assert!(
            routes.len() > 60,
            "the route scan found {} routes — it stopped reading the router, so what follows \
             proves nothing",
            routes.len()
        );
        let mut asks = 0;
        let mut missing = Vec::new();
        for (name, page) in scanned() {
            for (line, path, _) in asked_for(page) {
                asks += 1;
                if !routes.iter().any(|r| serves(r, &path)) {
                    missing.push(format!("{name}:{line} asks {path}"));
                }
            }
        }
        assert!(
            asks > 80,
            "the page scan found {asks} requests — it stopped reading the pages"
        );
        assert!(
            missing.is_empty(),
            "the cockpit asks for {} path(s) no route answers, so each is a 404 the page reports \
             as its own generic failure:\n  {}",
            missing.len(),
            missing.join("\n  ")
        );
    }

    /// Everything the browser runs, all of it scanned by both gates below.
    ///
    /// **The bundle is in this list, and that inclusion is the whole of SKEIN-246's fix.** Each page
    /// is one classic script plus `cockpit/src`, which `cockpit/build.mjs` concatenates into
    /// `src/web/vendor/cockpit.js` — so a URL built in a `cockpit/src` module is a URL the browser
    /// asks for, and one of them (`change.mjs`'s `shapeUrl`) asked `/api/pr/:repo/:n/shape`, which no
    /// router has ever registered, from the day the view shipped (`c5ddc46`, 2026-08-21) until this
    /// change. It survived because this list named only the two HTML files, and two tests asserted
    /// the broken string rather than the route table. One list, used by both gates, so the bundle
    /// cannot fall out of one of them.
    fn scanned() -> [(&'static str, &'static str); 3] {
        [
            ("src/web/next.html", include_str!("../../web/next.html")),
            (
                "src/web/vendor/cockpit.js",
                include_str!("../../web/vendor/cockpit.js"),
            ),
            (
                "src/web/vendor/fence.js",
                include_str!("../../web/vendor/fence.js"),
            ),
        ]
    }

    /// Every `/api/…` request the pages make — `(file, line, path, the verb it will send)`.
    fn every_ask() -> Vec<(&'static str, usize, String, &'static str)> {
        scanned()
            .into_iter()
            .flat_map(|(name, page)| {
                asked_for(page)
                    .into_iter()
                    .map(move |(line, path, method)| (name, line, path, method))
            })
            .collect()
    }

    /// Every `(path, method)` in `routes` that nothing in `asks` requests.
    ///
    /// Lifted out of `every_method_this_router_registers_has_a_caller_or_a_declared_reason` so a
    /// test can drive the gate's own composition over fixtures instead of a second copy of it
    /// (SKEIN-987). The thing that went wrong there was not in either scanner on its own — it was
    /// what this function does with them, and a test asserting on `asked_for` alone would not have
    /// seen a route go from unasked to asked.
    fn unasked<'a>(
        routes: &'a [(&'a str, Vec<&'a str>)],
        asks: &[(&str, usize, String, &'static str)],
    ) -> Vec<(&'a str, &'a str)> {
        routes
            .iter()
            .flat_map(|(path, methods)| methods.iter().map(move |m| (*path, *m)))
            .filter(|(path, method)| {
                !asks.iter().any(|(_, _, ask, asked_method)| {
                    asked_method.eq_ignore_ascii_case(method) && serves(path, ask)
                })
            })
            .collect()
    }

    /// **The page must not ask a verb this router does not register on that path.**
    ///
    /// The sibling of `the_cockpit_never_asks_for_a_route_this_server_does_not_serve`, one level
    /// finer. A path both sides agree on still 405s if the page POSTs where the router only took a
    /// GET, and axum answers that with a bare `Method Not Allowed` the page reports as its own
    /// generic failure — exactly the shape of SKEIN-246, which cost a working tab and a green suite.
    #[test]
    fn the_cockpit_never_asks_a_method_this_server_does_not_register() {
        let routes = entries(super::server_source());
        assert!(
            routes.len() > 60,
            "the route scan found {} entries — it stopped reading the router",
            routes.len()
        );
        let mut wrong = Vec::new();
        for (name, line, path, method) in every_ask() {
            // **A literal ending in `/` is half a URL, and this declines to judge it.**
            // The old page's grant revoke built its path by concatenation —
            // `"/api/fleet/git-grants/" + encodeURIComponent(box) + "/" + …` — so the scanner sees
            // the prefix and cannot know two segments follow. The path-only gate passes it by
            // accident, because a `:param` route matches the empty last segment; judging its
            // METHOD against that route would be a false accusation, and a false accusation is
            // what gets a gate deleted rather than fixed.
            if path.ends_with('/') {
                continue;
            }
            // Only where the PATH is served: a path nothing serves is the sibling test's failure,
            // and reporting it twice makes one bug look like two.
            if !routes.iter().any(|(route, _)| serves(route, &path)) {
                continue;
            }
            let served = routes
                .iter()
                .filter(|(route, _)| serves(route, &path))
                .any(|(_, methods)| methods.iter().any(|m| m.eq_ignore_ascii_case(method)));
            if !served {
                wrong.push(format!("{name}:{line} sends {method} to {path}"));
            }
        }
        assert!(
            wrong.is_empty(),
            "the cockpit sends {} request(s) with a method the matching route does not register, \
             so each is a 405 the page reports as its own generic failure:\n  {}",
            wrong.len(),
            wrong.join("\n  ")
        );
    }

    /// **A handler nobody calls says who is expected to call it** (SKEIN-308).
    ///
    /// The bug this exists for: `POST /api/repos/:id/review/:number/critique` is the standalone
    /// drafter and costs a model call. The page fetches that exact path twice and both are bare
    /// `fetch(url)` — GET, answered by the free disk read beside it — because the page function
    /// that was its one POST caller was deleted in `b1d2b3a`, when the summary and the review
    /// became one visit (SKEIN-263). A path-only scan sees a served path with a caller and says
    /// nothing.
    ///
    /// So: every registered `(path, method)` the pages never ask for is listed HERE, with why.
    /// Exact both ways — a new unasked surface has to be declared, and a declaration that stops
    /// being true has to be deleted, which is the half that keeps the list from becoming folklore.
    ///
    /// **This list is not a to-do.** Several of these are right: an `EventSource`, a WebSocket
    /// upgrade and an `<a href>` are not `fetch` calls and never will be. What the list buys is
    /// that each one had to be written down by somebody who knew which kind it was.
    ///
    /// A URL the page builds by CONCATENATION reads here as its literal prefix, so it counts as a
    /// caller for any route that prefix matches and its longer siblings look unasked. That is the
    /// safe direction — a spurious line in this list costs one sentence, where the other way round
    /// is a gate accusing working code — and the sibling test declines to judge those asks at all.
    #[test]
    fn every_method_this_router_registers_has_a_caller_or_a_declared_reason() {
        // (path, method, why it has no `fetch` in the pages)
        let declared: &[(&str, &str, &str)] = &[
            (
                "/api/repos/:id/ci-builds",
                "GET",
                "a repo's declared CI build output and its cap (SKEIN-1476), set by the owner \
                 through the API until the repo card has its control, SKEIN-1478",
            ),
            (
                "/api/repos/:id/ci-builds",
                "POST",
                "a repo's declared CI build output and its cap (SKEIN-1476), set by the owner \
                 through the API until the repo card has its control, SKEIN-1478",
            ),
            (
                "/api/machine/doorstep",
                "GET",
                "asked by `skein doctor` and by the host, not by a page",
            ),
            (
                "/api/acts/:id/stream",
                "GET",
                "an EventSource, not a fetch — this scanner reads fetch calls",
            ),
            (
                "/api/boxes/:name/terminal",
                "GET",
                "a WebSocket upgrade — xterm opens it, no fetch is involved",
            ),
            (
                "/api/fleet/resize",
                "POST",
                "nothing asks it and nothing may: a resize is a destroy followed by a create, and \
                 skein is inside the sandbox it would destroy (architecture §5, SKEIN-467). The \
                 button that used to post here is gone from the page and does not come back. The \
                 route stays because the post can still ARRIVE — a tab left open on an older \
                 build, a script, somebody's curl — and what should meet it is the refusal with \
                 the host lines to run, not a 404 that reads as a broken server",
            ),
            (
                "/api/login/:runtime/terminal",
                "GET",
                "a WebSocket upgrade — `src/web/next/login.js` opens it, no fetch is involved",
            ),
        ];

        let routes = entries(super::server_source());
        let asks = every_ask();
        let uncalled = unasked(&routes, &asks);

        let undeclared: Vec<String> = uncalled
            .iter()
            .filter(|(path, method)| {
                !declared
                    .iter()
                    .any(|(p, m, _)| p == path && m.eq_ignore_ascii_case(method))
            })
            .map(|(path, method)| format!("{} {path}", method.to_uppercase()))
            .collect();
        assert!(
            undeclared.is_empty(),
            "this router registers {} handler(s) no page asks for, and nothing says why:\n  {}\n\n             Either give it a caller, or add it to the list above with the reason. A handler \
             reachable only by typing its URL is not dead code in the compiler's sense, and no \
             failure will ever mention it.",
            undeclared.len(),
            undeclared.join("\n  ")
        );

        let outlived: Vec<String> = declared
            .iter()
            .filter(|(path, method, _)| {
                !uncalled
                    .iter()
                    .any(|(p, m)| p == path && method.eq_ignore_ascii_case(m))
            })
            .map(|(path, method, _)| format!("{method} {path}"))
            .collect();
        assert!(
            outlived.is_empty(),
            "these are declared as having no caller, and the pages call them now:\n  {}\n\n\
             Delete the lines. The declaration did its job.",
            outlived.join("\n  ")
        );
    }

    /// The method scan, held to the same standard as the path scan beside it: it has to see the
    /// shape the bug came in, and it must not read one request's options as another's.
    #[test]
    fn the_method_scan_tells_a_posting_fetch_from_a_plain_one() {
        // SKEIN-308 itself: two bare fetches of the drafter's path.
        let plain = "  fetch(`/api/repos/${id}/review/${n}/critique`)\n    .then(r => r.json());";
        assert_eq!(asked_for(plain)[0].2, "GET");

        let posting = "  fetch(`/api/repos/${id}/review/${n}/act`, {\n                       \x20   method: \"POST\",\n    body: JSON.stringify(x),\n  });";
        assert_eq!(asked_for(posting)[0].2, "POST");
        // Both spellings the pages actually use.
        assert_eq!(
            asked_for("  fetch(`/api/x`, {method:\"DELETE\"})")[0].2,
            "DELETE"
        );

        // A request must not borrow the POST written under it. This is the false accusation the
        // window exists to prevent, and it is the one that would get this gate deleted.
        //
        // The fixture carries a second ARGUMENT with no method in it — `{ headers: h }` — on
        // purpose. The shape with no argument at all is answered by the early `)` check and never
        // reaches the window, so a neighbour test written THAT way passes whether the guard is
        // there or not; this one fails the moment it goes.
        let neighbours = "  fetch(`/api/a`, { headers: h })\n    .then(r => r.json());\n  fetch(`/api/b`, { method: \"POST\" });";
        let seen = asked_for(neighbours);
        assert_eq!(seen[0].1, "/api/a");
        assert_eq!(
            seen[0].2, "GET",
            "a request with no method of its own borrowed the one written below it"
        );
        assert_eq!(seen[1].2, "POST");
        // A call that is not a `fetch(` does not cut the window, so a DELETE written just above a
        // POST must still read its own method rather than the POST below it (SKEIN-1711).
        let helpers = "  idsSend(`/api/x`, { method: \"DELETE\" });\n  idsSend(\"/api/y\", { method: \"POST\" });";
        let seen = asked_for(helpers);
        assert_eq!(seen[0].1, "/api/x");
        assert_eq!(
            seen[0].2, "DELETE",
            "a DELETE read the POST written below it as its own method"
        );
        assert_eq!(seen[1].2, "POST");
        // And the no-argument shape still reads as a GET, which is the SKEIN-308 case itself.
        assert_eq!(asked_for("  fetch(`/api/c`);")[0].2, "GET");

        // And the router side: one entry, both verbs, read across the lines it is written on.
        let router = format!(
            " .{}(\n \"/api/repos/:id/review/:number/critique\",\n {}(api_critique_get).{}(api_critique_draft),\n ) ",
            "route", "get", "post"
        );
        assert_eq!(
            entries(&router),
            vec![(
                "/api/repos/:id/review/:number/critique",
                vec!["get", "post"]
            )],
            "the router scan cannot see a method written under its path"
        );
    }

    /// The gate above is worth nothing if it cannot see the shape the bug came in, or cannot say
    /// where — the same discipline `tests/page_scripts.rs` holds its two scanners to.
    ///
    /// Written against the real one: `/api/pr/:repo/:n/shape` against a router that registers
    /// `/api/repos/:id/review/:number/shape`. A matcher that treated every `${…}` as a wildcard
    /// across segment boundaries would call these equal and pass the whole suite while the tab 404s.
    #[test]
    fn the_route_scan_reports_the_path_that_404d_and_names_its_line() {
        // Assembled rather than written out, and the reason is the route gates: they scan this
        // binary's whole source for the router's own call, this module included, so a fixture
        // that spells that token — or a comment that quotes it — would be read as a registration.
        // `entries`' doc says what that does.
        let router = format!(
            " .{}(\"/api/repos/:id/review/:number/shape\", get(api_pr_shape)) ",
            "route"
        );
        let router = router.as_str();
        let routes = registered(router);
        assert_eq!(routes, vec!["/api/repos/:id/review/:number/shape"]);

        let wrong =
            "  return `/api/pr/${encodeURIComponent(r.repo)}/${encodeURIComponent(n)}/shape`;";
        let found = asked_for(wrong);
        assert_eq!(found.len(), 1, "the scanner did not see the request at all");
        assert_eq!(found[0].1, "/api/pr/${}/${}/shape");
        assert!(
            !routes.iter().any(|r| serves(r, &found[0].1)),
            "the matcher accepted the URL that 404s"
        );

        let right = "  return `/api/repos/${encodeURIComponent(r.repo)}/review/${n}/shape`;";
        let found = asked_for(right);
        assert!(
            routes.iter().any(|r| serves(r, &found[0].1)),
            "the matcher rejected the URL that works, which would make this gate the thing people \
             delete"
        );

        // Prose is not a request: these files name routes in comments more often than they call
        // them, and a scanner that read those would report the bugs they describe as live.
        assert!(asked_for("  // used to send the pump to `/api/repos/undefined/x`").is_empty());
    }

    /// **A route named only in an HTML comment has no caller, and the gate has to say so**
    /// (SKEIN-987).
    ///
    /// Two of the three scanned files are HTML. `asked_for` skipped `//`, `*` and `/*` and not
    /// `<!--`, so a sentence in `src/web/index.html` explaining where a pane's data comes from —
    /// with the path in backticks, which is one of the three quotes this scanner looks for —
    /// counted as a request to that route.
    ///
    /// The false accusation is the half you can see: the missing-path gate names a line nobody
    /// fetches from. This asserts the half you cannot, and it is the worse one. A handler nothing
    /// calls is what `every_method_this_router_registers_has_a_caller_or_a_declared_reason` exists
    /// to name (SKEIN-308), and a comment mentioning its path was enough to make it read as called
    /// — so that gate went green over exactly the thing it was written to catch. Measured on
    /// master before the fix, with a route planted beside `/api/usage` and one comment line added
    /// to `index.html`: all five tests in this module passed.
    ///
    /// Driven through `unasked`, the gate's own composition, rather than through `asked_for`
    /// alone: neither scanner was wrong by itself, and an assertion on the scanner would not have
    /// watched a route go from unasked to asked.
    #[test]
    fn a_route_named_only_in_an_html_comment_still_has_no_caller() {
        // Assembled, like every other router fixture here: the route gates scan this binary's
        // whole source for the router's own call, and would read a spelled one as a registration.
        let router = format!(" .{}(\"/api/only-in-a-comment\", {}(h)) ", "route", "get");
        let routes = entries(&router);
        assert_eq!(
            routes,
            vec![("/api/only-in-a-comment", vec!["get"])],
            "the fixture router did not parse, so what follows proves nothing"
        );

        // The shape the old page's line 1905 is in: prose, the path in backticks, no fetch.
        let page = "          <!-- The pane is rendered from `/api/only-in-a-comment` rather than \
                    written here. -->";
        assert!(
            asked_for(page).is_empty(),
            "an HTML comment that only NAMES a route was read as a request to it: {:?}",
            asked_for(page)
        );

        let asks: Vec<(&str, usize, String, &'static str)> = asked_for(page)
            .into_iter()
            .map(|(line, path, method)| ("fixture.html", line, path, method))
            .collect();
        assert_eq!(
            unasked(&routes, &asks),
            vec![("/api/only-in-a-comment", "get")],
            "a route nothing calls read as called, because a comment names it — the defect \
             SKEIN-308's gate exists to catch, inverted: the gate goes green over a handler \
             reachable only by typing its URL"
        );
    }

    /// **And the same for a route named on a comment's INTERIOR line** (SKEIN-991).
    ///
    /// The half SKEIN-987 left: its filter was per line, so it saw the line a comment opens on and
    /// not the lines under it. The old page's line 1895 names `/api/fleet/plan` in backticks
    /// inside a comment that opened at 1880, and it counted as a request — so the sentence above
    /// about a handler reachable only by typing its URL was still true, one line further down.
    ///
    /// The four shapes are asserted together because three of them are the reason this was left
    /// alone rather than fixed, and a fix that closed the first and opened any of the others would
    /// be worse than what it replaced: code after a comment that closes on its own line, code under
    /// a comment that is never closed, and code under a `<!--` that is inside a string. The last is
    /// asserted twice — once on a fixture, and once by planting that line into the real pages and
    /// counting, because the fixture is small enough to have no `-->` after it and the danger only
    /// exists where there is one.
    #[test]
    fn a_route_named_inside_a_multi_line_html_comment_still_has_no_caller() {
        // Assembled, like every other router fixture here: the route gates scan this binary's
        // whole source for the router's own call, and would read a spelled one as a registration.
        let router = format!(
            " .{}(\"/api/only-in-a-comments-interior\", {}(h)) ",
            "route", "get"
        );
        let routes = entries(&router);
        assert_eq!(
            routes,
            vec![("/api/only-in-a-comments-interior", vec!["get"])],
            "the fixture router did not parse, so what follows proves nothing"
        );

        // The shape the old page's line 1895 is in: the route named in backticks, two lines under
        // the `<!--` that opened the comment.
        let page = [
            "        <!-- Where the fleet pane's two sentences come from:",
            "             the line to run on the host is `/api/only-in-a-comments-interior`,",
            "             rendered verbatim rather than rebuilt here. -->",
        ]
        .join("\n");
        let page = page.as_str();
        assert!(
            asked_for(page).is_empty(),
            "a route named on a line INSIDE an HTML comment was read as a request to it: {:?}",
            asked_for(page)
        );
        let asks: Vec<(&str, usize, String, &'static str)> = asked_for(page)
            .into_iter()
            .map(|(line, path, method)| ("fixture.html", line, path, method))
            .collect();
        assert_eq!(
            unasked(&routes, &asks),
            vec![("/api/only-in-a-comments-interior", "get")],
            "a route nothing calls read as called, because a comment's interior line names it — \
             SKEIN-987's defect one line further down"
        );

        // And the three directions that must NOT change, each with what it costs if it does.
        let seen = |page: &str| -> Vec<String> {
            asked_for(page).into_iter().map(|(_, p, _)| p).collect()
        };
        assert_eq!(
            seen("  <!-- the old pane is gone --> fetch(\"/api/after-a-closed-comment\");"),
            vec!["/api/after-a-closed-comment"],
            "a comment that opens and closes on one line hid the code written after it, which the \
             per-line filter this replaces did too — the whole line went"
        );
        assert_eq!(
            seen("  <!-- this comment is never closed\n  fetch(\"/api/after-an-unclosed-comment\");"),
            vec!["/api/after-an-unclosed-comment"],
            "an unclosed `<!--` swallowed the rest of the page: every request after it stops being \
             counted, this gate goes green over anything, and \
             every_method_this_router_registers_has_a_caller_or_a_declared_reason accuses routes \
             the page does call"
        );
        assert_eq!(
            seen("  page.innerHTML = '<!-- ' + x;\n  fetch(\"/api/after-a-string\");"),
            vec!["/api/after-a-string"],
            "a `<!--` inside a JavaScript string opened a comment — the swallow above, reachable \
             from a line of ordinary code"
        );

        // The same string, planted into the real pages, and measured on the MASK rather than on
        // the request count — which is not a preference.
        //
        // **A stray opener could not cost this gate a request on the pages it was written against,
        // so a count would prove nothing.** Measured then, on the old page and `/v2` (both gone at
        // the swap): every closer sat above the first request. Written as a request count this
        // passed against a scanner that treated `<!--` anywhere on a line as an opener, which is
        // the exact defect it is here for. So the property itself is asserted, one level down: a
        // `<!--` inside a string must not blank a line that was not already blank.
        let blanked_lines = |text: &str| -> usize {
            let masked = without_html_comments(text);
            text.lines()
                .zip(masked.lines())
                .filter(|(raw, cooked)| raw != cooked)
                .count()
        };
        // Since the swap (SKEIN-1734) no scanned page holds a `-->` at all: `next.html`'s shell
        // comments are its include lines, which the build replaces. So each page gets one real
        // comment closed at its END, which gives a stray opener the whole page to run to.
        for (name, page) in scanned() {
            let page = format!("{page}\n<!-- a comment that closes -->\n");
            assert_eq!(
                blanked_lines(&format!("  page.innerHTML = '<!-- ' + x;\n{page}")),
                blanked_lines(&page),
                "{name}: one `<!--` inside a string blanked lines that are not comments, and every \
                 request among them stops being counted"
            );
        }
    }

    /// **And a route named on the interior of a `/* … */` block comment** (SKEIN-1014).
    ///
    /// The same hole one comment syntax down: `/*` was per line, so an interior line that does not
    /// begin with `*` read as code. Asserted with the four directions a `/*` span could get wrong,
    /// and two of them are the reason it was left open: a `/*` inside a string and one inside a
    /// regex literal, each with a `*/` after it so a span that opened there would have somewhere
    /// to run to. Then planted into the real pages and measured on the mask, for the reason
    /// [`a_route_named_inside_a_multi_line_html_comment_still_has_no_caller`] gives: no page puts a
    /// request where a stray opener would reach it only by accident, so a request count proves
    /// nothing about the anchor.
    ///
    /// **What would make this fail:** dropping [`without_block_comments`] from [`asked_for`] (the
    /// fixture's interior line is read as a request), or letting a `/*` open anywhere on a line
    /// rather than only at its start (the string and regex rows, and the planted pages, blank the
    /// code after them).
    #[test]
    fn a_route_named_inside_a_multi_line_block_comment_still_has_no_caller() {
        let router = format!(
            " .{}(\"/api/only-in-a-block-comment\", {}(h)) ",
            "route", "get"
        );
        let routes = entries(&router);
        assert_eq!(
            routes,
            vec![("/api/only-in-a-block-comment", vec!["get"])],
            "the fixture router did not parse, so what follows proves nothing"
        );

        // The shape the old page's line 502 is in: an interior line that does not begin with `*`.
        let page = [
            "  /* The old pane polled on every tick:",
            "     fetch(\"/api/only-in-a-block-comment\") — which is why it is gone. */",
        ]
        .join("\n");
        let page = page.as_str();
        assert!(
            asked_for(page).is_empty(),
            "a route named on a line INSIDE a block comment was read as a request to it: {:?}",
            asked_for(page)
        );
        let asks: Vec<(&str, usize, String, &'static str)> = asked_for(page)
            .into_iter()
            .map(|(line, path, method)| ("fixture.html", line, path, method))
            .collect();
        assert_eq!(
            unasked(&routes, &asks),
            vec![("/api/only-in-a-block-comment", "get")],
            "a route nothing calls read as called, because a block comment's interior names it"
        );

        let seen = |page: &str| -> Vec<String> {
            asked_for(page).into_iter().map(|(_, p, _)| p).collect()
        };
        for (what, page, path) in [
            (
                "code after a block comment that closes on its own line",
                "  /* the old pane */ fetch(\"/api/after-a-closed-comment\");",
                "/api/after-a-closed-comment",
            ),
            (
                "code under a block comment that is never closed",
                "  /* this comment is never closed\n  fetch(\"/api/after-an-unclosed-comment\");",
                "/api/after-an-unclosed-comment",
            ),
            (
                "code after a `/*` inside a string",
                "  const s = \"/*\";\n  fetch(\"/api/after-a-string\");\n  /* a closer to run to */",
                "/api/after-a-string",
            ),
            (
                "code after a `/*` inside a regex literal",
                "  const re = /\\/*/;\n  fetch(\"/api/after-a-regex\");\n  /* a closer to run to */",
                "/api/after-a-regex",
            ),
        ] {
            assert_eq!(
                seen(page),
                vec![path],
                "{what}: a request the page makes stopped being counted, so this gate goes quiet \
                 over it and the router gate accuses a route the page does call"
            );
        }

        // Planted into the real pages, and measured on the mask: neither plant may blank a line
        // that was not already blank.
        let blanked_lines = |text: &str| -> usize {
            let masked = without_comments(text);
            text.lines()
                .zip(masked.lines())
                .filter(|(raw, cooked)| raw != cooked)
                .count()
        };
        let mut plantable = 0;
        for (name, page) in scanned() {
            if !page.contains("*/") {
                continue;
            }
            plantable += 1;
            let before = blanked_lines(page);
            for plant in ["  const s = \"/*\";", "  const re = /\\/*/;"] {
                assert_eq!(
                    blanked_lines(&format!("{plant}\n{page}")),
                    before,
                    "{name}: `{plant}` opened a block comment, and every request it blanked stops \
                     being counted"
                );
            }
            // The idempotence the two masks lean on: nothing either leaves can open a comment.
            let masked = without_comments(page);
            assert_eq!(
                without_comments(&masked),
                masked,
                "{name}: masking twice is not masking once"
            );
        }
        assert!(
            plantable > 0,
            "no page holds a `*/` at all, so a stray opener has nowhere to run to and the counts \
             above would be equal whatever this scanner did"
        );
    }
}
