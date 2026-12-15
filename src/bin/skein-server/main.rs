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
