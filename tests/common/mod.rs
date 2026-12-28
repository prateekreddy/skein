//! The helpers every integration binary in this directory needs, in one place.
//!
//! Cargo builds **one binary per `tests/*.rs`**, and `src/testutil.rs` is `#[cfg(test)] mod` inside
//! the library (`mod testutil` in `src/lib.rs`), so no integration test can reach it. The answer to that had
//! been a copy per file: seven byte-identical `have()`s, five `env_lock()`s carrying the same
//! eleven-line comment, twelve scratch-directory helpers. `tests/common/mod.rs` is the shape cargo
//! gives for this — a module, not a `tests/common.rs`, which would be compiled as a test binary of
//! its own with no tests in it.
//!
//! Everything here is `pub` and most of it is unused in any given binary, which is what the
//! `dead_code` allow is for: the module is compiled once per binary that declares `mod common;`,
//! and `-D warnings` would otherwise fail every binary that uses half of it.
//!
//! # What a machine needs to run this suite
//!
//! `REQUIREMENTS` below is the list, per binary, and `tests/platform_gates.rs` checks it against
//! the code rather than trusting it. A machine without one of these does not fail the suite — it
//! **skips**, through `skip()`, which is the other half of this file's job.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

// The one way a test runs a script skein ships into a box — a file of its own under
// `src/testutil/`, so this binary and the library's tests share one definition rather than two
// copies (`tools/box-script-check.py`, SKEIN-1229).
#[path = "../../src/testutil/box_script.rs"]
mod box_script;
#[allow(unused_imports)] // each binary uses its own part of it, like the rest of this file
pub use box_script::{box_shell, moved, PointedWorktree};
// The one fake GitHub, the library's `testutil::FakeGithub`: the same file, compiled into this
// binary too, for the reason its own header gives (SKEIN-566).
#[path = "../../src/testutil/github.rs"]
mod github;
#[allow(unused_imports)]
pub(crate) use github::{FakeGithub, GithubRoute};
// The one way a test writes a script that is then run, for the same reason (SKEIN-1933).
#[path = "../../src/testutil/executable.rs"]
mod executable;
#[allow(unused_imports)]
pub(crate) use executable::{private_copy_of_this_test, write_executable};
// What skein's acts ask of the sandbox, for a stand-in to expect.
#[path = "../../src/testutil/crossings.rs"]
pub mod crossings;
// The one stand-in for a `docker` that answers, for the same reason.
#[path = "../../src/testutil/docker.rs"]
mod docker;
#[allow(unused_imports)]
pub(crate) use docker::{docker_stand_in, DockerStandIn};
mod claude;
#[allow(unused_imports)]
pub use claude::{npm_package, plant_claude_rollout, plant_claude_that, stage_cli, stage_cli_that};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

// ---------------------------------------------------------------------------------------------
// Did this machine give the test the time it waited for? (SKEIN-942)
// ---------------------------------------------------------------------------------------------

/// The variable that points the load reading at a file of `/proc/loadavg`'s shape instead of at
/// `/proc/loadavg`, so a test can fake a starved machine rather than starve one. `tools/gates.sh`
/// reads the same variable, for the same reason.
pub const LOADAVG_FILE: &str = "SKEIN_LOADAVG_FILE";

/// Where the load is read from: `$SKEIN_LOADAVG_FILE`, else `/proc/loadavg`.
pub fn loadavg_file() -> PathBuf {
    std::env::var_os(LOADAVG_FILE)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/proc/loadavg"))
}

/// The sentence a timed wait adds to its failure when the machine was starved while it waited, or
/// `None` when the machine kept up or its load cannot be read.
///
/// **Why a sentence and not a pass.** A wait that runs out on a starved machine proves nothing about
/// the thing it waited for, and in September 2026 four tests failed for load alone, two of which
/// read exactly like breakages: `locator.click: Timeout 4000ms` in `review.mjs` and `smoke.mjs`,
/// and `fleet_launch`'s destroy (SKEIN-942). The tests in `src/util.rs` that check their own
/// precondition — "pid N was not a running `sleep` before the deadline, so this run proves nothing"
/// — cost the reader nothing. This is that precondition for a wait on the clock: the machine had
/// cores free to run what was being waited for. The test still fails; it says which kind of red it is.
///
/// **Starved is the one-minute load average above one and a half times the online cores**: half
/// again as many runnable tasks as there are cores to run them. The browser suites failed
/// concurrently at load 18 to 32 on an 11-core box and passed one at a time (SKEIN-1549, the comment
/// above `SKEIN_UI_LANES` in `tools/gates.sh`), and 18 on 11 is above the line. The ONLINE count,
/// not `available_parallelism`, because the load average is the whole machine's and a cgroup's
/// share of the cores would call an ordinary busy machine starved.
pub fn starved_at(loadavg: &Path) -> Option<String> {
    let text = std::fs::read_to_string(loadavg).ok()?;
    let load: f64 = text.split_whitespace().next()?.parse().ok()?;
    // SAFETY: `sysconf` reads a constant and touches no memory of ours.
    let cores = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if cores < 1 {
        return None;
    }
    (load > 1.5 * cores as f64).then(|| {
        format!(
            "this machine was starved while it waited: load {load:.2} over the last minute on \
             {cores} cores ({}), so a wait that ran out here proves nothing",
            loadavg.display()
        )
    })
}

/// [`starved_at`] on this machine's own reading, [`loadavg_file`].
pub fn starved() -> Option<String> {
    starved_at(&loadavg_file())
}

/// A failure message for a wait that ran out, with the starved sentence added when it applies —
/// `breakage` unchanged when the machine kept up. `about` finishes "proves nothing about …".
pub fn unless_starved_at(loadavg: &Path, breakage: String, about: &str) -> String {
    match starved_at(loadavg) {
        Some(starved) => format!("{breakage}\n\nTHIS RUN PROVES NOTHING: {starved} about {about}."),
        None => breakage,
    }
}

// ---------------------------------------------------------------------------------------------
// Is this machine able to run the thing under test?
// ---------------------------------------------------------------------------------------------

/// Is `tool` on this machine's PATH?
pub fn have(tool: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {tool} >/dev/null 2>&1"))
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// May a test make and remove things on this machine's Docker daemon: `$SKEIN_TEST_REAL_DOCKER` is
/// `1`, which `.github/actions/suite-machine` sets, **and this is GitHub's runner and no box**: on a
/// fleet the daemon holds every box's data, so there the variable alone does not do.
pub fn real_docker_allowed() -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(
            "[ \"$SKEIN_TEST_REAL_DOCKER\" = 1 ] && [ \"$GITHUB_ACTIONS\" = true ] && \
             [ -z \"$SKEIN_BOX\" ]",
        )
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Can bwrap actually make a namespace here — which `have("bwrap")` does not ask.
///
/// `have` answers "is it on PATH". On `ubuntu-24.04`, which is what CI runs, bubblewrap installs
/// cleanly and `kernel.apparmor_restrict_unprivileged_userns=1` then refuses the unprivileged user
/// namespace it needs, so the two answers differ exactly where it matters. Hosting a box needs the
/// namespace, not the binary — and a guard that asked the weaker question left two tests dead on CI
/// for 27 days.
///
/// Deliberately identical to `src/testutil.rs::bwrap_works`. The crate boundary is why there are
/// two, not a difference of opinion, and `.github/workflows/ci.yml` runs this exact command as a
/// step of its own before the suites so that a green CI run means no guard here was taken.
///
/// What bwrap said when it could not is printed, so a test that then skips or fails carries it.
pub fn bwrap_works() -> bool {
    let asked = Command::new("bwrap")
        .args(["--dev-bind", "/", "/", "--", "/bin/true"])
        .output();
    let why = match asked {
        Ok(out) if out.status.success() => return true,
        Ok(out) => format!("{}: {}", out.status, String::from_utf8_lossy(&out.stderr)),
        Err(e) => e.to_string(),
    };
    eprintln!("bwrap made no namespace here: {}", why.trim());
    false
}

/// Is Playwright's chromium actually installed — which `have("chromium")` does not ask, and cannot.
///
/// The second capability in this file, and it is here for the same reason as the first: what the
/// browser tier needs is not a binary on PATH. Playwright downloads its browser into a cache of its
/// own and never puts it on PATH, so `command -v chromium` answers `false` on a machine that has it
/// — **including the CI runner, where `.github/workflows/ci.yml` installs it on purpose.** A gate
/// that probes the declared tool name that way therefore scopes `browser_suites` report-only
/// exactly where the browser is present, and a skip in it is reported rather than failing the build
/// (SKEIN-899). That is under-blocking, not a false red, which is why it survived: it is visible in
/// every run's summary and still does nothing.
///
/// **Asked by resolving it the way the suites do.** `node_modules/playwright` can be present while
/// the browser it downloads separately is not, which fails at `chromium.launch()` minutes into a
/// run with a message about a missing executable rather than about setup.
///
/// **From `tests/ui`, not from the repo root.** That is where `node_modules` is — `tests/ui/package.json`
/// is its own — and asking from the root resolves nothing and reports "not installed" on a machine
/// that has it, which would skip the browser tier silently for ever: the exact shape of the bug
/// `tests/browser_suites.rs` exists to end.
///
/// It lives beside [`bwrap_works`] rather than in `tests/browser_suites.rs`, where it was written,
/// so that the capability and the requirement that means it are one file apart from nothing —
/// [`CHROMIUM`] names this function, so moving it away or deleting it does not compile.
pub fn chromium_ready() -> bool {
    Command::new("node")
        .args([
            "-e",
            "const fs = require('node:fs'); \
             import('playwright') \
               .then(p => process.exit(fs.existsSync(p.chromium.executablePath()) ? 0 : 1)) \
               .catch(() => process.exit(1))",
        ])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui"))
        .output()
        .is_ok_and(|out| out.status.success())
}

// ---------------------------------------------------------------------------------------------
// Skipping, out loud
// ---------------------------------------------------------------------------------------------

/// The variable that turns every skip in the suite into a failure.
///
/// Set it on a machine that is supposed to have everything — CI, or a release check — and a green
/// run then means "everything ran", which a green run otherwise does not.
pub const NO_SKIP: &str = "SKEIN_TESTS_NO_SKIP";

/// Say that this test is not running, and why. Written to be used as the whole of the statement:
///
/// ```ignore
/// if !have("jq") {
///     return common::skip("jq is not installed");
/// }
/// ```
///
/// **Why this is not enough on its own, and what makes it enough.** `cargo test` captures a passing
/// test's output, and a skipped test passes — so a notice printed here is invisible in exactly the
/// run where it matters, which is how eighteen silent skips went unnoticed long enough to be worth
/// a finding. Grepping the log for these lines cannot be the check. `$SKEIN_TESTS_NO_SKIP` is: with
/// it set, this panics, the test fails, and cargo cannot hide a failing test's output. A green run
/// under that variable is a proof that nothing was skipped, and it needs nobody to read anything.
///
/// `#[track_caller]` so the message names the guard rather than this function.
#[track_caller]
pub fn skip(why: &str) {
    let at = std::panic::Location::caller();
    let where_ = format!("{}:{}", at.file(), at.line());
    if std::env::var_os(NO_SKIP).is_some() {
        panic!(
            "SKIPPED at {where_}: {why}\n{NO_SKIP} is set, which asks for a run where nothing is \
             skipped — install what this needs (tests/common/mod.rs lists it per binary) or unset \
             the variable"
        );
    }
    eprintln!("SKIPPED at {where_}: {why}");
}

/// The library's own `#[cfg(test)]` tests — the `cargo test --lib` binary — as named in
/// [`REQUIREMENTS`].
///
/// Not a `tests/*.rs`, and that is the whole reason it needs a name here. `$SKEIN_TESTS_NO_SKIP` and
/// the requirement list both grew up around this directory, so for as long as they existed the
/// crate's own tests were outside both: fifteen of them skipped through a bare `eprintln!` and an
/// early `return`, which the switch cannot refuse and cargo hides because a skipped test PASSES. A
/// run that had asked for no skips got fifteen and was told nothing — a status display reporting on
/// something other than what it names (SKEIN-790).
///
/// `src/testutil.rs::skip` is the library's half of the switch, and `tests/platform_gates.rs` is
/// what keeps a sixteenth from being added the old way.
pub const LIB: &str = "lib";

/// One thing a test binary needs from the machine, and **how to ask whether it is here**.
///
/// The name alone is not the requirement, and this type is what SKEIN-915 is: a requirement used to
/// be a bare `&str`, and whether asking `command -v <name>` was the right question was decided by a
/// NAMING RULE — a nullary `pub fn <name>_<verb>() -> bool` beside it in this file meant "ask this
/// instead", and both gates rediscovered that rule by matching function names. The rule can only
/// see what is there. **Deleting [`chromium_ready`] outright left `chromium` a name with no probe,
/// which is indistinguishable from `jq`** — so both gates fell back to `command -v chromium`, which
/// exits 127 on a machine that has Playwright's browser, and `browser_suites` goes silently back to
/// report-only. That is the SKEIN-899 defect, and nothing could go red for it, because **the
/// absence of a probe carries no information**.
///
/// So the probe is carried here, as a function POINTER, in the declaration itself. Deleting the
/// probe is then a compile error at the tool that named it rather than a change of meaning; `None`
/// is a positive statement that PATH is the right question, written by someone, reviewable as a
/// diff. Both gates read this structure — see `tests/platform_gates.rs::capability_probes` and
/// `tools/noskip-check.py::capabilities` — so a probe's NAME means nothing to either of them now.
pub struct Tool {
    /// What to say to a reader, and what to look for on PATH when there is no `probe`.
    pub name: &'static str,
    /// The question the suite's own guards ask, where PATH is the wrong one. `None` means PATH is
    /// the right one, asked with [`have`].
    pub probe: Option<fn() -> bool>,
}

/// **A capability, not a PATH lookup**: `bwrap` installs cleanly on `ubuntu-24.04` and is then
/// refused the user namespace it needs, which left two tests dead on CI for 27 days (SKEIN-549).
pub const BWRAP: Tool = Tool {
    name: "bwrap",
    probe: Some(bwrap_works),
};

/// **A capability, not a PATH lookup**: Playwright keeps its browser in a cache of its own and
/// never puts it on PATH, so `command -v chromium` is `false` on the CI runner that installs it
/// deliberately — and `browser_suites` was left report-only in exactly the place it should have
/// been blocking (SKEIN-899).
pub const CHROMIUM: Tool = Tool {
    name: "chromium",
    probe: Some(chromium_ready),
};

// The rest are on PATH or they are not, and `probe: None` says so in the declaration rather than by
// being silent: an entry that wants asking some other way has somewhere to say it.
pub const CARGO: Tool = Tool {
    name: "cargo",
    probe: None,
};
pub const CURL: Tool = Tool {
    name: "curl",
    probe: None,
};
pub const DOCKER: Tool = Tool {
    name: "docker",
    probe: None,
};
/// **A daemon a test may change things on**, which having a `docker` does not say.
pub const REAL_DOCKER: Tool = Tool {
    name: "real-docker",
    probe: Some(real_docker_allowed),
};
pub const DU: Tool = Tool {
    name: "du",
    probe: None,
};
pub const FLOCK: Tool = Tool {
    name: "flock",
    probe: None,
};
pub const GIT: Tool = Tool {
    name: "git",
    probe: None,
};
pub const GH: Tool = Tool {
    name: "gh",
    probe: None,
};
pub const JQ: Tool = Tool {
    name: "jq",
    probe: None,
};
pub const NODE: Tool = Tool {
    name: "node",
    probe: None,
};
pub const SUDO: Tool = Tool {
    name: "sudo",
    probe: None,
};
pub const PYTHON3: Tool = Tool {
    name: "python3",
    probe: None,
};
pub const TMUX: Tool = Tool {
    name: "tmux",
    probe: None,
};
/// util-linux's `script`, which gives a command a terminal: the signal-wall test in `fleet_launch`
/// attaches to a box's tmux through a crossing, and a tmux client will not attach without one.
pub const SCRIPT: Tool = Tool {
    name: "script",
    probe: None,
};

/// What each test binary needs on the machine, beyond a Rust toolchain.
///
/// Checked against the code by `tests/platform_gates.rs`: a binary that skips must be listed here,
/// a listed binary must still skip, and every tool named must still be guarded on inside that file.
/// So this cannot quietly become fiction, which is the state it would otherwise reach — the tools
/// this suite needs were written down in no file at all before it existed.
///
/// Each entry is a [`Tool`], not a name, so **a requirement that is a CAPABILITY carries the probe
/// that answers it** — [`BWRAP`] and [`CHROMIUM`] do, and each says in its own doc comment what the
/// weaker question cost. Anything probing this list asks what the entry says to ask, and a probe
/// cannot be deleted out from under it without failing to compile. A capability is held to the
/// code in BOTH directions: a binary that calls a probe must declare it, and a binary that declares
/// one must call it.
///
/// A capability need not be a tool at all. [`MODE_BITS`], [`PROC`], [`CGROUPS`] and [`NPM_PREFIX`]
/// are questions about the machine and the run — whether this is root, whether
/// there is a `/proc` — that were once excused guard by guard in `tools/noskip-check.py` instead
/// (SKEIN-898); see the end of this file.
///
/// A binary of the workspace's other packages is keyed by its file stem like any `tests/*.rs`.
///
/// [`LIB`] is in here and is not a `tests/*.rs`. It is the largest test surface in the tree and it
/// was in no list at all until SKEIN-790 — see that constant for why that mattered.
pub const REQUIREMENTS: &[(&str, &[Tool])] = &[
    // `mode-bits` because `fleet::resize`'s census test makes `places/` unreadable and asserts the
    // refusal, which root never sees (SKEIN-898). `curl` and `openssl` because its pins recognise
    // `NO_CURL` and `NO_OPENSSL` and skip on them (SKEIN-946, SKEIN-1903).
    (
        LIB,
        &[
            BWRAP, DU, GIT, JQ, NODE, PYTHON3, TMUX, MODE_BITS, CURL, OPENSSL,
        ],
    ),
    // The stand-in installer is fetched with the real `curl`, on the machine's own PATH — a
    // machine without one has no download to bound and skips.
    ("bootstrap_installer_stall", &[CURL]),
    // The plugin's tools and the box's shell scripts are run over what skein writes (SKEIN-2132).
    ("box_files", &[PYTHON3, GIT, JQ]),
    ("browser_suites", &[NODE, CHROMIUM]),
    // The CLI itself writes the files here, on a terminal of tmux's for the screens it draws.
    ("claude_files", &[PINNED_CLAUDE, TMUX]),
    // `python3` because the launcher's credential leg IS python — `login_life`, `merge_login`, and
    // the onboarding flag that goes with a seeded login (SKEIN-957). It was always needed and was
    // written down nowhere, which is the same gap SKEIN-765 closed for `tmux` in `server`.
    // `gh` because the launcher binds a shim over it, and the test that proves a running box's `gh`
    // reads its replaced token runs the real one behind that shim (SKEIN-1240).
    // `jq` because the launcher reads the box's own outbox through it, to keep one browser
    // request waiting per box (SKEIN-1341).
    // `flock` because the shim's install lock is one, and the test that serialises two auto-installs
    // (`versions.rs`, SKEIN-1431) skips without it.
    // `cgroups` because a crossing's process is shown to be in its box's real cgroup, held by the
    // in-use scan and ended by the box's `cgroup.kill` (`crosscg.rs`, SKEIN-1902).
    // `landlock-scope` because the signal wall on a real box is measured only where the kernel can
    // scope signals (`sigscope.rs`, SKEIN-1898).
    // `docker` because the launcher gives a box its docker shim only where there is a docker to
    // bind behind it, and the test that runs the shim a box gets skips without one
    // (`dockershim.rs`, SKEIN-1518).
    // `sudo` because the launcher gives a box its sudo shim only where there is a sudo to bind it
    // over, and `curl` because the git shim's reachability probe IS a curl call: the started box
    // that pushes and sudos (`boxshims.rs`, SKEIN-1529) skips without either.
    // `npm-prefix` because the cover over the agent's npm prefix is only provable where a write
    // lands there without it (`homes.rs`, SKEIN-968).
    (
        "fleet_launch",
        &[
            BWRAP,
            TMUX,
            GIT,
            GH,
            PYTHON3,
            JQ,
            FLOCK,
            SCRIPT,
            CGROUPS,
            LANDLOCK_SCOPE,
            DOCKER,
            SUDO,
            CURL,
            NPM_PREFIX,
        ],
    ),
    // The broker's walled git push, `gh api` and curl run the real tools inside bwrap
    // (SKEIN-2002).
    ("gh_broker", &[BWRAP, GIT, GH, CURL, NODE]),
    // `project-quota` because a box's use is read from a real ext4 project quota, which needs a
    // loop-mounted volume (SKEIN-1521); `du` because that reading is held to du's.
    ("disk_quota", &[PROJECT_QUOTA, DU]),
    // `real-docker` because it makes and removes containers, volumes, networks and images, and
    // anywhere but on GitHub's runner the daemon is somebody's own (SKEIN-2138).
    ("docker_shim", &[REAL_DOCKER]),
    ("fleet_move", &[TMUX, PYTHON3, RUSTUP]),
    // `mode-bits` because one test asks for a token in another box's name through a directory
    // that box cannot read (SKEIN-898).
    ("git_write_request", &[MODE_BITS]),
    // `git` because the workshop-restart tests commit the checkout they restart from
    // (`startscripts.rs::restart_workshop`, SKEIN-1173) and skip without it (SKEIN-1192).
    // **`tmux` because `path.rs` starts a real box session** (SKEIN-851): it runs
    // `box-session.sh`'s own `exec bwrap` block, whose `tmux new-session` is what starts the
    // session whose PATH is under test. It used to fail rather than skip without tmux, because this
    // list did not say so; it skips on `have("tmux")` now (SKEIN-866), the same gap SKEIN-765
    // closed for `server`.
    //
    // `landlock-scope` because the signal wall's shape is measured only where the kernel can scope
    // signals (`pids.rs`, SKEIN-1898).
    // `cgroups` because the cgroup cover is measured against a cgroup tree the suite's own uid owns,
    // made with `sudo` (`cgroupwall.rs`, SKEIN-2026).
    (
        "isolation_bwrap",
        &[BWRAP, GIT, JQ, PYTHON3, TMUX, LANDLOCK_SCOPE, CGROUPS],
    ),
    // `mode-bits` in both: an unreadable file or directory is the fixture of three tests.
    ("migrate_backup", &[BWRAP, GIT, MODE_BITS]),
    // `python3` because the take-over tests run the real doorway.
    ("migrate_fence", &[PYTHON3]),
    ("migrate_fleetmove", &[BWRAP, GIT, JQ]),
    ("migrate_plan", &[BWRAP, GIT, MODE_BITS]),
    ("migrate_rehearsal", &[BWRAP, GIT]),
    ("mail_provenance", &[JQ, FLOCK, GIT]),
    // A moved box's checkout is a real repository with a worktree (SKEIN-1746, SKEIN-1747).
    ("move_repo", &[GIT]),
    // The repos added and removed are real ones (SKEIN-2137).
    ("removed_repo", &[GIT]),
    // Every lane is a real worktree of a real repository (SKEIN-1374).
    ("plugin_lanes", &[GIT]),
    // **`tmux` was always needed here and was written down nowhere** (SKEIN-765). Every spawn in
    // `tests/server/` runs the real `main`, whose `heal_fleet` reaches `fleet::start_server` — a
    // `tmux new-session` — before the port is bound, so a machine without tmux has been running
    // these twelve tests against a server that silently healed nothing. It is listed now because
    // one of them gates on it and says so.
    //
    // `bwrap` joined it when the upload test stopped standing the `nsenter` hop in and started
    // making a real namespace to cross into (SKEIN-832): the anchor it enters is a `bwrap` process,
    // so on a machine without bwrap that test has no box and skips.
    //
    // `jq` because the status line reads with it what Claude Code hands it, in
    // `tests/server/limits.rs`.
    //
    // `git` because `tests/server/memories.rs` reads a repo's memory history back with it, and the
    // server keeps no history without it (SKEIN-1672).
    //
    // `proc` because two tests read what the kernel lists there: a crossing's `cmdline`, and the
    // socket table the listener's inode is found in (SKEIN-898).
    ("server", &[PYTHON3, TMUX, BWRAP, JQ, GIT, PROC]),
    // The heavy-work wrapper is python, and one test wraps it in util-linux `flock` (SKEIN-1388).
    // `cgroups` because a granted job's own cgroup is made and measured for real (SKEIN-1419).
    ("skein_job", &[PYTHON3, FLOCK, CGROUPS]),
    ("substrate_request", &[MODE_BITS]),
    ("turn_state_probe", &[JQ]),
    ("warden_roundtrip", &[CARGO]),
];

/// **A disk with room, for a skein this suite spawns** — `(name, value)` for `Command::env`, read
/// by `skein::util::test_disk` in place of the real `df` (SKEIN-1632).
///
/// A fixture's paths are temp directories on the real disk, so without this a spawned skein reads
/// the free space of whatever machine runs the suite: at 85-91% the migrate plan said "does not
/// fit" and `migrate send`'s 10 GB floor refused, and two binaries skipped through a refusal no
/// requirement declares. 1 TB with about half of it free is past every line skein draws — the 85%
/// disk check and the 10 GB floor alike — so no verdict depends on the machine. A test about a
/// FULL disk pins its own figures instead.
///
/// The name is spelled out rather than read from `skein::util::TEST_DISK` because this module is
/// also compiled into `skein-warden`'s tests, which do not link `skein`.
/// `the_pinned_disk_variable_is_the_one_skein_reads` keeps the two spellings equal.
pub fn roomy_disk() -> (&'static str, &'static str) {
    ("SKEIN_TEST_DISK", "1000000 500000 480000")
}

// ---------------------------------------------------------------------------------------------
// The env lock
// ---------------------------------------------------------------------------------------------

/// One lock per test binary, taken by every test that writes a process-global environment variable.
///
/// `std::env::set_var` writes a table shared by every thread in the process, and cargo runs a
/// binary's tests as parallel threads of ONE process — so a test that sets `SKEIN_HOME` is writing
/// into the middle of whatever else is running. The symptom is never at the site: SKEIN-307 was a
/// GitHub request-count assertion in `src/prq.rs` that failed once, passed on re-run, and had
/// nothing wrong with it. `tools/env-lock-check.py` is what keeps this taken as tests are added.
///
/// **One lock, not two.** Five files here held a second `Mutex<()>` of their own — `alone()`,
/// `serialize()` — and every test in them took both, back to back, in the same order, with no
/// helper taking either. Two mutexes acquired in one order by one set of callers exclude exactly
/// what one does; the pair could only have differed if some test took one without the other, and
/// none did. Collapsing them can only widen exclusion, never narrow it, and there is no
/// re-entrancy to deadlock because nothing below a `#[test]` takes this.
///
/// Poisoning is ignored, for the reason `src/testutil.rs` gives: the guarded data is `()`, and
/// cascading the first panic into every other test buries the real failure.
pub fn env_lock() -> MutexGuard<'static, ()> {
    static ENV_LOCK: Mutex<()> = Mutex::new(());
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------------------------
// Scratch directories that go away
// ---------------------------------------------------------------------------------------------

/// Keep every scratch directory, whatever the outcome. For a passing test you want to look inside.
pub const KEEP: &str = "SKEIN_TESTS_KEEP_SCRATCH";

/// The file `Scratch` leaves in a directory it keeps. Under `cargo nextest` each test is a process
/// of its own, so the run a kept directory is named after is over at once, and without this the next
/// test's sweep would remove the evidence before anybody could look at it.
const KEPT: &str = "kept-by-its-test";

/// How long the sweep leaves a directory that was kept on purpose.
const KEPT_FOR: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Whether `dir` was kept on purpose, less than [`KEPT_FOR`] ago. A clock that went back reads as
/// just now.
fn kept_lately(dir: &Path) -> bool {
    std::fs::metadata(dir.join(KEPT))
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().unwrap_or_default() < KEPT_FOR)
}

/// A scratch directory that removes itself — **except when the test failed.**
///
/// Half the files here removed their directory on the last line of the test, which a failing
/// assertion unwinds straight past, and the other half never removed one at all. On this box that
/// came to 1,082 directories and 1.6 GB in `/var/tmp`, every one of them a copy of `/usr/bin/git`
/// left by `tests/git_write_request.rs`.
///
/// **A `Drop` that always removed would be worse than the leak**: the directory is the only
/// evidence a failure leaves — the box's tree, its logs, what a recorder wrote — and a test
/// that tidies it away is a test nobody can debug. So `Drop` keeps the directory when the thread is
/// panicking and says where it is; `$SKEIN_TESTS_KEEP_SCRATCH` keeps it always.
///
/// **`quiesce` runs either way**, and that is not a detail. `tests/fleet_move.rs` starts a
/// supervisor whose loop condition is a file *inside* this directory, so keeping the directory
/// after a failure would keep restarting the server it supervises — which is how four leaked
/// processes were found on 2026-08-31. Whatever has to stop, stops here; only the removal is
/// conditional.
/// Whatever has to stop before the directory could go — see `Scratch`.
type Quiesce = Box<dyn Fn(&Path) + Send + Sync>;

pub struct Scratch {
    path: PathBuf,
    quiesce: Option<Quiesce>,
}

impl Scratch {
    /// `<root>/<prefix>-<pid>`, emptied first so a re-run in the same process starts clean.
    ///
    /// The pid suffix is the convention the sweep below reads, so it is applied here rather than
    /// spelled at each call site. Prefixes are each caller's own, and this function is deliberately
    /// excluded from `tests/ui/harness/leaks.mjs`'s derivation: it reads the fixture prefixes it
    /// scans for out of the `Scratch::boxes("…")` / `Scratch::temp("…")` call sites themselves, and
    /// `prefix` here is a variable rather than a literal, so there is nothing for it to derive at
    /// this line. Renaming a call site's literal moves what the check matches; it refuses to run
    /// rather than silently matching zero when it derives nothing at all (SKEIN-647).
    ///
    /// The prefix begins `skein-`, because the sweep looks at nothing else: a directory of another
    /// name, left by a run that was killed, would stay for ever with whatever is mounted on it.
    pub fn at(root: impl AsRef<Path>, prefix: &str) -> Scratch {
        assert!(
            prefix.starts_with("skein-"),
            "a scratch directory called `{prefix}-<pid>` is one `sweep_abandoned` never removes: \
             begin its name with `skein-`"
        );
        let root = root.as_ref().to_path_buf();
        sweep_abandoned(&root);
        let path = root.join(format!("{prefix}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        Scratch {
            path,
            quiesce: None,
        }
    }

    /// Under `/var/tmp`, which is where anything that launches a box has to live: a box binds its
    /// own directories over `/tmp` and `$HOME`, so a box root beneath either is unreadable from
    /// outside and `box-session.sh` refuses it outright.
    pub fn boxes(prefix: &str) -> Scratch {
        Scratch::at("/var/tmp", prefix)
    }

    /// Under the ordinary temp directory, for the tests that never start a namespace.
    pub fn temp(prefix: &str) -> Scratch {
        Scratch::at(std::env::temp_dir(), prefix)
    }

    /// Under cargo's per-target temp directory, for a fixture that writes programs it then runs: a
    /// stub `docker`, a hook git fires. The ordinary temp directory may be mounted `noexec` (a
    /// `TMPDIR=/dev/shm` is), and a stub that cannot be exec'd fails as "Permission denied" — or,
    /// worse, a check that the stub did NOT run passes for that reason (SKEIN-1820). This directory
    /// sits beside the test binaries cargo has just run, so it can execute what it holds.
    pub fn exec(prefix: &str) -> Scratch {
        Scratch::at(env!("CARGO_TARGET_TMPDIR"), prefix)
    }

    /// Something to run before the directory would be removed, on every path including a panic.
    pub fn quiesce_with(mut self, f: impl Fn(&Path) + Send + Sync + 'static) -> Scratch {
        self.quiesce = Some(Box::new(f));
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

/// So a scratch directory can be handed straight to `Command::env` and `Command::current_dir`,
/// which is what most of the call sites do with it.
impl AsRef<std::ffi::OsStr> for Scratch {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.path.as_os_str()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(q) = self.quiesce.take() {
            q(&self.path);
        }
        if std::thread::panicking() || std::env::var_os(KEEP).is_some() {
            let _ = std::fs::write(self.path.join(KEPT), "");
            eprintln!(
                "kept {} — a failing test's scratch directory is the evidence; \
                 remove it by hand, or unset ${KEEP}",
                self.path.display()
            );
            return;
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Remove the scratch directories of runs that are over, once per binary — **except the ones
/// something is still running out of**, and the ones a failing test kept within the last day
/// ([`KEPT`]).
///
/// A directory here is named `<something>-<pid>`, so "is that process still alive" is the whole
/// question of whose directory it is, and it is asked of `/proc` rather than of a clock: two
/// `cargo test` runs at once on this box is the normal state, and an age rule would either sweep a
/// live run's directory or leave a dead one for hours. `skein-test-*` is left alone — those belong
/// to `src/testutil.rs`, which sweeps its own.
///
/// **The owner being gone does not make the directory empty of processes, and that is the whole of
/// this** (SKEIN-900). Removing it while a box's tmux server or a supervisor loop is still running
/// out of it manufactures, for every `tests/*.rs` in the repository, the one state nothing here can
/// attribute afterwards: the process is alive, the path it names does not exist, and nothing says
/// which run made it. `tests/ui/harness/leaks.mjs` then reports a process whose fixture is gone and
/// no reader can tell which suite to go and look at (SKEIN-884). It is a SECOND producer of that
/// state, independent of whichever binary leaked in the first place — `tests/fleet_launch/` fixed
/// its own producer and `Scratch` is shared by every binary here.
///
/// **So the directory is kept, and the reason is said out loud.** A kept directory is then the
/// evidence that identifies the orphan — the name carries the pid of the run that made it — which is
/// exactly what the deletion was destroying.
///
/// **And what that dead run left running is ENDED, where it can be attributed to it** (SKEIN-1133,
/// the owner's option (b)). Keeping the directory alone kept something worse alive with it:
/// `fleet::start_server`'s supervisor is `while [ -f <fixture>/…/server-doorway.py ]`, so a fixture
/// kept as evidence is a loop restarting a python for as long as nobody deletes it. `Scratch`'s
/// quiesce stops it on every way out of a test that runs a `Drop` — and a SIGKILLed test process
/// runs none, which is how SKEIN-1019's loop outlived the fix for SKEIN-645 by days. This sweep is
/// the next thing that looks at that directory, so it is where the end has to come from. It reverses
/// only the "kill nothing" half of SKEIN-900; the directory stays. [`end_abandoned`] carries the
/// rules for what it may end, and they are narrower than "names the directory".
///
/// **The line between "a leak" and "a run in flight", which is the part that is easy to get wrong.**
/// The DELETE question exempts nothing: deleting the directory out from under a process is the same
/// harm whoever owns that process, so ownership is never asked, and a directory anything at all is
/// running out of is kept. The KILL question is the opposite and exempts almost everything — see
/// [`end_abandoned`] — because a wrong kill ends somebody's work, and a wrong keep costs one stale
/// directory surviving one more sweep while saying why, which is the cheap direction.
///
/// Returns what it kept and why, `(directory, the processes still running out of it)`, so that the
/// stderr notice below and the decision cannot drift apart — and so a test can read the decision
/// without capturing stderr. An already-swept root returns empty, which is the memo and not a
/// finding.
pub fn sweep_abandoned(root: &Path) -> Vec<(PathBuf, Vec<(u32, String)>)> {
    // Once per ROOT, not once per binary: a binary that uses both `/var/tmp` and the ordinary temp
    // directory would otherwise sweep whichever it reached first and leave the other for ever.
    static SWEPT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    {
        let mut swept = SWEPT.lock().unwrap_or_else(|e| e.into_inner());
        if swept.iter().any(|p| p == root) {
            return Vec::new();
        }
        swept.push(root.to_path_buf());
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("skein-") || name.starts_with("skein-test-") {
            continue;
        }
        // `<something>-<pid>`, or `<something>-<pid>-ThreadId(n)`, which is what the unit-test
        // fixtures in `src/` and `warden/src/` spell (`Scratch::fresh` in `warden/src/lib.rs`,
        // `src/testutil.rs`). 2,460 of the second shape were on this box, so reading past the
        // thread id is the difference between sweeping them and leaving them for ever. The warden's
        // `Scratch` spells the thread `t<n>` since SKEIN-557 — parentheses in a path its tests write
        // into shell scripts — and removes its own directory unless the test panicked; the ones a
        // panic keeps are still this sweep's to collect once their run is gone.
        let mut parts = name.rsplit('-');
        let last = parts.next().unwrap_or_default();
        let a_thread = last.starts_with("ThreadId(")
            || last
                .strip_prefix('t')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let tail = if a_thread {
            parts.next().unwrap_or_default()
        } else {
            last
        };
        let Ok(pid) = tail.parse::<u32>() else {
            continue;
        };
        if pid == std::process::id() || Path::new(&format!("/proc/{pid}")).exists() {
            continue;
        }
        candidates.push(entry.path());
    }
    if candidates.is_empty() {
        return Vec::new();
    }

    // `/proc` is walked ONCE for the whole sweep rather than once per candidate. This runs before
    // the first scratch directory of every test binary in the repository, and this box has carried
    // thousands of abandoned directories at a time — a walk each would make the hygiene fix the
    // slowest thing in the suite, and a check people turn off is a check that does not exist.
    let table = process_table();
    let mut kept = Vec::new();
    for dir in candidates {
        let running = named_in(&table, &dir);
        if running.is_empty() {
            if !kept_lately(&dir) {
                let _ = std::fs::remove_dir_all(&dir);
            }
            continue;
        }
        end_abandoned(&dir);
        let left: Vec<(u32, String)> = named_in(&process_table(), &dir);
        // Counted as what was running and is not now, rather than taken from `end_abandoned`'s own
        // list: ending a tmux server takes its panes with it, and none of those was signalled here.
        let ended: Vec<&(u32, String)> = running
            .iter()
            .filter(|(pid, _)| !left.iter().any(|(still, _)| still == pid))
            .collect();
        if !ended.is_empty() {
            eprintln!(
                "kept {} — the run that owned it is gone, and so is what it left running: ended \
                 {} process(es) by pid, and kept the directory as the evidence: {ended:#?}",
                dir.display(),
                ended.len()
            );
        }
        if !left.is_empty() {
            eprintln!(
                "kept {} — the run that owned it is gone, but {} process(es) are still running out \
                 of it, and removing it would leave them with nothing naming what they belong to. \
                 End them by pid (never `pkill -f`): {left:#?}",
                dir.display(),
                left.len()
            );
        }
        kept.push((dir, running));
    }
    kept
}

/// End what a dead run left running out of `dir`, **and only what can be attributed to that run.**
/// Returns what it ended. The directory is not touched.
///
/// Called by [`sweep_abandoned`] only for a directory whose owner pid is already out of `/proc`,
/// so "has its run gone" is settled before this starts, by the name, and is not asked of `ppid`
/// — which cannot answer it: a fixture's tmux server is `ppid=1` from its first second, healthy
/// or not (SKEIN-990). What is asked here is the other half of that question: **is anything
/// alive still holding this process?**
///
///   1. **Every tmux server whose socket is inside `dir` is told to end.** The socket is in a dead
///      run's fixture, so its server is that run's; ending it ends its panes, which is the only
///      thing that reaches a pane that `exec`ed and has no name left to be found by. Sockets are
///      found by walking the directory, never spelled, since a literal would quietly stop matching
///      the day one moves (SKEIN-529).
///   2. **Then every process that names `dir`, is not an ancestor of this one, and hangs off
///      nothing alive outside the fixture** is `SIGKILL`ed by pid, in rounds, because the loop
///      being ended respawns and a `/proc` scan is a sample. "Hangs off nothing alive outside" is
///      [`session_top`]: walk the parents up to the one whose parent is init, and that topmost
///      process must itself name `dir`. A tmux server, its supervisor loop and the doorway under
///      it all top out at the tmux server; a SIGKILLed test's own children top out at themselves.
///      A shell somebody `cd`ed into the kept directory to read it, a test's child that carries
///      the path in an inherited variable, another lane's `cargo` — all top out at a terminal or
///      an agent's tmux, which names nothing here, and are left alone.
///
/// **What names `dir` is [`named_in`] over [`process_table`]**: argv, environment and cwd, with
/// `OLDPWD` taken out of the environment. That variable is where a process has BEEN — the `cd`
/// another lane's agent made on its way into its own worktree was the only mention of this tree
/// in the tmux that took `node tests/ui/harness/leaks.mjs` red for SKEIN-990 — and a breadcrumb
/// is no grounds for a kill.
///
/// Never `pkill -f`: a pattern kill on this box is how one lane killed another lane's run
/// mid-flight. And it never panics, because it runs before the first scratch directory of every
/// test binary; a fixture that will not let go is left to the notice in [`sweep_abandoned`].
pub fn end_abandoned(dir: &Path) -> Vec<(u32, String)> {
    let mine = ancestry(std::process::id());
    let mut ended = Vec::new();
    for sock in sockets_under(dir, 6) {
        let _ = bounded(
            Command::new("tmux")
                .arg("-S")
                .arg(&sock)
                .arg("kill-server")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null()),
            std::time::Duration::from_secs(5),
        );
    }
    for _ in 0..3 {
        let naming = named_in(&process_table(), dir);
        let pids: std::collections::HashSet<u32> = naming.iter().map(|(pid, _)| *pid).collect();
        let doomed: Vec<(u32, String)> = naming
            .into_iter()
            .filter(|(pid, _)| !mine.contains(pid))
            .filter(|(pid, _)| session_top(*pid).is_some_and(|top| pids.contains(&top)))
            .collect();
        if doomed.is_empty() {
            break;
        }
        for (pid, argv) in doomed {
            // SAFETY: `kill(2)` with a pid read out of `/proc` a moment ago and a constant signal.
            // A pid that has gone since answers ESRCH, which is the outcome wanted anyway.
            if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) } == 0 {
                ended.push((pid, argv));
            }
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while std::time::Instant::now() < deadline
            && ended
                .iter()
                .any(|(pid, _)| Path::new(&format!("/proc/{pid}")).exists() && !is_zombie(*pid))
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    ended
}

/// The parent of `pid`, from field 4 of `/proc/<pid>/stat`, counted from past the LAST `)` because
/// `comm` may itself hold spaces and parentheses.
///
/// A person's `systemd --user` answers as init does, 1: in a desktop session it is what adopts a dead
/// run's processes. `parentOf` in `tests/ui/harness/leaks.mjs` is the same rule, and is tested.
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, after_comm) = stat.rsplit_once(") ")?;
    let parent = after_comm.split_whitespace().nth(1)?.parse().ok()?;
    let read = |what: &str| std::fs::read_to_string(format!("/proc/{parent}/{what}"));
    let user_manager = read("comm").is_ok_and(|comm| comm.trim() == "systemd")
        && read("cmdline").is_ok_and(|argv| argv.split('\0').any(|a| a == "--user"));
    Some(if user_manager { 1 } else { parent })
}

/// Whether `pid` is a zombie: dead, and waiting only for a parent to reap it. `SIGKILL` has done
/// all it can to one of those.
fn is_zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            stat.rsplit_once(") ")
                .map(|(_, rest)| rest.starts_with('Z'))
        })
        .unwrap_or(false)
}

/// `pid` and each of its parents, up to but not including init.
fn ancestry(mut pid: u32) -> Vec<u32> {
    let mut chain = Vec::new();
    for _ in 0..64 {
        if pid <= 1 {
            break;
        }
        chain.push(pid);
        match parent_of(pid) {
            Some(parent) => pid = parent,
            None => break,
        }
    }
    chain
}

/// The topmost ancestor of `pid` below init — the process whose parent is pid 1 (or 0) — or `None`
/// when the walk could not finish, which the caller reads as "do not touch it". Bounded, because
/// the tree changes while it is being walked; running out of depth answers `None` too.
fn session_top(pid: u32) -> Option<u32> {
    let mut at = pid;
    for _ in 0..64 {
        let parent = parent_of(at)?;
        if parent <= 1 {
            return Some(at);
        }
        at = parent;
    }
    None
}

/// Every unix socket under `dir`, to `depth` levels, without following links out of it.
fn sockets_under(dir: &Path, depth: usize) -> Vec<PathBuf> {
    use std::os::unix::fs::FileTypeExt;
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_socket() {
            found.push(entry.path());
        } else if kind.is_dir() && depth > 0 {
            found.extend(sockets_under(&entry.path(), depth - 1));
        }
    }
    found
}

/// Run `cmd` for at most `within`, killing it past that. A wedged tmux server must not turn the
/// sweep at the head of every test binary into a hang.
fn bounded(cmd: &mut Command, within: std::time::Duration) -> Option<std::process::ExitStatus> {
    let mut child = cmd.spawn().ok()?;
    let deadline = std::time::Instant::now() + within;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

// ---------------------------------------------------------------------------------------------
// What is still running out of a directory
// ---------------------------------------------------------------------------------------------

/// Every process on this machine still running out of `root`, found by **scanning `/proc`** rather
/// than by asking after pids that something wrote down.
///
/// **The two questions are different and only one of them is the one that matters** (SKEIN-834).
/// `kill -0 <recorded pid>` answers "is the thing I wrote down still running"; what leaks out of a
/// fixture is the kind of descendant nothing recorded — `fleet::start_server` starts a tmux server,
/// tmux forks a supervisor loop, the loop forks the doorway, and no caller ever held any of those
/// three pids.
///
/// **Both surfaces are read, because one of them is empty by the time it matters** (SKEIN-687). A
/// box's pane runs `exec sleep 400`, and `exec` replaces the image: its `cmdline` is the two bare
/// words `sleep 400` while its environment carries the fixture path six times over. A process whose
/// environment this user may not read is matched on its command line alone, the same concession
/// `tests/ui/harness/leaks.mjs` makes and announces. The working directory is read as a third
/// surface, and `OLDPWD` is left out of the second, for the reasons [`process_table`] gives.
///
/// This process is never in the answer. It is not an orphan from its own point of view, and every
/// test that pins `$SKEIN_FLEET_ROOT` would otherwise find itself. Ancestry beyond that is the
/// CALLER's policy and deliberately not decided here, because the two callers need opposite answers
/// — see [`sweep_abandoned`] for which and why.
pub fn processes_under(root: &Path) -> Vec<(u32, String)> {
    named_in(&process_table(), root)
}

/// End anything still running out of `root`, by pid, however the test ended.
///
/// A failing test keeps its scratch directory, because the directory is the evidence — but a kept
/// directory must not keep a `sleep 300` alive with it (SKEIN-645). Never a `pkill -f`: every pid
/// here came from the repository's own finder having matched THIS directory, and each one is
/// re-read from `/proc` and checked again before it is signalled, because a pid read a moment ago
/// may have been reaped and handed to somebody else since.
pub fn end_everything_under(root: &Path) {
    let named = root.display().to_string();
    for (pid, argv) in processes_under(root) {
        let read = |what: &str| {
            std::fs::read(format!("/proc/{pid}/{what}"))
                .map(|b| String::from_utf8_lossy(&b).replace('\0', " "))
                .unwrap_or_default()
        };
        if !read("cmdline").contains(&named) && !read("environ").contains(&named) {
            continue;
        }
        eprintln!("ending {pid} ({argv}) — this test started it and it outlived the test");
        // SAFETY: `kill` has no memory effects, and the pid was just re-read out of /proc as one
        // still naming this test's own scratch directory.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
}

/// `(pid, argv, the text that could name a fixture)` for every process this user can read.
fn process_table() -> Vec<(u32, String, String)> {
    let me = std::process::id();
    let mut table = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return table;
    };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        let read = |what: &str| {
            std::fs::read(format!("/proc/{pid}/{what}"))
                .map(|b| String::from_utf8_lossy(&b).replace('\0', " "))
                .unwrap_or_default()
        };
        let argv = read("cmdline").trim().to_string();
        // `OLDPWD` is where a process has BEEN, not what it is using: it named this repository's
        // tree in another lane's tmux for no reason but the `cd` that lane's agent made on its way
        // into its own worktree (SKEIN-990). Everything else in the environment stays.
        let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
        let environ = environ
            .split(|b| *b == 0)
            .filter(|var| !var.starts_with(b"OLDPWD="))
            .map(String::from_utf8_lossy)
            .collect::<Vec<_>>()
            .join(" ");
        // And where it is standing, which a process that names the fixture nowhere else — a shell
        // `cd`ed into it — carries only here.
        let cwd = std::fs::read_link(format!("/proc/{pid}/cwd"))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let haystack = format!("{argv} {environ} {cwd}");
        table.push((pid, argv, haystack));
    }
    table
}

/// The rows of `table` that name `dir` **as a directory**, not as the first characters of a longer
/// one.
///
/// A plain substring test is wrong here and the collision is not hypothetical: these directories are
/// named `<prefix>-<pid>`, pids on this box are five and six digits, and `skein-fleet-it-12345` is a
/// substring of `skein-fleet-it-123456`. A sweep that read it that way would keep a dead run's
/// directory for ever on the strength of a live run whose pid happens to start with the dead one's
/// — an absence of deletion that nothing would ever explain. So the character after the match has
/// to be one that cannot continue a path component.
fn named_in(table: &[(u32, String, String)], dir: &Path) -> Vec<(u32, String)> {
    let needle = dir.to_string_lossy().into_owned();
    table
        .iter()
        .filter(|(_, _, haystack)| {
            haystack.match_indices(&needle).any(|(at, _)| {
                match haystack[at + needle.len()..].chars().next() {
                    None => true,
                    Some(c) => !(c.is_alphanumeric() || c == '-' || c == '_' || c == '.'),
                }
            })
        })
        .map(|(pid, argv, _)| (*pid, argv.clone()))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Environment variables that go back
// ---------------------------------------------------------------------------------------------

/// Environment variables a test pins, **put back when the test ends however it ends.**
///
/// A copy of `src/testutil.rs`'s `EnvPins`, deliberately, for the reason this file's header gives
/// about `env_lock()` and `Scratch`: `src/testutil.rs` is a `#[cfg(test)] mod` inside the library
/// (`mod testutil` in `src/lib.rs`), so nothing in this directory can reach it however it is spelled. The
/// alternatives were both worse. Making the library's copy reachable means `pub mod testutil`
/// behind a cargo feature — a test fixture in the released crate's public surface, a `[current]`
/// row in `docs/modules.toml` for `module-check.py`, and `--features` on every `cargo test`
/// invocation in the tree and in CI. A third workspace crate for forty lines is heavier still; the
/// workspace's second crate is `warden` because it is a separate trust boundary, not because
/// splitting is cheap.
///
/// **[`env_lock`] and this are two different guarantees**, and having one has repeatedly been read
/// as having the other. The lock stops a *concurrent* test seeing a half-written environment; it
/// says nothing about what the environment looks like once the lock is released. A test that pins
/// `$SKEIN_HOME`, holds the lock perfectly and never puts it back has answered every *later* test in
/// the binary that pinned none of its own — SKEIN-696, where two defects cancelled out into a green
/// suite.
///
/// **The trailing `remove_var` is not the fix, and that is the whole reason this type exists.** A
/// failing assertion unwinds straight past the last line of a test, so a test repaired that way
/// restores the environment exactly when it passes and leaks exactly when it fails: the ordinary
/// case while developing, and the case where the next test's result is least likely to be believed.
/// `Drop` runs on both paths.
///
/// **Not the `Scratch` shape.** [`Scratch`] keeps its directory when the thread is panicking,
/// because a failed test's directory is the only evidence the failure leaves. Copying that
/// `if std::thread::panicking()` here would disable this type in exactly the case it exists for —
/// there is no evidence in a leaked variable, only the next test being answered out of it.
///
/// **Bind it after the [`Scratch`] it points at.** Locals drop in reverse order of declaration, so
/// `let dir = Scratch::temp(..); let mut env = env_pins();` unpins the variable and then removes the
/// directory. The other order leaves `$SKEIN_HOME` naming a directory that is already gone, which is
/// worse for whatever reads it next than naming nothing at all. The same ordering rule applies to
/// the lock too:
///
/// ```ignore
/// let _lock = env_lock();
/// let dir = Scratch::temp("skein-something");
/// let mut env = env_pins();
/// env.set("SKEIN_HOME", &dir)
///     .set("SKEIN_FLEET_ROOT", dir.join("boxes"));
/// ```
///
/// **The example pins both, and that is the point of it rather than a flourish.** `$SKEIN_HOME`
/// unpinned means the real `~/.skein`; `$SKEIN_FLEET_ROOT` unpinned means `/boxes`, which on any
/// machine running skein is the owner's LIVE fleet. `skein_home` and `fleet_root` each refuse a
/// test that has not pinned theirs — but only when the test's path actually resolves one, so
/// pinning a single variable passes for as long as nothing reaches the other, and then fails in a
/// test nobody edited, the day something inside the library moves that read onto its path. Six
/// files in this directory were in exactly that state. `tools/fleet-pin-check.py` is the gate that
/// keeps the pair together; a deliberate `unset` of one counts as saying something about it, which
/// is what the tests proving those refusals need.
///
/// It deliberately does **not** take [`env_lock`] itself. `Mutex` is not re-entrant, and most
/// env-touching tests here already hold the lock before they reach a fixture that would pin, so
/// folding it in would deadlock on the first such call. `tools/env-lock-check.py` counts an
/// `env_pins()` call as touching the environment, so a converted test still has to hold the lock and
/// still fails that gate if it stops.
pub struct EnvPins(Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>);

/// **`store`, registered as the store of one repo per id in `ids`**, in the `repos.json` of the
/// `$SKEIN_HOME` the caller has pinned, and created. A box named `<id>` or `<id>-…` then reads its
/// signals and registry entry from `store`, because a box's store is its repo's and nothing else's
/// (SKEIN-1950). The replacement for pointing `$SKEIN_REGISTRY` at a fixture, whose store every box
/// of no repo fell back to; that store is gone. The library's tests have the same helper in
/// `src/testutil.rs`; the crate boundary is why there are two.
pub fn register_store(store: &Path, ids: &[&str]) {
    std::fs::create_dir_all(store).unwrap();
    let repos: Vec<skein::repos::Repo> = ids
        .iter()
        .map(|id| skein::repos::Repo {
            id: (*id).into(),
            source: format!("https://example.com/{id}.git"),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        })
        .collect();
    skein::repos::save_repos(&repos).unwrap();
}

/// Start pinning environment variables. See [`EnvPins`].
///
/// Every set of pins starts with one: `$SKEIN_BOX_START_BIN` at the `skein` cargo built for this
/// run. A box start runs `skein box-start` from the fleet's installed skein, and a fixture fleet has
/// none installed; this names the binary under test instead (`fleet::boxstart::box_start_bin`).
pub fn env_pins() -> EnvPins {
    let mut pins = EnvPins(Vec::new());
    pins.set("SKEIN_BOX_START_BIN", env!("CARGO_BIN_EXE_skein"));
    pins
}

impl EnvPins {
    /// Pin `name` to `value`, remembering what it held.
    pub fn set(&mut self, name: &str, value: impl AsRef<std::ffi::OsStr>) -> &mut EnvPins {
        self.remember(name);
        put(std::ffi::OsStr::new(name), Some(value.as_ref()));
        self
    }

    /// Pin `name` to *absent*, remembering what it held.
    ///
    /// Needed as often as [`set`](EnvPins::set): a test that proves what happens with no `$GH_TOKEN`
    /// has to unset one the environment may already carry, and unsetting it without recording the
    /// old value is the same leak in the other direction.
    pub fn unset(&mut self, name: &str) -> &mut EnvPins {
        self.remember(name);
        put(std::ffi::OsStr::new(name), None);
        self
    }

    fn remember(&mut self, name: &str) {
        self.0.push((name.into(), std::env::var_os(name)));
    }
}

impl Drop for EnvPins {
    fn drop(&mut self) {
        // Reverse, so the FIRST pin of a name is the last one undone and therefore the one that
        // wins. Forward order would leave a twice-pinned variable holding its intermediate value.
        for (name, prior) in self.0.drain(..).rev() {
            put(&name, prior.as_deref());
        }
    }
}

/// Set `name` to `value`, or remove it when there is no value.
///
/// **The one place in this file that writes the process environment**, and pinning and restoring
/// both go through it. Written once rather than twice because the two are the same operation read
/// in opposite directions, and the half that is easy to get wrong is `None`: restoring an absent
/// variable by setting it to `""` reads as *present* to `env::var_os`, and every skein reader tests
/// presence. A second copy of this `match` in `Drop` is a second place for that to be got wrong.
///
/// It is also what leaves this file with a single env-touching scope for `tools/env-lock-check.py`,
/// which waves one through on the grounds that a `tests/*.rs` file is its own process. That
/// reasoning does not literally hold for `tests/common/mod.rs` — it is compiled into every binary
/// that declares `mod common;` — but the verdict is right for a different reason the gate cannot
/// reach: this is a helper whose callers are in other files, and rule one resolves callers within
/// one file only.
fn put(name: &std::ffi::OsStr, value: Option<&std::ffi::OsStr>) {
    match value {
        Some(v) => std::env::set_var(name, v),
        None => std::env::remove_var(name),
    }
}

/// Down here rather than beside the other [`Tool`]s so that nothing citing this file by line moves.
/// `fleet_move` needs it because bootstrap's toolchain-download bound is asked of the real rustup
/// (SKEIN-1090): a stand-in would prove only that bootstrap sets a variable, not that rustup reads it.
pub const RUSTUP: Tool = Tool {
    name: "rustup",
    probe: None,
};
/// Down here for the reason [`RUSTUP`] gives. The library's App tests sign a JWT with it and
/// recognise its absence as [`NO_OPENSSL`] (SKEIN-1903).
pub const OPENSSL: Tool = Tool {
    name: "openssl",
    probe: None,
};

// ---------------------------------------------------------------------------------------------
// Why the browser tier did not run
// ---------------------------------------------------------------------------------------------

/// What the browser tier is missing, as a sentence that says what to run — `None` when nothing is.
///
/// **Two different absences, and a skip that named one of them for both** (SKEIN-616). A fresh
/// `git worktree add` has no `tests/ui/node_modules` — it is gitignored, so only a checkout where
/// `npm run setup` ran has one — and the skip said "Playwright's chromium is not installed" while
/// `~/.cache/ms-playwright` held chromium the whole time. The package and the browser are installed
/// by different commands into different places, and a worktree lacks exactly the one the old
/// sentence did not name.
///
/// [`chromium_ready`] stays the one question, unchanged, because `tools/noskip-check.py` reads the
/// command out of its body and asks the machine the same thing; this only says why it answered no.
pub fn chromium_missing() -> Option<String> {
    if chromium_ready() {
        return None;
    }
    Some(chromium_why_not(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ui"),
    ))
}

/// Why [`chromium_ready`] said no, asked of the directory it resolves from.
///
/// Told apart by whether the package is on disk there, which is the fact a worktree lacks: with it
/// present, what is left to be missing is the browser it would launch.
pub fn chromium_why_not(ui: &Path) -> String {
    if ui.join("node_modules/playwright/package.json").is_file() {
        "the playwright package is here but the chromium it launches is not — \
         `cd tests/ui && npx playwright install chromium`"
            .to_string()
    } else {
        format!(
            "the playwright package is not installed in {} — a fresh worktree never has its \
             `node_modules` (it is gitignored): `cd tests/ui && npm run setup`, or link the main \
             checkout's `tests/ui/node_modules` into this one",
            ui.display()
        )
    }
}

/// Where every `skein-server` a test starts is told the warden is: loopback port 1, which the
/// kernel refuses before a packet leaves the machine.
///
/// **A server asks the warden at every start** (SKEIN-1130): once, on a thread of its own, to
/// publish the cockpit's port. One that is not told where the warden is asks the default,
/// `host.docker.internal`, and that is the owner's warden on any machine running one — a test
/// reaching a real service outside its fixture, the class SKEIN-762 closed for the client. So
/// the path to the binary is not handed out bare: [`skein_server`] and [`skein_server_behind`]
/// are the only ways to it, both pin this, and `tests/harness.rs` fails if a test names the
/// binary anywhere else. A test that stands up its own fake warden says so after, and wins.
pub const NO_WARDEN: &str = "127.0.0.1:1";

/// The `skein-server` this `cargo test` built. Private, for [`NO_WARDEN`]'s reason.
///
/// A function rather than `const SKEIN_SERVER: &str = env!("CARGO_BIN_EXE_skein-server");`, which
/// this held until SKEIN-556. `env!` expands at compile time, and Cargo only defines
/// `CARGO_BIN_EXE_skein-server` for a test target of the package that actually builds a binary
/// named `skein-server` — the `skein` package. `warden/tests/compiled_out.rs` reached this file
/// across the crate boundary with `#[path]` until SKEIN-1515 deleted it, and the `warden`
/// package does not build that binary, so the old `const` failed every build of `warden`'s tests
/// before any test in either package ran, whether or not the failing one called anything here.
/// `option_env!` does not error where `env!` does — it reads `None` instead — so resolving the
/// actual value moves from compile time to the first call of one of the three functions below,
/// none of which `warden`'s tests call.
///
/// A `let`-`else` rather than `option_env!(..).expect(..)`: clippy's `option_env_unwrap`, deny by
/// default, exists for callers who could have used `env!` and get a worse error by not doing so —
/// which is the opposite of this function's reason for using `option_env!` at all, and the lint
/// matches the AST shape of the chained call rather than the intent behind it.
fn skein_server_binary() -> &'static str {
    let Some(path) = option_env!("CARGO_BIN_EXE_skein-server") else {
        panic!(
            "cargo did not set the environment variable this reads — this function is only for \
             a `skein` package test binary, which cargo always sets it for; see this function's \
             own doc comment"
        );
    };
    path
}

/// The `skein-server` this `cargo test` built, to be started directly, pinned by [`pinned`].
pub fn skein_server() -> Command {
    pinned(Command::new(skein_server_binary()))
}

/// `server` with everything it would otherwise ask of this machine, or of the person running the
/// suite, pointed where nothing is. Both ways to start one go through here, so a pin added for one
/// is there for the other.
fn pinned(mut server: Command) -> Command {
    server.env("SKEIN_WARDEN", NO_WARDEN);
    // And GitHub where nothing listens, for the same reason: the server's GitHub tick asks about
    // every registered GitHub repository at boot (`ci::watch_pass`), and `github::api_base`
    // refuses an unpinned test process by panicking on that thread. A test that stands up a fake
    // GitHub names it with its own `.env`, which comes later and wins.
    server.env("SKEIN_GITHUB_API", NO_GITHUB);
    // And docker where nothing is: the server's first unowned-container pass runs at boot, and
    // `fleet::docker_program` refuses a test process that has not named a docker (SKEIN-1408).
    server.env("SKEIN_TEST_DOCKER", NO_DOCKER);
    // And the cgroup tree where nothing is: the same unowned pass removes empty cgroups of boxes
    // the fleet does not list, and a test fleet lists none (SKEIN-1840). `util::cgroup_root`
    // refuses a test process that has not named one.
    server.env("SKEIN_TEST_CGROUP_ROOT", NO_CGROUP);
    // And no git config of the person running the suite. With nothing of a box's own, the committer
    // the server shows and hands a box is the host's git config (`fleet::box_identity`), so without
    // this a test's server reads and serves that person's name and email. CI's runner has none,
    // which is what this gives every machine.
    server
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    server
}

/// The cgroup root a test's server uses when the test made no tree: a path that cannot exist, so
/// the unowned pass finds no `skein` directory and does nothing, and every script that would write
/// a box's `cgroup.kill` writes to nowhere.
pub const NO_CGROUP: &str = "/dev/null/cgroup";

/// The docker a test's server runs when the test made none: a path that cannot exist, since
/// `/dev/null` is not a directory. `command -v` finds nothing there and a spawn fails, which every
/// docker caller in skein already reads as "no docker here".
pub const NO_DOCKER: &str = "/dev/null/docker";

/// Where a test's server asks GitHub when the test did not stand one up: port 1 on loopback, which
/// the kernel refuses before a packet leaves the machine, as [`NO_WARDEN`].
pub const NO_GITHUB: &str = "http://127.0.0.1:1";

/// `program`, given `before` and then the `skein-server` this `cargo test` built as arguments —
/// a doorway or a hand-over that execs the server — pinned by [`pinned`]. The pins reach the server
/// through the environment `program` passes on to what it execs.
pub fn skein_server_behind<S: AsRef<std::ffi::OsStr>>(
    program: &str,
    before: impl IntoIterator<Item = S>,
) -> Command {
    let mut behind = Command::new(program);
    behind.args(before).arg(skein_server_binary());
    pinned(behind)
}

/// The binary's path, for the one caller that starts it from another language: the browser
/// suites, whose `tests/ui/harness/server.mjs` pins `$SKEIN_WARDEN` to the same address itself.
/// `tests/harness.rs` checks that pin is there.
pub fn skein_server_for_the_browser_suites() -> &'static str {
    skein_server_binary()
}

// ---------------------------------------------------------------------------------------------
// Capabilities that are not a tool at all (SKEIN-898)
// ---------------------------------------------------------------------------------------------
//
// Down here, after everything a document cites by line, for the reason `RUSTUP` gives.
//
// Each of these used to be a row of `ENVIRONMENTAL` in `tools/noskip-check.py`: a guard that asked
// the machine something no tool name could say, excused there by file and test name. That excuse
// had two faults. It lived one file away from the guard it excused, and it excused the whole test
// BODY on every machine — so a machine that had the capability and skipped anyway was excused too,
// which is the one skip the switch exists to catch. As a `Tool` with a probe, each is an ordinary
// requirement: a binary whose capability this machine lacks is reported, and on a machine that has
// it a skip is a failure. `tests/platform_gates.rs` holds every one against the code in both
// directions, and `tools/noskip-check.py` runs the command each probe below runs, read out of its
// body — so each probe is ONE `Command`, with its script as a literal, and nothing else.

/// **Do mode bits bind this user?** A directory made `0o000` is refused to it — asked by making one
/// and trying to list it, which is the fixture the guards build. Root ignores the mode, and so does
/// any process granted the capability to override file permissions, so `id -u` would be the
/// weaker question: every guard
/// that calls this builds an unreadable file or directory and asserts on the refusal, and on a
/// machine where the refusal does not happen it would prove nothing at all.
pub fn mode_bits_bind() -> bool {
    Command::new("sh")
        .args([
            "-c",
            "d=$(mktemp -d) || exit 2; chmod 000 \"$d\"; \
             if ls \"$d\" >/dev/null 2>&1; then r=1; else r=0; fi; \
             chmod 700 \"$d\"; rmdir \"$d\"; exit $r",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// **Is there a Linux `/proc` to read** — a process's `cmdline`, and the kernel's socket table?
/// The suite is meant to stay runnable where there is not, and the guards that read either file ask
/// this rather than failing on a missing path.
pub fn proc_readable() -> bool {
    Command::new("sh")
        .args(["-c", "test -r /proc/self/cmdline && test -r /proc/net/tcp"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// **Can this run make a cgroup of its own at the top of `/sys/fs/cgroup`, with `cpu` and `memory`
/// handed on to it?** Asked by doing it — with `sudo -n`, as the launcher and skein-server make
/// theirs — and removing it again. A host with passwordless `sudo` and a cgroup v2 root can,
/// which the CI runner is; a box cannot, because `sudo` cannot leave its user namespace.
pub fn cgroups_delegable() -> bool {
    Command::new("sh")
        .args([
            "-c",
            "c=/sys/fs/cgroup; d=$c/skein-cgprobe-$$; \
             grep -qw cpu $c/cgroup.subtree_control && grep -qw memory $c/cgroup.subtree_control \
             && sudo -n mkdir \"$d\" && { sudo -n rmdir \"$d\"; true; }",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// **Can this run mount an ext4 volume with project quotas and set a project's limit?** Asked by
/// doing it, as `tests/disk_quota.rs` does, on a small image that is detached and removed again:
/// `sudo -n` for the loop device, the mount and `setquota`, and a kernel with ext4's quota format
/// (`quota_v2`), which a cloud kernel without its extra modules lacks. The CI runner can; a box
/// cannot, because `sudo` cannot leave its user namespace.
///
/// **In a mount namespace of its own** (`unshare -m`), so its unmount is no other process's. A mount
/// that goes from the machine goes from every namespace bwrap is still setting up, and a bwrap that
/// has read its mount table and not yet set each mount's flags then ends on `Unable to apply mount
/// flags: remount "…": Invalid argument`: 14 of 6000 [`bwrap_works`] beside this probe on the CI
/// runner, and none once its mount was its own (SKEIN-2133).
pub fn project_quota_mountable() -> bool {
    Command::new("sudo")
        .args([
            "-n",
            "unshare",
            "-m",
            "sh",
            "-c",
            "d=$(mktemp -d) || exit 1; trap 'rm -rf \"$d\"' EXIT; \
             command -v setquota >/dev/null && truncate -s 64M \"$d/i\" \
             && mkfs.ext4 -q -O quota,project -E quotatype=prjquota \"$d/i\" \
             && mkdir \"$d/m\" && l=$(losetup -f --show \"$d/i\") \
             && { mount -o prjquota \"$l\" \"$d/m\" \
                  && { setquota -P 1 0 1024 0 0 \"$d/m\"; r=$?; umount \"$d/m\"; }; \
                  losetup -d \"$l\"; exit ${r:-1}; }",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// **Does a write land under `/usr/local/share/npm-global`** — the npm prefix a box runs its agent
/// from — so that there is a hole for the launcher's cover to close? Proved by writing and removing
/// a file rather than by asking permission bits: `access(2)`, which `test -w` calls, can answer
/// "writable" from mode bits alone on a mount that is read-only. Measured on a box after the host
/// started mounting that prefix read-only: `test -w` exited 0 and `touch` answered "Read-only file
/// system". A machine without the directory has no prefix to cover at all; `.github/workflows/ci.yml`
/// makes one, so the cover is proved on every run.
pub fn npm_prefix_writable() -> bool {
    Command::new("sh")
        .args([
            "-c",
            "p=/usr/local/share/npm-global/.skein-write-probe-$$; \
             : > \"$p\" && rm -f \"$p\"",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// **Can this kernel scope signals with Landlock** — ABI 6 or newer, the question
/// `skein::scope::support` asks before the launcher and every crossing put a box behind the signal
/// wall (SKEIN-1898)? Without it a box starts unscoped, and the tests that measure the wall skip.
///
/// Asked with the same system call, `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`
/// (444 on every architecture skein runs on), and NOT by calling `skein::scope::support` itself, for
/// two reasons in this file: it is compiled into `skein-warden`'s tests too, which do not link
/// `skein`, and `tools/noskip-check.py` asks the machine what a probe asks by reading the command out
/// of its body, so a probe has to be a command. The two cannot drift apart unnoticed: each guard
/// that asks this also asks `skein::scope::support` and asserts that they agree.
pub fn landlock_scopes() -> bool {
    Command::new("python3")
        .args([
            "-c",
            "import ctypes, sys; libc = ctypes.CDLL(None, use_errno=True); \
             libc.syscall.restype = ctypes.c_long; \
             abi = libc.syscall(ctypes.c_long(444), ctypes.c_void_p(None), ctypes.c_long(0), \
             ctypes.c_long(1)); sys.exit(0 if abi >= 6 else 1)",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// **Is the pinned Claude Code here**, the version `src/claude-code.version` names? Never the
/// `claude` on PATH, which on a person's machine is another version. CI's suite machine installs it
/// at [`CLAUDE_AT`] (`.github/actions/suite-machine/action.yml`); `$SKEIN_TEST_CLAUDE` names one
/// somewhere else.
pub fn pinned_claude() -> bool {
    Command::new("sh")
        .args([
            "-c",
            "\"${SKEIN_TEST_CLAUDE:-/opt/skein-claude/node_modules/.bin/claude}\" --version \
             | grep -qF \"$(cat src/claude-code.version) (\"",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Where [`pinned_claude`] looks when `$SKEIN_TEST_CLAUDE` names nothing.
#[allow(dead_code)]
pub const CLAUDE_AT: &str = "/opt/skein-claude/node_modules/.bin/claude";

/// A capability: [`pinned_claude`].
pub const PINNED_CLAUDE: Tool = Tool {
    name: "pinned-claude",
    probe: Some(pinned_claude),
};
/// A capability: [`landlock_scopes`].
pub const LANDLOCK_SCOPE: Tool = Tool {
    name: "landlock-scope",
    probe: Some(landlock_scopes),
};
/// A capability: [`mode_bits_bind`].
pub const MODE_BITS: Tool = Tool {
    name: "mode-bits",
    probe: Some(mode_bits_bind),
};
/// A capability: [`proc_readable`].
pub const PROC: Tool = Tool {
    name: "proc",
    probe: Some(proc_readable),
};
/// A capability: [`cgroups_delegable`].
pub const CGROUPS: Tool = Tool {
    name: "cgroups",
    probe: Some(cgroups_delegable),
};
/// A capability: [`project_quota_mountable`].
pub const PROJECT_QUOTA: Tool = Tool {
    name: "project-quota",
    probe: Some(project_quota_mountable),
};
/// A capability: [`npm_prefix_writable`].
pub const NPM_PREFIX: Tool = Tool {
    name: "npm-prefix",
    probe: Some(npm_prefix_writable),
};

// A test that pins one refusal recognises the others its action can give: the library's file,
// compiled into this binary too, like `box_script` (SKEIN-946).
#[path = "../../src/testutil/refusal.rs"]
mod refusal;
#[allow(unused_imports)]
pub use refusal::{pinned_refusal, NO_CURL, NO_OPENSSL};

// ---------------------------------------------------------------------------------------------
// A port only this fixture can be answering on (SKEIN-1959)
// ---------------------------------------------------------------------------------------------

/// A loopback port for a fixture whose server is stopped and started again on the same number,
/// which no other test can be listening on while this is held.
///
/// **Why not the kernel's pick, released.** That number comes from the ephemeral range, which is
/// where every other test's `bind(0)` and every outgoing connection's source port also come from.
/// A fixture that stops its server and starts it again leaves the number free in between, and in
/// the parallel suite another test's server took it: `cliclient` then found "something still
/// answers" with its own server stopped (CI run 49614403722, coverage), and once its verb probed
/// a server that refused its token, so the verb was refused before it reached its own server, and
/// the line the test reads in its server's log was never written (run 49614010329).
///
/// **What makes the number this fixture's.** It is below the kernel's ephemeral range
/// (`/proc/sys/net/ipv4/ip_local_port_range` on Linux, 49152 elsewhere), so no `bind(0)` or
/// `connect` is ever handed it, and a lock on a file named for it, held for as long as this is,
/// keeps every other fixture that picks the same way, in any test process on the machine, off it.
/// The lock goes with the process however it ends, so a killed run leaves nothing to clear.
pub struct FixturePort {
    pub port: u16,
    _lock: std::fs::File,
}

/// See [`FixturePort`].
pub fn fixture_port() -> FixturePort {
    let ephemeral_from = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<u32>().ok())
        .unwrap_or(49152);
    // The half below the ephemeral range, and never the privileged ports.
    let low = (ephemeral_from / 2).max(1024);
    let span = ephemeral_from.saturating_sub(low).max(1);
    let shared = Path::new("/tmp/skein-test-ports");
    let dir = match std::fs::create_dir_all(shared) {
        Ok(()) => shared.to_path_buf(),
        Err(_) => std::env::temp_dir().join("skein-test-ports"),
    };
    std::fs::create_dir_all(&dir).expect("a directory for the fixture ports' locks");
    // Where to start looking: different for each call, so two fixtures rarely try the same
    // number first. The lock, not this, is what keeps them apart.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let start = (nanos ^ std::process::id().wrapping_mul(2_654_435_761)) % span;
    for step in 0..span {
        let port = (low + (start + step) % span) as u16;
        let Ok(lock) = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{port}.lock")))
        else {
            continue;
        };
        if !skein::state::locks::try_take(&lock).unwrap_or(false) {
            continue;
        }
        // Held by nothing of ours; something that is not a test may still be listening there.
        if std::net::TcpListener::bind(("0.0.0.0", port)).is_err() {
            continue;
        }
        return FixturePort { port, _lock: lock };
    }
    panic!(
        "no port below {ephemeral_from} is free and unlocked in {}",
        dir.display()
    );
}

/// A port number nothing is listening on as this returns: the kernel's own pick, released.
///
/// **Not an address that refuses** — [`refusing`] is that — **and not the address of a server a
/// test spawns** — that server is handed its socket, or a [`fixture_port`] is held for it. The
/// number is back in the ephemeral range from the instant it is returned, where every other
/// test's `bind(0)` and every outgoing connection's source port come from, so anything may be on
/// it a moment later. Spawning a server on it lost that race (SKEIN-526); pointing a client at it
/// to be refused lost it too, when a sibling's server took the number and the client got an
/// answer, or a hang, instead (SKEIN-795, SKEIN-1963).
///
/// What is left is a number whose taker does not matter: one the real doorway binds for itself and
/// retries on `EADDRINUSE`, one a stand-in never binds, or one a port helper is asked about when
/// any answer it gives will do. A helper test that needs the number to stay free until the helper
/// reads it holds a [`fixture_port`] instead (SKEIN-1966).
pub fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A loopback port where a connection is **refused**, for as long as this is held (SKEIN-795).
///
/// A socket bound and never listened on: the kernel answers a connection to it with a reset, which
/// is "nothing is running there", and it keeps the number from everyone else while it is held. It
/// does not set `SO_REUSEADDR`, so no later `bind` can share the port (Linux lets two sockets share
/// one only when both asked to), and `connect`'s own choice of an ephemeral port skips a port that
/// was bound explicitly. [`free_port`] gives the number back instead, and a sibling took it: the
/// server suite's warden check connected and timed out reading (SKEIN-795), and `fleet_move`'s
/// failed fetch could have heard an answer where it was meant to be refused (SKEIN-1963).
///
/// **Held for the whole test**, not read once for its number: drop it and it is [`free_port`].
pub struct Refusing {
    fd: std::os::fd::RawFd,
    pub port: u16,
}

impl Drop for Refusing {
    fn drop(&mut self) {
        // SAFETY: `fd` is the socket `refusing` opened, owned by this value alone.
        unsafe { libc::close(self.fd) };
    }
}

/// See [`Refusing`].
pub fn refusing() -> Refusing {
    // SAFETY: plain socket calls on a descriptor this function opens and either returns inside
    // `Refusing` or closes before it panics; the address structures are fully initialised before
    // they are read.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        assert!(fd >= 0, "a socket: {}", std::io::Error::last_os_error());
        let failed = |what: &str| -> ! {
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            panic!("{what}: {e}")
        };
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_addr.s_addr = u32::from(std::net::Ipv4Addr::LOCALHOST).to_be();
        let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        if libc::bind(fd, &addr as *const _ as *const libc::sockaddr, len) != 0 {
            failed("binding 127.0.0.1:0");
        }
        if libc::getsockname(fd, &mut addr as *mut _ as *mut libc::sockaddr, &mut len) != 0 {
            failed("reading the bound port");
        }
        Refusing {
            fd,
            port: u16::from_be(addr.sin_port),
        }
    }
}

fn which(tool: &str, path: &str) -> String {
    let out = Command::new("/usr/bin/env")
        .args(["sh", "-c", &format!("command -v {tool} || true")])
        .env("PATH", path)
        .output()
        .expect("look a tool up");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Fill `dir`, to stand first on a `PATH`, with every program `real_path` has: each writes its name
/// to `$SKEIN_SPAWN_LOG` and then runs. Every program and not a list of them, because the point of
/// the count is to notice a fork nobody predicted. `$SKEIN_REAL_PATH` is put back first, so what
/// the program goes on to fork itself is not counted.
///
/// `sbx` is there whether or not this machine has it, counted and never run: only the warden runs
/// it, so a tick that forks one is a regression.
pub fn counting_path(dir: &Path, real_path: &str) {
    std::fs::create_dir_all(dir).unwrap();
    // Absolute, so the wrapper's own interpreter is not looked up through the PATH it is part of.
    let bash = which("bash", real_path);
    let wrapper = dir.join("sbx");
    write_executable(
        &wrapper,
        format!(
            "#!{bash}\nname=${{0##*/}}\nprintf '%s\\n' \"$name\" >> \"$SKEIN_SPAWN_LOG\"\n\
             [ \"$name\" = sbx ] && exit 0\n\
             export PATH=\"$SKEIN_REAL_PATH\"\nexec \"$name\" \"$@\"\n"
        ),
    );
    for programs in std::env::split_paths(real_path) {
        let Ok(programs) = std::fs::read_dir(programs) else {
            continue;
        };
        for program in programs.flatten() {
            // A name an earlier directory has already given is there: the same wrapper serves it.
            let _ = std::os::unix::fs::symlink(&wrapper, dir.join(program.file_name()));
        }
    }
    assert!(
        dir.join("bash").exists() && dir.join("git").exists(),
        "no program was found on {real_path}, so nothing would be counted"
    );
}
