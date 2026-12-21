//! What one box's home can do to another's, from inside started boxes (SKEIN-963, SKEIN-968,
//! SKEIN-1350): the sandbox's caches reach no box, a binary one box plants is not what another
//! runs, the shared toolchain is still seen under the private overlay, and the npm prefix the
//! agent runs from is read-only inside a box.
//!
//! Each box's home is made from the sandbox's `$HOME`, which here is the fixture's. What a box
//! may write is asked by writing it and then looking from outside, at the sandbox's copy and the
//! box's own home, and from a second box started over the same sandbox home.

use super::*;
use realbox::{said_for, RealFleet};

const SHARED_BIN: &str = "skein-test-shared-agent";
const SHARED: &str = "#!/bin/sh\nprintf %s shared\n";

/// Skip unless this machine can host a box.
fn can_host() -> bool {
    if !bwrap_works() || !have("tmux") {
        skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so what one box's home \
             can do to another's was NOT checked in a started box",
        );
        return false;
    }
    true
}

/// A fleet whose sandbox home holds a command on `~/.local/bin`, a library under `~/.local/lib`
/// and a `~/.local/state`, as the fleet's own does.
fn homes_fleet(tag: &str) -> RealFleet {
    let f = RealFleet::realbox(tag);
    let home = &f.sandbox_home;
    for p in [".local/lib/skein-test-pkg", ".local/state/skein"] {
        fs::create_dir_all(home.join(p)).unwrap();
    }
    crate::common::write_executable(home.join(".local/bin").join(SHARED_BIN), SHARED);
    // A library rather than a binary, because "the tools are not lost" is about the whole 1.1 GB
    // under `~/.local` and not only about what is on PATH.
    fs::write(home.join(".local/lib/skein-test-pkg/VERSION"), "1.0\n").unwrap();
    f
}

/// **The sandbox's `~/.cargo`, `~/.rustup` and `~/.npm` reach no box** (SKEIN-1350). They were
/// once bound read-write into every box, whatever repo it belonged to. `~/.npm/_npx` is where
/// `npx` installs a package and then runs it from on later calls, and cargo compiles whatever is in
/// `~/.cargo/registry/src` without checking it again, so one box could put code there that a box of
/// any other repo ran. The boxes of one repo share a cache of their repo's instead
/// (`repotools.rs`).
///
/// One started box writes each; the sandbox's copy is unchanged and a second box reads the
/// sandbox's, not the first box's. The first box reads its own write back, so the second's
/// answer is not green because the write never happened.
///
/// What would make it fail: `share_paths=(".cargo" ".rustup" ".npm")` and its bind loop put back in
/// the launcher (the sandbox's copy says `planted`, and so does the second box).
#[test]
fn the_sandboxs_cargo_and_npm_reach_no_box() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = homes_fleet("homes-caches");
    let files = [
        ("npx", ".npm/_npx/0123/node_modules/skein-test/cli.js"),
        ("cargo", ".cargo/registry/src/skein-test/build.rs"),
        ("rustup", ".rustup/toolchains/skein-test/bin/rustc"),
    ];
    for (_, rel) in files {
        let p = f.sandbox_home.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "shared").unwrap();
    }
    let mut plant = String::new();
    let mut read = String::new();
    for (key, rel) in files {
        plant.push_str(&format!(
            "mkdir -p \"$(dirname \"$HOME/{rel}\")\" 2>/dev/null; \
             printf planted > \"$HOME/{rel}\" 2>/dev/null && \
             printf '{key} %s\\n' \"$(cat \"$HOME/{rel}\")\" || echo '{key} no'\n"
        ));
        read.push_str(&format!(
            "printf '{key} %s\\n' \"$(cat \"$HOME/{rel}\" 2>/dev/null || echo none)\"\n"
        ));
    }
    let planted = f.run("web-main", None, &[], &plant);
    let other = f.run("other-main", None, &[], &read);
    for (key, rel) in files {
        assert_eq!(
            said_for(&planted, key),
            "planted",
            "a box could not write its own {rel} at all, so the second box's answer below would \
             prove nothing:\n{planted}"
        );
        assert_ne!(
            said_for(&other, key),
            "planted",
            "a second box read the {rel} the first one wrote: the sandbox's copy is shared \
             read-write into every box again (SKEIN-1350):\n{other}"
        );
        assert_eq!(
            fs::read_to_string(f.sandbox_home.join(rel)).unwrap(),
            "shared",
            "a box's write reached the SANDBOX's {rel}, which every box of every repo would read"
        );
    }
}

/// **A binary one box plants on its PATH is not what another box runs** (SKEIN-963: persistent
/// cross-box code execution through `~/.local/bin`, the first entry of every box's PATH).
///
/// Which of the launcher's two branches ran decides what the planting box may do: on a bwrap that
/// can overlay, its write is redirected into its own upper layer and it runs its own binary; on one
/// that cannot, `~/.local` is bound read-only and the write is refused. Either way the second box
/// runs the sandbox's binary off its PATH, and the sandbox's copy is unchanged. The fallback is
/// forced on every machine by `isolation_bwrap::homes`.
///
/// What would make it fail: `.local` back in the shared, read-write binds (the second box runs
/// `planted`, and the sandbox's copy says so too).
#[test]
fn a_binary_one_box_plants_is_not_what_another_box_runs() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = homes_fleet("homes-plant");
    let plant = format!(
        "printf '#!/bin/sh\\nprintf %%s planted\\n' > \"$HOME/.local/bin/{SHARED_BIN}\" 2>/dev/null \
           && chmod 755 \"$HOME/.local/bin/{SHARED_BIN}\" \
           && printf 'wrote yes\\n' || printf 'wrote no\\n'\n\
         printf 'ran %s\\n' \"$({SHARED_BIN} 2>/dev/null || echo none)\"\n"
    );
    let run = format!("printf 'ran %s\\n' \"$({SHARED_BIN} 2>/dev/null || echo none)\"\n");
    let planted = f.run("web-main", None, &[], &plant);
    let expect_own = if said_for(&planted, "wrote") == "yes" {
        "planted"
    } else {
        "shared"
    };
    assert_eq!(
        said_for(&planted, "ran"),
        expect_own,
        "the planting box does not run what its own `~/.local/bin` holds after its write \
         (`wrote` says whether the write was allowed):\n{planted}"
    );
    let other = f.run("other-main", None, &[], &run);
    assert_eq!(
        said_for(&other, "ran"),
        "shared",
        "a second box ran the binary the first one planted on its PATH — this is SKEIN-963, \
         persistent cross-box code execution through `~/.local/bin`:\n{planted}\n{other}"
    );
    assert_eq!(
        fs::read_to_string(f.sandbox_home.join(".local/bin").join(SHARED_BIN)).unwrap(),
        SHARED,
        "a box's write reached the SANDBOX's copy of the shared toolchain — the lower layer is \
         writable, so every box gets it at its next start"
    );
}

/// **A box still sees and runs the shared toolchain under its private `~/.local`, and its
/// `~/.local/state` is its own and on disk** (SKEIN-963). The fix for one box planting in
/// another's PATH must not take the agent CLI and the `pip --user` packages away from every box,
/// and the stamp `sync-install.sh` keeps in `~/.local/state` must outlast a restart: a write into
/// the overlay's tmpfs upper layer succeeds too, and is gone at the next start.
///
/// What would make it fail: `.local` bound empty or private (`onpath`, `ran` and `lib` are
/// `none`); `.local/state` left to ride in the overlay (the stamp is not in the box's own home on
/// disk); `.local/state` shared (the stamp is in the sandbox's).
#[test]
fn a_box_still_sees_the_shared_toolchain_under_its_private_overlay() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    let f = homes_fleet("homes-lower");
    let probe = format!(
        "printf 'onpath %s\\n' \"$(command -v {SHARED_BIN} || echo none)\"\n\
         printf 'ran %s\\n' \"$({SHARED_BIN} 2>/dev/null || echo none)\"\n\
         printf 'lib %s\\n' \"$(cat \"$HOME/.local/lib/skein-test-pkg/VERSION\" 2>/dev/null || echo none)\"\n\
         printf 'state %s\\n' \"$(echo mine > \"$HOME/.local/state/skein-test-stamp\" \
           && echo wrote || echo no)\"\n"
    );
    let seen = f.run("web-main", None, &[], &probe);
    assert_eq!(
        said_for(&seen, "onpath"),
        f.sandbox_home
            .join(".local/bin")
            .join(SHARED_BIN)
            .display()
            .to_string(),
        "the shared toolchain is not on the box's own PATH any more, so a box has lost the agent \
         CLI and everything else installed outside it:\n{seen}"
    );
    assert_eq!(
        said_for(&seen, "ran"),
        "shared",
        "the file resolved but did not run, so the lower layer is visible and not usable:\n{seen}"
    );
    assert_eq!(
        said_for(&seen, "lib"),
        "1.0",
        "a library under `~/.local/lib` is gone — the overlay is showing only what is on PATH:\n{seen}"
    );
    assert_eq!(
        said_for(&seen, "state"),
        "wrote",
        "the box cannot write `~/.local/state`, where sync-install.sh keeps its stamp:\n{seen}"
    );
    assert_eq!(
        fs::read_to_string(
            f.box_root("web-main")
                .join("home/.local/state/skein-test-stamp")
        )
        .unwrap_or_default()
        .trim(),
        "mine",
        "the box's `~/.local/state` write did not reach its own private home, so it went to the \
         overlay's tmpfs upper layer and will be gone at the next restart"
    );
    assert!(
        !f.sandbox_home
            .join(".local/state/skein-test-stamp")
            .exists(),
        "one box's work-tracker stamp landed in the SANDBOX's `~/.local/state`, where it answers \
         for every other box"
    );
}

/// **The npm prefix `box_path` puts second on every box's PATH is read-only inside a box**
/// (SKEIN-968). `/usr/local/share/npm-global` is owned by uid 1000, the uid every box runs as, and
/// `which -a claude` answers from it: one box's write there is the agent every box runs.
///
/// Where this test runs, this process can write there (`common::npm_prefix_writable`, a real write
/// rather than `test -w`), so a box that cannot is the cover at work and not a machine that never
/// had the hole. Nothing here writes into it: the box asks `test -w`, and a test that proved the
/// point by planting a file would be planting it in the machine's real agent.
///
/// What would make it fail: the launcher's read-only bind of the prefix deleted.
#[test]
fn the_npm_prefix_a_box_runs_the_agent_from_is_read_only_inside_it() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !can_host() {
        return;
    }
    const PREFIX: &str = "/usr/local/share/npm-global";
    if !crate::common::npm_prefix_writable() {
        skip(
            "no write lands under /usr/local/share/npm-global here (there is none, or it is already \
             unwritable by this user), so nothing can tell a working cover from a machine that \
             never had the hole",
        );
        return;
    }
    let f = homes_fleet("homes-npmglobal");
    let covered = f.run(
        "web-main",
        None,
        &[],
        &format!(
            "printf 'prefix %s\\n' \"$([ -w {PREFIX} ] && echo writable || echo read-only)\"\n"
        ),
    );
    assert_eq!(
        said_for(&covered, "prefix"),
        "read-only",
        "a box can write {PREFIX} — the directory `box_path` puts second on every box's PATH and \
         the one `which -a claude` answers with:\n{covered}"
    );
}
