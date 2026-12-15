//! `cargo test` runs the suites that prove the **page**, not only the ones that prove the API.
//!
//! The files under `tests/ui/` were the only thing checking the cockpit, and nothing ran them.
//! They rotted, and while they were rotting the main board shipped **blank** for 160 commits: two
//! top-level `slug` declarations collided, the browser abandoned the whole inline script, and every
//! Rust test stayed green throughout (SKEIN-110). By the time anyone ran them again, four crashed on
//! functions that had moved, two had fixtures describing a data path that had been rewritten
//! underneath them, and one was failing on a real product race nobody had seen (SKEIN-116).
//!
//! So the point of this file is not the assertions — every suite carries its own. It is that they
//! are **invoked**, by the command people already run.
//!
//! # Two tiers, because they cost different things
//!
//! **The node suites** need `node` and nothing else. `node` is already a hard requirement of
//! `cargo test` here — `cockpit::tests::the_cockpit_bundle_is_not_stale` shells out to it — so these
//! run every time and a failure is a failure.
//!
//! **The browser suites** need Playwright's chromium and its system libraries, roughly 150 MB, which
//! is not a reasonable thing to demand of somebody building skein. They run when it is installed and
//! are skipped when it is not.
//!
//! # The skip was right for a person and wrong for CI
//!
//! Those are different questions and for a long time they had one answer. A contributor should not
//! need a 150 MB download to run `cargo test`; **CI should**, and did not — `.github/workflows/ci.yml`
//! named neither playwright nor chromium, so [`chromium_ready`] answered `false` on every run this
//! repository has ever had and the whole browser tier was skipped, the two largest included
//! (SKEIN-567). The intent stated below — that a dead page cannot pass every other check — therefore
//! held for the node tier alone, which is the half that does not open a page.
//!
//! CI installs it now, and the cost is the download rather than the run: cached, the whole browser
//! tier is about a minute (measured at `9d8ab710`, 2026-09-07: 61.3s with four lanes, 62.3s with
//! eleven — `review.mjs` is the floor and the lanes are already past it).
//!
//! **And the guard itself now lives in `tests/common/mod.rs`, beside the list that declares it**
//! (SKEIN-899). `common::REQUIREMENTS` says this binary needs `chromium`, and anything that probes
//! that name the way `have()` does — `command -v chromium` — asks a question Playwright's browser
//! can never answer `yes` to, since it is kept in a cache of its own and never put on PATH. So the
//! declared requirement and the real one disagreed exactly on the machine that has the browser, and
//! the tier stayed report-only there. `chromium` means `common::chromium_ready()`, the same way
//! `bwrap` in that list has always meant `common::bwrap_works()` rather than a binary on PATH.
//! `tools/noskip-check.py` reads both of those probes out of `tests/common/mod.rs` and asks the
//! machine what they ask, so this binary is now scoped BLOCKING wherever the browser is installed
//! and a skip in it fails the build (SKEIN-907).
//!
//! **That meaning is carried by the declaration itself** (SKEIN-915). It used to be carried by the
//! probe's NAME beginning with the tool's, which is a rule that can only see what is there: deleting
//! `chromium_ready` and inlining its command here would have left `chromium` a name no different
//! from `jq`, probed with `command -v`, and scoped this binary report-only again with nothing able
//! to go red. `common::CHROMIUM` is a `common::Tool` whose `probe` field IS that function, so the
//! deletion does not compile.
//!
//! That second sentence was bent around a scanner for a while (SKEIN-908): `tests/platform_gates.rs`
//! read a test file's raw TEXT for the bwrap probe's name, so naming it here — in prose, about the
//! other capability, in a binary that needs no namespace at all — made the gate demand that this
//! file declare `bwrap`. The workaround was to describe that probe instead of naming it, and the
//! sentence then said something slightly other than what it meant. That scanner cuts comments now,
//! so this says the plain thing.
//!
//! # The skip is stated, not silent
//!
//! A skipped check that says nothing is the failure mode this whole file exists because of. `cargo
//! test` hides stdout for a passing test, so a skip printed there is a skip nobody reads — which is
//! how a whole directory of them went unrun. Instead the browser tier is **one test whose name is
//! the report**: it passes either way, and the run says which happened, in the list of test names
//! everybody already looks at. `tests/ui/README.md` has the setup.

mod common;

use common::{chromium_missing, chromium_why_not, skip};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Needs only node. `lift.mjs` is absent on purpose — it is the shared helper the others import,
/// not a suite, and running it asserts nothing.
const NODE_SUITES: [&str; 12] = [
    "attach",
    // Where `serverBinary()` builds when a suite is run by hand: in a linked worktree, the main
    // checkout's shared `.target` as `tools/gates.sh --build-env` says, never `<worktree>/target`
    // (SKEIN-1810).
    "buildtarget",
    // The arrival of the close code `panecover.mjs` reads. It drives one terminal socket by hand,
    // because the condition — a frame landing after the pump stopped reading, at a client that has
    // not drained its own receive queue — is not something a page can be asked to do (SKEIN-746).
    "closecode",
    "gitgate",
    // The harness's own two escape hatches, and the two pins they escape. Here rather than in the
    // browser tier because it drives `skein-server` over HTTP and opens no page — and because the
    // thing it guards, `harness/server.mjs`, is what every suite in BOTH lists starts its server
    // with (SKEIN-624).
    "hatches",
    // The leak check reading `/proc`, which needs no page either — and which starts a process that
    // looks exactly like a leaked one for as long as it takes to ask about it (SKEIN-687).
    "leakcheck",
    "loginban",
    // The same hand-driven terminal socket as `closecode`, for the opposite half of the same loop:
    // a client that reads everything and writes more input than the child is consuming, proving the
    // pane keeps saying what its command says (SKEIN-750).
    "ptystall",
    // `serverBinary()` refusing a `$SKEIN_SERVER_BIN` older than a page it embeds — a hole only the
    // by-hand loop had, since this suite's own `env!("CARGO_BIN_EXE_skein-server")` is always fresh
    // (SKEIN-887).
    "stalebin",
    "stream",
    "substrate",
    "tabs",
];

/// Needs Playwright's chromium as well.
const BROWSER_SUITES: [&str; 33] = [
    // Adding a private repository from /next's add dialog with the token an identity holds, reused
    // by id after GitHub's push check and cloned through it from a private host; the identities
    // page asking GitHub before it stores a token; and no response, page or log carrying a token
    // (SKEIN-1231, SKEIN-1338).
    "addtoken",
    // A box's question in the Inbox at /next: its text and its offered answers shown as plain
    // text, and each answer, typed line and dismissal reaching the box's inbox and Answered today
    // (SKEIN-1061, SKEIN-1634); a typed line on a question that offered options too (SKEIN-1466).
    "asks",
    // A box's ask for a bigger disk allowance, approved in the Inbox at /next: the reason as plain
    // text, the allowance raised at once, the box's inbox told, and the decision under Answered
    // today (SKEIN-1425, SKEIN-1634).
    "diskask",
    // What /next says when a request fails or takes a while: the server's reason on a Fleet
    // setting's row and on an Inbox item, Files and a box's settings saying they are asking, an
    // answer and Stop that cannot send twice, a refused New box that opens nothing, a box setting
    // saved alone with its refusal or warning on its row, and a refused update in a notice that
    // stays (SKEIN-1299, 1265, 1296, 1266). Here because each claim is what a person sees after a
    // real click.
    "feedback",
    // A write request answered twice from /next's Inbox: the server's own refusal said on the item,
    // and the item redrawn at once with nothing left to press (SKEIN-1034, SKEIN-1769).
    "gitqrefused",
    // The heavy jobs on /next's Fleet page and the owner's Cancel and Stop: a waiting job taken out
    // of the real queue and a running one killed, each wrapper saying the owner stopped it
    // (SKEIN-1422). Here because the claim is a click and what the agent's wrapper then says.
    "jobs",
    // The new cockpit at /next: the rail with the fixture's boxes under their repos, quiet repos
    // and the stopped box folded, a box opened in a tab with a terminal that works both ways over
    // the real terminal route, the tab keys from inside it, the palette, and a reload that keeps
    // the tabs (SKEIN-1587).
    "next",
    // The Fleet page at /next: every box with its CPU, memory and disk, the heavy jobs running,
    // waiting with a rough start, and finished, Stop, the By repo order, and the rail's CPU gauge
    // drawn from the cores in use now (SKEIN-1594, SKEIN-1588).
    "next-fleet",
    // Settings → Cost at /next: one chosen day, week, month or all time asked of `/api/usage` and
    // every figure drawn from that answer, the owner's own week, the chart and the days as the
    // picker, a late answer for an old choice not drawn, Refresh, and a failed answer said
    // (SKEIN-1623); and, in a second browser against the real server's reading of the fixture's
    // transcripts, Refresh reading again on every press, skein's own call by its call site, the
    // age of a stored reading, and no figure before a first read (SKEIN-837, SKEIN-847).
    "next-cost",
    // A box at /next: the Agent and the Shell as two real terminals over the terminal route, Files
    // of the whole box from its own root, the Transcript's tail, the box's standing rules with
    // their count, its settings beside them saved one at a time with when each applies, and the
    // header saying starting, failed, compacting and not reporting (SKEIN-1593, SKEIN-1629).
    "next-box",
    // The Inbox at /next: the question and the package in the server's order, the selected one in
    // the box's words with what led up to it read from its transcript, an answer pressed and in
    // the box's inbox, a key that denies, the item as a panel over the list in a narrow window, and
    // the calm page with what was answered today (SKEIN-1589).
    "next-inbox",
    // The cockpit at a phone's, a laptop's and a desktop's width (390, 1280, 1600px), measured as
    // rectangles and hit tests: the rail and the tab strip at 390 with no sideways scroll and every
    // tab a full row tall, a box's header with Restart and its settings with Stop and Delete on
    // screen, and an Inbox item as a panel over the list on a phone, beside it on a laptop
    // (SKEIN-1789, SKEIN-1597).
    "next-layout",
    // A repo at /next: its page with only its own boxes and what each has not pushed, its settings
    // saved alone with when each applies and a restart for the boxes still on old caches, Remove
    // armed only by the typed name and refused by the real route without it, and the add dialog
    // listing an identity's repos, adding one, and carrying on after a failed clone without making
    // the repository twice (SKEIN-1604, SKEIN-1603); and a repo that lives only on this machine
    // added through the real route: its master copy's guards, the same name refused in the route's
    // words, a one-time copy the server records, and two adds in a row each sent once (SKEIN-1674,
    // SKEIN-1696).
    "next-repo",
    // Move to another machine at /next, between two real servers: the To list with Holds-off
    // greyed, what goes with sizes, a paired machine as far as the check, the wait for an agent
    // mid-turn before the move by file, the sealed file downloaded, Cancel bringing a repo back,
    // and the import on the other machine refusing a wrong passphrase (SKEIN-1750).
    "next-move",
    // Settings → GitHub identities at /next: one identity open at a time with a filter, a token's
    // repos searched and paged, a tick sent without a token and the last one refused, Replace
    // keeping the ticks with nothing typed left on the page, an organisation's refusal named,
    // Remove listing the boxes that lose push before the real route removes it, a token added, the
    // probe, each repo's identity, a box's access ended (SKEIN-1602), and a standing grant for a
    // pair of repos withdrawn alone (SKEIN-1702).
    "next-identities",
    // The GitHub App set up from the identities page at /next against a fake GitHub that checks
    // every JWT: a key that is not the App's refused with nothing kept, the right one read from its
    // file and set up under the open identity with the key nowhere on the page, and the App's line
    // giving its install link and noticing the install without a reload (SKEIN-1683).
    "next-appsetup",
    // The mailbox at /next, read only: opened from the palette, every message newest first across
    // the store and a box's own inbox, skein's deliveries told apart from a box's unchecked claim,
    // a recipient that is gone, nothing that sends, a new message seen without asking, a failed
    // read said, and no reading after it closes (SKEIN-1726).
    "next-mailbox",
    // First run at /next: five steps ticked from the server's own readings, an identity made with
    // who it commits as, the App put under it, and the GitHub step moving on by itself once a fake
    // GitHub lists an installation, asked only while that step is on screen (SKEIN-1606).
    "next-firstrun",
    // A repo's memory files at /next: only that repo's files, one opened with its history, a box's
    // change seen, an edit and a delete landing in the store's file as the owner's commits, a
    // changed file not overwritten, a deleted one put back, the delete confirmed in the page, a late
    // answer for another repo not drawn, and a name that leaves the directory refused (SKEIN-1648).
    "next-memories",
    // Settings → Fleet at /next: the sandbox's measured size and the host line from the plan, each
    // setting saved alone into the real config.json and the rest left as it was, a 0 day count kept,
    // a refused browser limit said, Apply waiting for a save on its way, the plugin switch's own
    // sentence, and a reload that comes back to the page (SKEIN-1729); a pairing code opened, a
    // refused pairing, a machine listed, and Forget asked in the page, kept, then done, with the
    // record and secret gone from disk (SKEIN-1740, SKEIN-1767).
    "next-fleetset",
    // Work tracking at /next: a connection added with its token through the real route and the
    // token not left on the page, a card saved whole, a repo's connection and Plane project saved
    // alone, Remove refused in the card while a repo chooses it, Forget asked first, and Wire up in
    // a box's settings minting through its own route and offering the agent's restart (SKEIN-1723).
    "next-tracking",
    // A first run on a machine with nothing on it, at /next: the walk opens, a pasted URL is added
    // from the add dialog with its first box started by the same press, for real, and no fleet is
    // created or sized; the box's Agent terminal attaches and its home is the fixture's (SKEIN-627,
    // SKEIN-1310). The walk's own steps are next-firstrun's.
    "onboarding",
    // /next open at an address skein refuses its sockets to, made a second origin for the same
    // server by chromium's resolver: the refusal read as the page's origin and not a dropped
    // connection, the setting and this page's host named, no tries of its own, Try again offered,
    // and nothing run on the refused socket (SKEIN-1822).
    "origin",
    "panecover",
    // Popups at /next with a box terminal behind them: a paste or a copy in a dialog's field or the
    // rail filter stays in that field, the terminal's own paste and OSC 52 copy still work, each
    // dialog closes on its backdrop and Escape while the sign-in does not, and the Inbox keeps a
    // typed answer across a refresh (SKEIN-1246, SKEIN-1261). What /next does not do yet is said
    // in the run, not checked (SKEIN-1773).
    "popups",
    // What a pane on /next does after skein REFUSES it a terminal: whether the refusal is
    // uncovered, and whether it comes back with nobody clicking anything (SKEIN-702, SKEIN-1730). Here rather than in the node tier because the whole claim is about pixels — it
    // asks `elementFromPoint` over every written row, since a sentence in the DOM under an opaque
    // card is the exact defect — and because the recovery it measures arrives on the page's own
    // `EventSource`.
    "recovery",
    // A fleet that does not own its volume: the banner, the confirmation, a stale owner refused,
    // and a take-over that brings the cockpit back (SKEIN-1539).
    "fence",
    // "Restart on new build" against a real doorway: an old build running, a new one installed, one
    // click, and the same page served by the new build; and a server with no doorway, which is
    // told so rather than sent anything (SKEIN-1029).
    "restart",
    // The cockpit at /next walked against the real server with nothing faked between them: a box
    // found in the rail, its Files over the real whole-box listing and its Transcript from a real
    // record, Settings → Fleet's per-box ceiling, the API gate, and the rail's gauges.
    "smoke",
    // Shift+Enter in a box's terminal at /next: a newline for the Agent tab, Enter still
    // submitting, and the Shell tab unchanged (SKEIN-1765) — read off the socket for a real
    // keypress, because xterm asks a key handler about keypress as well as keydown (SKEIN-1243).
    "termkeys",
    // Searching a box's transcript from its Transcript view: the pinned row, whose words, every
    // session, a result older than the loaded window and one in another session opened at the
    // message with the match marked, Escape, a phone's width — and ⌘F / Ctrl+F from the board, the
    // box's terminal (which is sent no ^F) and nowhere a box is not open (SKEIN-1323).
    "txsearch",
    "updatepane",
    // The Update pane once its log has gone quiet: the no-progress notice, and a Cancel that stops
    // a real tmux session on the fixture's own socket and leaves its namesake alone (SKEIN-1037).
    "updatestall",
];

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Run one suite. `None` when node itself could not be started.
///
/// A suite that fails gets one line more than it printed, **last**, so [`tail`] keeps it: how it
/// ended and after how long ([`ending`]).
fn run(suite: &str) -> Option<(bool, String)> {
    let started = Instant::now();
    let out = Command::new("node")
        .arg(format!("tests/ui/{suite}.mjs"))
        // The `skein-server` this `cargo test` has already built — compiling this test file is what
        // forces cargo to build it (`env!` would not resolve otherwise), so the path exists before
        // any suite runs. Handing it over is what stops the browser suites running `cargo build`
        // themselves: a second cargo inside this one re-takes the build-directory lock — shared, on
        // a busy box, with every other build — and re-walks the dependency graph, and that stall
        // plus burst of load right as the suites' timeouts start ticking is what made review.mjs
        // fail its ownership check about one workspace run in four, never standalone (SKEIN-119).
        // Run by hand, `node tests/ui/<suite>.mjs` has no such variable and builds for itself.
        .env(
            "SKEIN_SERVER_BIN",
            common::skein_server_for_the_browser_suites(),
        )
        .current_dir(repo())
        .output()
        .ok()?;
    let mut said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        if !said.is_empty() && !said.ends_with('\n') {
            said.push('\n');
        }
        said.push_str(&ending(suite, out.status, started.elapsed()));
    }
    Some((out.status.success(), said))
}

/// How a failed suite ended, and after how long — the line that tells a timeout from an assertion.
///
/// **This runner sets no time limit, and never has** (SKEIN-325). A full `cargo test` once reported
/// the node tier failed with the binary `finished in 120.12s`, beside a passing run of 128.29s, and
/// that was read as a 120-second deadline. There was none to find, in this file or under `tests/ui/`
/// at the time or since; the figure was the binary's wall clock, set by the browser tier running
/// beside it, and the failing suite's own words were lost to a filtered pipe. The limits that do
/// exist are a suite's own, and each one names itself and its figure where it fires:
/// `CHECK_DEADLINE_MS` in `tests/ui/harness/browser.mjs` says `still waiting after 300s`.
///
/// So the line says how long THIS suite ran and how it stopped. An exit code is the suite's own
/// verdict; a signal means something outside it ended it, since nothing here kills a suite.
fn ending(suite: &str, status: ExitStatus, took: Duration) -> String {
    use std::os::unix::process::ExitStatusExt;
    let how = match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited {code}"),
        (None, Some(signal)) => format!(
            "was killed by signal {signal}, which this runner never sends: it sets no time limit"
        ),
        (None, None) => format!("ended with {status}"),
    };
    format!(
        "── tests/ui/{suite}.mjs {how} after {:.1}s ──",
        took.as_secs_f64()
    )
}

/// **A failed suite says how it ended and after how long, at the end, where [`tail`] keeps it**
/// (SKEIN-325).
///
/// Real statuses, from a shell that exits and one that kills itself, through [`ending`]; and the
/// wiring, through [`run`] itself, on a suite name no file has, which node refuses with exit 1.
///
/// # What makes it fail
///
/// - dropping the elapsed time, or reading a signal as an exit code: the first two assertions.
/// - [`run`] no longer appending the line, or prepending it (a long failure's head is what
///   [`tail`] cuts): the last assertion, which reads the LAST line.
#[test]
fn a_failed_suite_says_how_it_ended_and_after_how_long() {
    let status = |script: &str| {
        Command::new("sh")
            .args(["-c", script])
            .status()
            .expect("sh runs")
    };
    let exited = ending("x", status("exit 3"), Duration::from_millis(12_340));
    assert_eq!(exited, "── tests/ui/x.mjs exited 3 after 12.3s ──");
    let killed = ending("x", status("kill -9 $$"), Duration::from_secs(120));
    assert!(
        killed.starts_with("── tests/ui/x.mjs was killed by signal 9,")
            && killed.contains("after 120.0s"),
        "{killed}"
    );

    let Some((ok, said)) = run("zz-no-such-suite") else {
        return skip("no node on this machine, so a suite cannot be run");
    };
    assert!(!ok, "node ran a suite that is not there:\n{said}");
    let last = said.lines().last().unwrap_or_default();
    assert!(
        last.starts_with("── tests/ui/zz-no-such-suite.mjs exited 1 after "),
        "the last line of a failed suite's output does not say how it ended: {last:?}\n\n{said}"
    );
}

/// How many suites may be in flight at once — across BOTH tiers, not in each.
///
/// Bounded, not "start all of them". A node suite is a node process; a browser suite is a chromium
/// and a `skein-server` besides. SKEIN-119 is the reason for the bound — what made `review.mjs`
/// fail about one workspace run in four was a *burst* of load arriving while the suite's own
/// timeouts were ticking — and it is an argument about the burst, not about running one at a time:
/// the whole node tier started at once on four cores is that burst, a lane per core on an
/// eleven-core box is not.
///
/// `SKEIN_UI_LANES=1` puts it back to one at a time. That is how the "before" half of the
/// measurement on [`run_all`] was taken, and it is the first thing to try when a suite fails only
/// ever in a full run and never on its own.
fn lanes() -> usize {
    std::env::var("SKEIN_UI_LANES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
        .max(1)
}

/// **One budget for the two tiers, because they run at the same time** (SKEIN-1270).
///
/// The node tier and the browser tier are separate `#[test]`s in one binary, and `cargo test` runs
/// a binary's tests on as many threads as there are cores. So each tier used to size its own pool
/// at [`lanes`], and the two pools ran side by side: on a four-core runner, a lane per core of node
/// processes PLUS a lane per core of chromium-and-server, twice the bound SKEIN-119 set — and the
/// coverage job ran the same thing instrumented. That is the shape of every load flake this suite
/// has had (SKEIN-657, SKEIN-716, SKEIN-751, SKEIN-1028, SKEIN-1219, SKEIN-1223, SKEIN-1230): a
/// timeout that is generous on its own and is not under double load.
///
/// So a lane is a permit taken from this one pool, and a tier's workers wait for one. Each tier
/// still starts as many workers as [`lanes`] allows, so either can use every lane while the other
/// is idle or finished; together they never hold more than the budget.
///
/// **What it costs, measured** on 2026-10-22 against `f54f252`, on an 11-core box with nothing
/// else of this repository's running (each run under the lanes' shared lock), whole binary:
///
/// ```text
///                     each tier its own pool    one pool for both
/// default lanes             84.3s                    84.8s
/// SKEIN_UI_LANES=4          91.9s                   116.7s
/// ```
///
/// The four-lane row is the four-core runner's shape, and on this box it is a cost: a lane per core
/// per tier was eight processes on eleven idle cores. On four cores the same eight were twice the
/// machine, which is the load the bound exists to take away, so there the trade is time for the
/// flakes. Starting `review.mjs` first was tried, and bought nothing (123.3s).
struct Lanes {
    free: Mutex<usize>,
    freed: Condvar,
}

/// A lane held for one suite, given back when it is dropped — so a suite that panics returns its
/// lane too, and the other tier does not wait for ever on a permit nobody holds.
struct Lane<'a>(&'a Lanes);

impl Lanes {
    fn new(size: usize) -> Self {
        Lanes {
            free: Mutex::new(size.max(1)),
            freed: Condvar::new(),
        }
    }

    fn take(&self) -> Lane<'_> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.freed.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Lane(self)
    }
}

impl Drop for Lane<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.freed.notify_one();
    }
}

/// The pool both tiers draw from.
fn shared_lanes() -> &'static Lanes {
    static LANES: OnceLock<Lanes> = OnceLock::new();
    LANES.get_or_init(|| Lanes::new(lanes()))
}

/// Every suite, run in lanes from [`shared_lanes`], with the ones that failed reported in list
/// order.
///
/// `None` when node itself could not be started.
///
/// # Why they may be concurrent
///
/// Nothing is shared between any two of them. Each builds its own fixture with `mkdtempSync`, and
/// each binds its server on port 0 and asks the kernel which port it got — so there is no fixed
/// path and no fixed port for two of them to collide on, and no suite reads what another wrote:
///
/// ```text
/// grep -c 'mkdtempSync' tests/ui/*.mjs
/// grep -n 'listen(0' tests/ui/*.mjs
/// ```
///
/// # Why the failure output is still readable
///
/// Each child is captured whole, by its own `Command::output()`, before a byte of it is printed —
/// what makes concurrent test output unreadable is two children sharing one pipe, and these share
/// nothing. A worker writes the slot at its own index in `suites`, so the report comes out in the
/// order the list is written in, whatever order the lanes happened to finish in.
///
/// # What it bought
///
/// The browser tier is the whole cost of this file. **What follows is a measurement, so it is
/// dated and it names what it covered** rather than counting it: taken at `f9647ae1` (2026-08-27)
/// on an 11-core box, over the browser tier as it stood that day — `actfail` 48.3s, `connections`
/// 14.8s, `onboarding` 19.1s, `review` 80.6s, `smoke` 30.8s, timed one at a time, 193.6s in all —
/// against 16.7s for the node tier, which runs concurrently with them anyway. So
/// `cargo test --test browser_suites` was 195.12s, and concurrently it is the longest single suite
/// plus change:
///
/// ```text
/// SKEIN_UI_LANES=1 cargo test --test browser_suites   193.94s
///                  cargo test --test browser_suites    81.96s
/// ```
///
/// (195.12s for the same command before this function existed, so the knob costs nothing.)
///
/// `review.mjs` at 80.6s was the floor and 81.96s is one lane's worth above it: splitting that one
/// suite is the only thing left that would move this number.
///
/// `updatepane` joined the browser tier the day after (`3640100d`), so the serial total is short by
/// a suite and the concurrent one is not — which is the argument for the knob, restated by
/// arithmetic. The enumeration above is what was timed; [`BROWSER_SUITES`] is what runs, and the
/// two are meant to be compared by eye rather than reconciled into a number here, because a number
/// here is a fact stated twice and the second copy is the one that rots
/// ([`no_prose_in_this_file_counts_what_the_lists_already_carry`]).
fn run_all(suites: &[&str]) -> Option<Vec<String>> {
    run_all_in(shared_lanes(), lanes(), suites, &run)
}

/// [`run_all`] with the pool, its size and the runner handed in, so the lane budget can be tested
/// with a runner that only counts — see
/// [`two_tiers_at_once_never_hold_more_lanes_than_one_budget`].
fn run_all_in<F>(lanes: &Lanes, size: usize, suites: &[&str], run: &F) -> Option<Vec<String>>
where
    F: Fn(&str) -> Option<(bool, String)> + Sync,
{
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<(bool, String)>>> = Mutex::new(vec![None; suites.len()]);
    std::thread::scope(|scope| {
        for _ in 0..size.min(suites.len()).max(1) {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some(suite) = suites.get(at) else { return };
                // Named, not `_`: a `let _ =` drops the lane on the spot and the suite would run
                // holding nothing.
                let _lane = lanes.take();
                let got = run(suite);
                // Poisoning is uninteresting: the vector is slots with one writer each, and a
                // panicking lane has left no half-written invariant behind it.
                done.lock().unwrap_or_else(|e| e.into_inner())[at] = got;
            });
        }
    });
    let done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    let mut broken: Vec<String> = Vec::new();
    for (suite, got) in suites.iter().zip(done) {
        // `None` is node failing to start, which is one fact about the machine rather than one
        // about this suite. The caller says it once instead of once per suite.
        let (ok, said) = got?;
        if !ok {
            broken.push(format!("── tests/ui/{suite}.mjs ──\n{}", tail(&said)));
        }
    }
    Some(broken)
}

/// **Both tiers at once hold no more lanes than one budget** (SKEIN-1270).
///
/// Two lists run through [`run_all_in`] side by side, on one pool, the way the two tier tests run
/// side by side on [`shared_lanes`], with a runner that only counts how many are in flight. Each
/// list is longer than the pool and each starts a worker per lane, so every worker contends.
///
/// # What makes it fail
///
/// - the `_lane` binding in [`run_all_in`] removed, or written `let _ =`: each tier is bounded only
///   by its own workers again, the old shape, and the peak is twice the pool.
/// - a pool that never gives a lane back (no `Drop` for [`Lane`]): the run never finishes, which
///   `cargo test` reports as a hang rather than a red, and the bound is checked by the first.
/// - and the second assertion: a pool that lets only one through at a time would pass the first
///   assertion by doing nothing in parallel, so the peak must REACH the pool.
#[test]
fn two_tiers_at_once_never_hold_more_lanes_than_one_budget() {
    const POOL: usize = 3;
    let lanes = Lanes::new(POOL);
    let now = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let counting = |_: &str| {
        let n = now.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(n, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(60));
        now.fetch_sub(1, Ordering::SeqCst);
        Some((true, String::new()))
    };
    let node: Vec<String> = (0..POOL * 3).map(|i| format!("node-{i}")).collect();
    let browser: Vec<String> = (0..POOL * 3).map(|i| format!("browser-{i}")).collect();
    let node: Vec<&str> = node.iter().map(String::as_str).collect();
    let browser: Vec<&str> = browser.iter().map(String::as_str).collect();
    std::thread::scope(|scope| {
        scope.spawn(|| run_all_in(&lanes, POOL, &node, &counting));
        scope.spawn(|| run_all_in(&lanes, POOL, &browser, &counting));
    });
    let peak = peak.into_inner();
    assert!(
        peak <= POOL,
        "two tiers at once had {peak} suites in flight on a pool of {POOL}: each is bounded on its \
         own and not together, which is the double load SKEIN-1270 is about"
    );
    assert_eq!(
        peak, POOL,
        "the pool never filled, so the bound above held by running less in parallel than allowed"
    );
}

/// The tail of a suite's output — the part that says what failed.
///
/// Whole output would bury the answer: a happy `smoke` printed 84 lines when it was last measured
/// (2026-09-08, at 62 checks), and it grows by a line with every check anyone adds. The failures are
/// at the end, and every one of these suites ends with its own summary.
///
/// # The number is derived, not chosen
///
/// It was 25, then 40, each time by picking a size that looked big enough — and 40 was not, because
/// the thing being sized against had no bound. `review.mjs` failed 62 of 82 checks in CI and printed
/// 62 names after the server log; the window held the last 38 of them, so the log, every message and
/// even the `62 of 82 checks failed:` header fell out, and the result was read as a suite that had
/// died before its first check (SKEIN-623). No window survives that, because the list grows with the
/// failures and the window does not.
///
/// So `ledger.report` in `tests/ui/harness/browser.mjs` was given a **bounded closing block**, and
/// this is sized against it. Counting up from the last line of a failing suite:
///
/// ```text
///  1  the runner's own line, saying how the suite ended and after how long ([`ending`])
///  2  the suite's own last words (`screenshot: …`, `fixture kept for inspection: …`)
/// 13  report's closing block — the count, and the first 5 failures WITH their messages
///     (28 at its own worst case: `whole: true` messages capped at 3 lines plus an ellipsis)
/// 27  the server log block — a blank, `server log:`, and report's own 25-line slice
/// ── 43 common, 58 worst
/// ```
///
/// 60 is that worst case with a little room. Anything left over goes to the head of the `✗` list,
/// which is the part it costs nothing to lose. **`tests/ui/harness/browser.mjs` is the other half of
/// this arithmetic**, and
/// [`the_reason_a_check_failed_survives_the_window_however_many_failed`] fails if either half moves
/// without the other.
fn tail(said: &str) -> String {
    let lines: Vec<&str> = said.lines().collect();
    lines[lines.len().saturating_sub(60)..].join("\n")
}

/// The reason a check failed reaches CI's log even when far more checks failed than the window has
/// lines — and so does the count, and the server's log beside it.
///
/// **Both halves of the arithmetic on [`tail`] are exercised, by running the real
/// `harness/browser.mjs`** rather than by restating its output format here. A copy of the format in
/// this file would go stale in the one direction that matters: green while the thing it describes
/// has stopped being true. No browser and no server — `ledger` is arithmetic over an array — so this
/// costs a node start.
///
/// # What makes each assertion fail
///
/// - the count: put `report` back the way it was (server log, then count, then bare names, no
///   closing block). 62 names printed last are what fills the window, so the count goes with them.
/// - the first reason: keep the closing block but print `✗ name` in it without the message — which
///   is the shape the whole list already had, and the one it would drift back to.
/// - the server log: put [`tail`] back to 40. `server log:` is the 41st line from the end in the
///   common case and the 56th in the `whole: true` one — measured, not estimated — so at 40 the log
///   loses its own label and the top of report's slice with it.
///
/// All three were done, and the assertion each was aimed at is the one that fired.
///
/// The `whole: true` half is not a hypothetical shape: `onboarding.mjs` asks for it, because what it
/// checks is what a first run SAYS and the evidence is the part after the colon.
#[test]
fn the_reason_a_check_failed_survives_the_window_however_many_failed() {
    // 62 of 82, the shape review.mjs really had in run 34122669315 (SKEIN-621, SKEIN-623): more
    // failures than any window holds, and the first one is the one worth reading.
    let probe = r#"
        import { pathToFileURL } from "node:url";
        const { ledger } = await import(pathToFileURL(process.env.HARNESS).href);
        const whole = process.env.WHOLE === "1";
        const { check, report } = ledger({ whole });
        for (let n = 1; n <= 82; n++) {
          await check(`check number ${n}`, () => {
            if (n > 62) return;
            throw new Error(`reason number ${n}` + (whole ? "\nand four\nmore\nlines\nof it" : ""));
          });
        }
        report({ log: () => Array.from({ length: 40 }, (_, i) => `server log line ${i + 1}`).join("\n") });
        console.log("screenshot: /var/tmp/nowhere/failure.png");
        console.log("fixture kept for inspection: /var/tmp/nowhere");
    "#;
    for whole in ["0", "1"] {
        let Ok(out) = Command::new("node")
            .args(["--input-type=module", "-e", probe])
            .env("HARNESS", repo().join("tests/ui/harness/browser.mjs"))
            .env("WHOLE", whole)
            .current_dir(repo())
            .output()
        else {
            return skip("no node on this machine, so a suite's report cannot be run");
        };
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success(),
            "the probe against tests/ui/harness/browser.mjs did not run (whole={whole}):\n{said}"
        );
        // With the line [`run`] adds to every failed suite, so the window is measured against what
        // a failure really prints.
        let failed = Command::new("sh")
            .args(["-c", "exit 1"])
            .status()
            .expect("sh runs");
        let said = format!("{said}{}", ending("probe", failed, Duration::ZERO));
        let window = tail(&said);
        let at = format!("whole={whole}\n{window}");

        // Without this the rest proves nothing: a probe whose whole output fits in the window would
        // pass every assertion below while saying nothing about truncation.
        assert!(
            !window.contains("  ok    check number 63"),
            "the probe's output fits in the window, so this proves nothing about truncation:\n{at}"
        );
        assert!(
            window.contains("62 of 82 checks failed"),
            "the count did not survive the window — the log reads as a suite that never ran:\n{at}"
        );
        assert!(
            window.contains("reason number 1"),
            "the first failure's reason did not survive the window, which is the whole defect:\n{at}"
        );
        assert!(
            window.contains("\nserver log:\nserver log line 16"),
            "the window no longer holds the whole server log beside the diagnosis:\n{at}"
        );
    }
}

#[test]
fn the_cockpit_suites_that_need_no_browser_pass() {
    // Same treatment `the_cockpit_bundle_is_not_stale` gives it: a machine without node can still
    // build skein. Returning rather than failing every suite too, because one missing interpreter
    // is one fact, not twenty-five.
    let Some(broken) = run_all(&NODE_SUITES) else {
        return skip("no node on this machine, so the cockpit suites cannot be run");
    };
    assert!(
        broken.is_empty(),
        "{} cockpit suite(s) failed. Run one on its own to see all of it: \
         `node tests/ui/<name>.mjs`\n\n{}",
        broken.len(),
        broken.join("\n\n")
    );
}

/// **The skip names which half is missing** (SKEIN-616): the package, which a fresh worktree never
/// has, or the browser, which lives in a cache of its own. One sentence for both sent every agent in
/// a worktree to install a browser it already had.
///
/// **What makes it fail:** answering with one sentence whatever is on disk — the old skip's shape —
/// fails the first assertion or the second, depending on which sentence it kept.
#[test]
fn the_browser_tier_says_whether_the_package_or_the_browser_is_missing() {
    let dir = std::env::temp_dir().join(format!("skein-why-not-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bare = chromium_why_not(&dir);
    std::fs::create_dir_all(dir.join("node_modules/playwright")).unwrap();
    std::fs::write(dir.join("node_modules/playwright/package.json"), "{}").unwrap();
    let packaged = chromium_why_not(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        bare.contains("npm run setup") && !bare.contains("playwright install chromium"),
        "with no node_modules, the skip must send the reader to install the package: {bare}"
    );
    assert!(
        packaged.contains("npx playwright install chromium") && !packaged.contains("npm run setup"),
        "with the package present, the skip must send the reader to install the browser: {packaged}"
    );
}

/// The browser tier, reported either way.
///
/// **Passes when chromium is absent, and says so.** Failing would mean nobody can run `cargo test`
/// without a 150 MB download; `#[ignore]` would mean the run says `ignored` with no reason attached.
/// This says which of the two happened where the result already is.
#[test]
fn the_cockpit_suites_that_drive_a_browser_pass_or_report_that_they_were_skipped() {
    if let Some(missing) = chromium_missing() {
        // Deliberately loud in the assertion-free path too: the panic message is the only text
        // `cargo test` shows for free, so the skip goes where a reader will hit it if they ever look
        // at this test — and `tests/ui/README.md` is one command away. It names WHICH half is
        // missing (SKEIN-616): a worktree lacks the package, not the browser, and the two are
        // installed by different commands.
        return skip(&format!(
            "the browser suites ({}) did not run: {missing}. See tests/ui/README.md.",
            BROWSER_SUITES.join(", ")
        ));
    }
    let Some(broken) = run_all(&BROWSER_SUITES) else {
        return skip("no node on this machine, so the browser suites cannot be run");
    };
    assert!(
        broken.is_empty(),
        "{} browser suite(s) failed. Each keeps its fixture and writes a screenshot; run one on \
         its own to see where: `node tests/ui/<name>.mjs`\n\n{}",
        broken.len(),
        broken.join("\n\n")
    );
}

/// Every `.mjs` under `tests/ui`, at any depth, named the way a suite is named — relative to
/// `tests/ui` and without the extension, so `harness/browser.mjs` comes back as `harness/browser`.
///
/// Recursive, because the guard below was not (SKEIN-587). `read_dir` reads one level, and
/// `tests/ui/harness/` and `tests/ui/fixtures/` already exist — so the subdirectory pattern is
/// established in the very directory being guarded, and a suite added one level down joined neither
/// list and nothing said so. Probed rather than argued: a throwaway `zz-probe.mjs` at the top level
/// of `tests/ui/` turned the old guard red, and the same file one directory down, in `harness/`,
/// left it green.
fn every_mjs(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, at: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(at) else {
            return;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_dir() {
                // Somebody else's code, and a lot of it: `npm install` puts playwright here and it
                // ships four `.mjs` entry points, none of them anybody's suite. Named rather than
                // pattern-matched, because this is the one directory in `tests/ui` that is not
                // ours — everything else that appears is something a person in this repo wrote, and
                // the whole point of the walk is that such a thing is never skipped silently.
                if path.file_name().is_some_and(|n| n == "node_modules") {
                    continue;
                }
                walk(base, &path, out);
            } else if let Some(rel) = path.strip_prefix(base).ok().and_then(|r| r.to_str()) {
                if let Some(name) = rel.strip_suffix(".mjs") {
                    out.push(name.replace('\\', "/"));
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out
}

/// The files some other file **imports** — which is what makes something a helper rather than a
/// suite, and the only answer that does not depend on where it happens to sit.
///
/// Depth cannot tell them apart: `lift.mjs` is a helper at depth 1 and a suite could be added at
/// depth 2, so "everything below the top level is a helper" would excuse exactly the file this
/// guard exists to catch. A suite is run (`node tests/ui/<name>.mjs`) and imported by nobody; a
/// helper is imported. `lift`, `harness/browser`, `harness/server` and `harness/github` are all
/// named by an `import … from` somewhere, and a new one will be too, or it is dead.
///
/// Note which way the mistakes fall. A helper nobody has imported *yet* reads as an unlisted suite
/// and turns this red — annoying, and the safe direction. The unsafe direction would be treating a
/// suite as a helper, which is why only specifiers that actually follow `from` or open an `import(`
/// are collected rather than every string in the file that ends in `.mjs`.
fn imported_by_something(dir: &Path) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    for file in every_mjs(dir) {
        let text = std::fs::read_to_string(dir.join(format!("{file}.mjs"))).unwrap_or_default();
        // The importing file's own directory, which relative specifiers resolve against.
        let from_dir: Vec<&str> = file.split('/').collect();
        let from_dir = &from_dir[..from_dir.len() - 1];
        // `from "…"` is a static import and `import("…")` a dynamic one. A suite cut into parts runs
        // them with `await import`, one after the other, because they share one page and each one
        // inherits the state the one before it left (SKEIN-1117) — so they are helpers as surely as
        // anything named after a `from`.
        let starts = text
            .match_indices("from ")
            .map(|(at, m)| at + m.len())
            .chain(text.match_indices("import(").map(|(at, m)| at + m.len()));
        for start in starts {
            let rest = text[start..].trim_start();
            let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                continue;
            };
            let Some(end) = rest[1..].find(quote) else {
                continue;
            };
            let Some(spec) = rest[1..1 + end].strip_suffix(".mjs") else {
                continue;
            };
            let mut parts: Vec<&str> = from_dir.to_vec();
            for step in spec.split('/') {
                match step {
                    "." | "" => {}
                    ".." => {
                        parts.pop();
                    }
                    other => parts.push(other),
                }
            }
            out.insert(parts.join("/"));
        }
    }
    out
}

/// Every suite is in one of the two lists, so adding a file is not the same as running it.
///
/// The bug this whole file is about is a check that existed and was not invoked. A file dropped
/// into `tests/ui/` and never listed here would be exactly that again, and the failure would
/// look like nothing at all.
#[test]
fn every_suite_in_the_directory_is_in_one_of_the_lists() {
    let dir: PathBuf = repo().join("tests/ui");
    let helpers = imported_by_something(&dir);
    let mut found: Vec<String> = every_mjs(&dir)
        .into_iter()
        // Imported by something, so it is a helper and running it would assert nothing.
        .filter(|name| !helpers.contains(name))
        // `lift` as well, belt and braces: it is imported by every suite, so the line above already
        // covers it, and this is the one exclusion that fails in the safe direction if that ever
        // stops being true.
        .filter(|name| name != "lift")
        .collect();
    found.sort();

    let mut listed: Vec<String> = NODE_SUITES
        .iter()
        .chain(BROWSER_SUITES.iter())
        .map(|s| s.to_string())
        .collect();
    listed.sort();

    assert_eq!(
        found, listed,
        "a suite in tests/ui/ is not in NODE_SUITES or BROWSER_SUITES (or a listed one is gone). \
         An unlisted suite is one nothing runs, which is the whole reason this file exists."
    );
}

/// This file's own source, so the prose guards below read what a reader reads.
const THIS_FILE: &str = include_str!("browser_suites.rs");

/// The words that tally something, split by the grammar that tells a count from a turn of phrase.
///
/// `one` and `first` are in neither list on purpose. `one suite` is the singular and `the first
/// suite` is an ordering, so banning them would catch nothing and teach people to write around the
/// guard.
const CARDINALS: [&str; 27] = [
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
    "twenty",
    "thirty",
    "forty",
    "fifty",
    "sixty",
    "seventy",
    "eighty",
    "ninety",
    "hundred",
];

/// An ordinal counts an arrival, and an arrival is the size of the directory plus one — which is
/// how the drift guard below came to warn about a newcomer while the directory already held two and
/// a half times as many.
const ORDINALS: [&str; 19] = [
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "thirteenth",
    "fourteenth",
    "fifteenth",
    "sixteenth",
    "seventeenth",
    "eighteenth",
    "nineteenth",
    "twentieth",
];

/// A cardinal, or a run of digits, or a hyphenated compound of those — so `twenty-five` counts and
/// `SKEIN-613`, `eleven-core` and `HTTP/1.1` do not, because a compound counts only when **every**
/// part of it does.
fn is_a_cardinal(word: &str) -> bool {
    let digits = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    !word.is_empty()
        && word
            .split('-')
            .all(|part| digits(part) || CARDINALS.contains(&part))
}

/// The last part of a compound decides, so `twenty-second` is an ordinal and `second-guess` is not.
fn is_an_ordinal(word: &str) -> bool {
    ORDINALS.contains(&word.rsplit('-').next().unwrap_or(word))
}

/// One word of prose with the markup a doc comment wraps it in taken off, so `` `suites` ``,
/// `suites,` and `suite(s)` are all the same word — and with a possessive reduced to its noun, so
/// `the suite's own last words` stays singular instead of reading as a plural somebody counted.
fn bare(word: &str) -> String {
    let kept: String = word
        .chars()
        .map(|c| if c == '\u{2019}' { '\'' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '\'')
        .collect::<String>()
        .to_ascii_lowercase();
    let kept = kept.strip_suffix("'s").unwrap_or(&kept);
    kept.replace('\'', "")
}

/// The comment lines of this file, numbered from 1 — where its prose lives, and the only place
/// either guard below looks.
fn prose() -> impl Iterator<Item = (usize, &'static str)> {
    THIS_FILE
        .lines()
        .enumerate()
        .filter(|(_, line)| line.trim_start().starts_with("//"))
        .map(|(n, line)| (n + 1, line))
}

/// The files outside this one that make the same claim about the same lists.
///
/// SKEIN-613 fixed the copies in this file and SKEIN-656 found more of them here — most already
/// disagreeing with the lists, and one in `docs/parity.md` (deleted at the swap, SKEIN-1734) still
/// carrying a figure from an era when the whole directory was that size. Widening the guard immediately named two the item had not
/// found, in `tests/ui/README.md` and in the workflow, and then named this sentence when it first
/// quoted the offending numbers. The guard was scoped to this file first, deliberately — a guard
/// that reddens files an agent may not edit is a guard somebody turns off — and these were
/// brought in once their prose had been fixed.
///
/// Read from disk rather than `include_str!` so that a path which stops existing is a failure
/// here rather than a check that silently covers one file fewer.
const COUNTED_ELSEWHERE: [&str; 3] = [
    "CONTRIBUTING.md",
    "tests/ui/README.md",
    ".github/workflows/ci.yml",
];

/// Every line of prose in the files above, as `(file, line number, line)`.
///
/// Markdown is prose throughout; in YAML only a `#` line is. Neither carries code that could
/// mention `suites`, so this is the whole of what needs reading.
fn prose_elsewhere() -> Vec<(String, usize, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    for rel in COUNTED_ELSEWHERE {
        let text = std::fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("{rel} is named by this guard and could not be read: {e}"));
        let yaml = rel.ends_with(".yml") || rel.ends_with(".yaml");
        for (n, line) in text.lines().enumerate() {
            if !yaml || line.trim_start().starts_with('#') {
                out.push((rel.to_string(), n + 1, line.to_string()));
            }
        }
    }
    out
}

/// This file's prose never states a count that its lists already carry.
///
/// A number written in front of the word `suites` is one fact written twice, and the copy in prose
/// is the one that rots — *silently*, because it goes on passing while it describes a repository
/// that is not the one on disk. SKEIN-613 found three of them here, in the file whose entire subject
/// is those numbers: the browser tier was called `five` when [`BROWSER_SUITES`] beside it was
/// already longer, the node tier `24` when [`NODE_SUITES`] was shorter, and the drift guard warned
/// about a `twelfth` arrival when the directory already held more than twice that.
///
/// The corrected figures are deliberately not written here either. They would be a fourth copy, and
/// the lists are two hundred lines up.
///
/// # Why a ban and not a comparison
///
/// The list lengths are compile-time facts, the directory is a run-time one, and
/// [`every_suite_in_the_directory_is_in_one_of_the_lists`] already ties those two together. A doc
/// comment can be neither: there is no stable way to interpolate a length into rustdoc prose, so a
/// number written there can only be compared against something or forbidden outright. Forbidding is
/// the stronger of the two, because a compared number still has to be edited by hand every time the
/// directory changes — and not editing them is exactly how all three went stale.
///
/// **Enumerate instead.** Naming the members — as the measurement on [`run_all`] does, and as the
/// skip message built from `BROWSER_SUITES.join(", ")` does — says everything a tally says and
/// cannot silently disagree with the directory, because names are checkable against disk (which is
/// what [`every_suite_file_this_file_names_exists`] then does) and a bare number is not.
///
/// # The grammar, and why it is not just "a number near the word"
///
/// The first cut was any number within three words, and it fired four times on prose that was
/// perfectly honest: a sentence about what any pair of them shares, an ASCII table whose row labels
/// are line counts, a mention of a helper at depth 1 with the noun three words later, and this
/// test's own examples. So the rule follows the grammar of a tally instead. A **cardinal** counts a
/// population, and a population is plural: it must sit within two words of `suites`, the two being
/// what lets a qualifier through. An **ordinal** counts an arrival and is singular: it must sit
/// directly in front of `suite`. Both remaining shapes are what a stale count actually looks like.
///
/// # What makes it fail
///
/// Putting any of the three copies back. Proved by restoring the exact sentence SKEIN-613 reported
/// to [`run_all`]'s doc comment, whereupon this test named the line, quoted it, and pointed at the
/// word; taken out again, green. The sentence cannot be reproduced here as an example, because it
/// would then be prose in this file and this test would name itself — which is its own small proof
/// that the rule bites.
#[test]
fn no_prose_in_this_file_counts_what_the_lists_already_carry() {
    let mut stated: Vec<String> = Vec::new();
    let here = prose().map(|(n, l)| ("tests/browser_suites.rs".to_string(), n, l.to_string()));
    for (file, n, line) in here.chain(prose_elsewhere()) {
        let words: Vec<String> = line.split_whitespace().map(bare).collect();
        for (at, word) in words.iter().enumerate() {
            let looked_at = match word.as_str() {
                // Two back, so one qualifier between the number and the noun does not hide it.
                "suites" => (
                    &words[at.saturating_sub(2)..at],
                    is_a_cardinal as fn(&str) -> bool,
                ),
                "suite" => (
                    &words[at.saturating_sub(1)..at],
                    is_an_ordinal as fn(&str) -> bool,
                ),
                _ => continue,
            };
            let (before, counts) = looked_at;
            if let Some(tally) = before.iter().find(|w| counts(w)) {
                stated.push(format!("{file}:{n}: `{tally}` — {}", line.trim()));
            }
        }
    }
    assert!(
        stated.is_empty(),
        "prose states a count that NODE_SUITES, BROWSER_SUITES and the directory \
         already carry between them. Such a number is not checked by anything and goes stale in \
         silence — name the members instead, or say what was measured and when, or rephrase so the \
         number is not a claim about how many exist:\n\n{}",
        stated.join("\n")
    );
}

/// Every `tests/ui/…mjs` file this file's prose names is a file that is there.
///
/// The other half of the same lesson. A count rots into a number that is merely wrong; a name rots
/// into a path that resolves to nothing, and a reader who follows it learns less than silence would
/// have told them. `tools/alone-check.py` is this repo's standing example: a pattern that restated
/// fixture names instead of deriving them answered `0` on a box carrying 122 live processes, and
/// nobody could tell, because a pattern that has never matched anything looks exactly like one that
/// matches nothing.
///
/// Globs and placeholders — anything holding `*`, `{` or `<` — are skipped. They are instructions
/// to a shell or to a reader rather than claims about a file, and `tests/ui/*.mjs` is in fact the
/// derived form this whole exercise argues for.
///
/// # What makes it fail
///
/// Renaming or deleting a suite the prose names. Proved by adding a letter to one such mention,
/// which this test then named with its line; spelled back the way it was, green.
#[test]
fn every_suite_file_this_file_names_exists() {
    let mut missing: Vec<String> = Vec::new();
    for (n, line) in prose() {
        for (at, _) in line.match_indices("tests/ui/") {
            let rest = &line[at..];
            let end = rest
                .find(|c: char| c.is_whitespace() || "`\"'(),;".contains(c))
                .unwrap_or(rest.len());
            let named = &rest[..end];
            if !named.ends_with(".mjs") || named.contains(['*', '{', '<']) {
                continue;
            }
            if !repo().join(named).is_file() {
                missing.push(format!("tests/browser_suites.rs:{n}: {named}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "this file's prose names a suite file that is not on disk. A path a reader cannot follow is \
         worse than no path — fix the name, or say what replaced it:\n\n{}",
        missing.join("\n")
    );
}

/// **WebKit's system libraries in skein are the ones Playwright itself installs, for the fleet's
/// Ubuntu, and a Playwright that wants one more fails here** (SKEIN-1389).
///
/// Asked of Playwright's own code rather than of its source table, so a refactor of where the table
/// lives cannot make this read the wrong thing: `install-deps webkit` is run from `tests/ui`, as
/// the fleet's Ubuntu (`PLAYWRIGHT_HOST_PLATFORM_OVERRIDE`, which Playwright reads for exactly
/// this), with a `sudo` and an `apt-get` first on its PATH that print what they were handed and
/// install nothing. The `apt-get` is there for a run as root, where Playwright runs `sh -c` itself
/// instead of `sudo`.
///
/// What would make it fail: a name added to or dropped from `skein::fleet::browsers::WEBKIT_APT`;
/// a Playwright in `tests/ui/node_modules` whose list for Ubuntu 26.04 differs (the message names
/// its version and the whole of its list, so the fix is a paste); either stub not printing, which
/// reads as no list at all.
#[test]
fn webkit_s_libraries_are_the_ones_playwright_itself_installs() {
    if let Some(missing) = chromium_missing() {
        return skip(&format!(
            "Playwright's WebKit library list was not compared with skein's: {missing}"
        ));
    }
    use std::os::unix::fs::PermissionsExt;
    let ui = repo().join("tests/ui");
    let stubs = std::env::temp_dir().join(format!("skein-webkit-deps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&stubs);
    std::fs::create_dir_all(&stubs).unwrap();
    for (name, says) in [
        ("sudo", "printf 'sudo:'; printf ' %s' \"$@\"; echo"),
        ("apt-get", "printf 'apt-get'; printf ' %s' \"$@\"; echo"),
    ] {
        let at = stubs.join(name);
        std::fs::write(&at, format!("#!/bin/sh\n{says}\nexit 0\n")).unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let version = std::fs::read_to_string(ui.join("node_modules/playwright-core/package.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["version"].as_str().map(str::to_string))
        .unwrap_or_else(|| "an unknown version".into());
    let path = format!(
        "{}:{}",
        stubs.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let ours: Vec<&str> = skein::fleet::browsers::WEBKIT_APT.to_vec();
    for platform in ["ubuntu26.04-x64", "ubuntu26.04-arm64"] {
        let out = Command::new("node")
            .args([
                "node_modules/playwright-core/cli.js",
                "install-deps",
                "webkit",
            ])
            .current_dir(&ui)
            .env("PATH", &path)
            .env("PLAYWRIGHT_HOST_PLATFORM_OVERRIDE", platform)
            .output()
            .expect("run playwright install-deps");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        // The install line: `apt-get install -y --no-install-recommends <packages>`, whichever stub
        // printed it.
        let mut theirs: Vec<&str> = said
            .rsplit_once("--no-install-recommends ")
            .map(|(_, rest)| {
                rest.lines()
                    .next()
                    .unwrap_or("")
                    .split_whitespace()
                    .collect()
            })
            .unwrap_or_default();
        theirs.sort();
        theirs.dedup();
        assert!(
            out.status.success() && !theirs.is_empty(),
            "Playwright {version} printed no install line for {platform}: {}\n{said}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let missing: Vec<&&str> = theirs.iter().filter(|p| !ours.contains(p)).collect();
        let extra: Vec<&&str> = ours.iter().filter(|p| !theirs.contains(p)).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "WEBKIT_APT (src/fleet/browsers.rs) is not what Playwright {version} installs for \
             WebKit on {platform}.\n  Playwright wants, and skein lacks: {missing:?}\n  skein \
             names, and Playwright no longer wants: {extra:?}\n  Playwright's whole list, \
             sorted: {theirs:?}\nA box needs the new names approved before WebKit runs: file them \
             as one apt request (`skein_request_package`) and approve it with remember."
        );
    }
    let _ = std::fs::remove_dir_all(&stubs);
}
