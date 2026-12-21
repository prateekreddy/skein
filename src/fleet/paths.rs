//! Path builders for the fleet root, the private secrets directory, and each box's own
//! root, socket and pidfile.

use super::*;

/// Where box roots live inside the fleet sandbox.
///
/// Deliberately not under `$HOME` or `/tmp`: `box-session.sh` binds the box's own directories over
/// both, so a root beneath either would be visible only from inside the box that owns it — and the
/// tmux socket and anchor pidfile that skein reads from outside live in this root.
///
/// `$SKEIN_FLEET_ROOT` overrides it, in the same spirit as `$SKEIN_LAUNCH_CMD`:
/// `/boxes` needs root to create, so without this seam the launch path could only ever be exercised
/// against a real sandbox — which is precisely the part that kept going untested.
pub fn fleet_root() -> String {
    crate::util::fleet_root()
}

/// Where the launcher is installed inside the fleet sandbox.
pub fn box_session_path() -> String {
    format!("{}/.skein/box-session.sh", fleet_root())
}

/// Where the docker shim's body is installed (SKEIN-1518, slice 7). Beside the launcher, because
/// the launcher reads it from its own directory at every box start, and a launcher that cannot
/// find it starts no box rather than one with a `docker` that stamps nothing.
pub fn docker_shim_path() -> String {
    format!("{}/.skein/docker-shim.sh", fleet_root())
}

/// Where the `gh` shim's body is installed, beside the launcher for [`docker_shim_path`]'s reason.
pub fn gh_shim_path() -> String {
    format!("{}/.skein/gh-shim.sh", fleet_root())
}

/// Where the `git` shim's body is installed, beside the launcher for [`docker_shim_path`]'s reason.
pub fn git_shim_path() -> String {
    format!("{}/.skein/git-shim.sh", fleet_root())
}

/// Where the `sudo` shim's body is installed, beside the launcher for [`docker_shim_path`]'s reason.
pub fn sudo_shim_path() -> String {
    format!("{}/.skein/sudo-shim.sh", fleet_root())
}

/// Where the `rustup` shim's body is installed, beside the launcher for [`docker_shim_path`]'s
/// reason.
pub fn rustup_shim_path() -> String {
    format!("{}/.skein/rustup-shim.sh", fleet_root())
}

/// Where git's credential helper is installed. Beside the launcher, because every box's gitconfig
/// names this path and a box that cannot find it falls back to having no credential at all.
pub fn git_credential_helper_path() -> String {
    format!("{}/.skein/git-credential-skein", fleet_root())
}

/// **The directory that covers every secret skein keeps inside the sandbox.**
///
/// `.skein` itself is `--ro-bind`ed into every box, so a file placed directly in it is readable by
/// every box in the fleet — a read-only bind is still a read. The launcher used to answer that one
/// file at a time, binding an empty file over `fleet-agent.token` alone, and the file the next
/// credential was written to was covered by nobody: the review credential sat in the open, mode
/// 600, on a fleet where every box runs as uid 1000, for the life of the fleet.
///
/// Enumerating the secrets in a readable directory is the shape of that bug. This is the other way
/// round: one directory holds them all, `box-session.sh` puts a single `--tmpfs` over it, and a
/// secret added later is covered by having been put in the right place rather than by somebody
/// remembering to add a line to the launcher. A privileged box skips the tmpfs, exactly as it skips
/// the per-file cover today.
///
/// The mode on the files is not what protects them and never was — every box is the same uid — so
/// what makes this work is the mount and nothing else.
pub fn fleet_private_dir() -> String {
    fleet_private_dir_in(&fleet_root())
}

/// [`fleet_private_dir`] against a fleet root that is **not** `$SKEIN_FLEET_ROOT`.
///
/// One spelling of `.skein/private`, reachable by a caller that has a root in its hand rather than
/// in its environment. Both kinds exist: skein resolves the root from the environment, and a test
/// fixture builds one per test and cannot put it in the environment without racing every other test
/// in the binary — `util::fleet_root` refuses an unpinned test process outright (SKEIN-690), so the
/// alternative to this parameter is a literal in the fixture, which is the thing that goes stale.
///
/// It was a literal in three fixtures until the socket moved under here, and one of them —
/// `tests/server/fixture.rs::stop_doorway` — kills a tmux server with it. A stale literal there does not
/// fail; it silently stops killing anything, and the suite leaks a tmux server, a supervisor shell
/// and a python per test.
pub fn fleet_private_dir_in(fleet_root: &str) -> String {
    format!("{fleet_root}/.skein/private")
}

/// Where skein's secrets used to live inside the sandbox, so that they can be **removed**.
///
/// A credential is not moved by writing it somewhere else; it is moved by writing it somewhere else
/// and taking the old one away. Every fleet running before that move has a readable copy at this
/// path and it stays valid — the review credential is the owner's own GitHub token, which nothing
/// rotates — so a fleet that only gained the new location would have the same secret in the covered
/// place and in the open, which is ISO-2 with an extra step.
///
/// **Measured on a live fleet while this was being written**: `review-github.token`, mode 600, two
/// days old, in the half of `.skein` every box can read. The launcher's cover hides `private/`; it
/// cannot hide a file that is not in it.
///
/// **The agent's token was the other entry here, and went with the agent** (SKEIN-521). The sweep
/// did not go with it: its caller was the agent install, which is the accident this corrects — the
/// list is about what a PREVIOUS build left behind, so it belongs on a path that runs on every
/// server start rather than on one that has been deleted. [`heal_fleet`] is that path.
///
/// They exist for exactly as long as a fleet can be upgraded from a build that predates the move.
/// When that stops being true this function and its one caller go, and nothing else changes.
pub(super) fn stale_sandbox_secrets() -> Vec<String> {
    vec![format!("{}/.skein/review-github.token", fleet_root())]
}

/// Where the provisioning script is installed inside the fleet sandbox.
///
/// Beside the launcher rather than in `~/.local/bin` (where the kit puts it) for two reasons: a box
/// binds its own `$HOME` over the sandbox's, and the fleet sandbox is created without a kit at all,
/// so nothing would have put it there. Under `--dev-bind / /` this path reads the same from inside
/// every box as it does from the sandbox.
pub fn box_provision_path() -> String {
    format!("{}/.skein/skein-startup.sh", fleet_root())
}

/// Where the browser-linking script is installed: beside the provisioning script, which runs it at
/// each start, and the same path inside every box, where `.skein` is read-only (SKEIN-1355).
pub fn box_link_browsers_path() -> String {
    format!("{}/.skein/skein-link-browsers.sh", fleet_root())
}

/// One box's root inside the fleet sandbox. Every path skein derives for a box hangs off this, so a
/// name containing `..` would escape the layout entirely — which is why it takes a [`Name`], minted
/// where the name entered, rather than a string a caller was trusted to have checked (SKEIN-1841).
pub fn box_root(name: &Name) -> String {
    format!("{}/{name}", fleet_root())
}

/// The box's tmux socket — the same path inside the namespace and out, which is what lets skein
/// list, attach to and kill a box without entering it first.
pub fn box_sock(name: &Name) -> String {
    format!("{}/session.sock", box_root(name))
}

/// The file `box-session.sh` writes the box's anchor pid to. Read from outside, so it must sit in
/// the box root rather than in the box's private `/tmp`.
pub fn box_pidfile(name: &Name) -> String {
    format!("{}/anchor.pid", box_root(name))
}

/// **The old fleet agent's token, removed from the top of the fleet's `.skein`** (SKEIN-2014), and a
/// line for the server's log saying so; nothing when it is not there, which is every start after the
/// first.
///
/// The agent went in SKEIN-573 and nothing in this tree reads the file: what still spells the name
/// is the home's copy (`volume::INSTANCE_SCOPED`, which a migration does not carry), a classifier
/// that knows the name is a secret (`volume::plan`), and fixtures under `private/`. But `.skein` is
/// bound read-only into every covered box with only `private/` cut out, so on a fleet installed
/// before the agent went, every box could read it. Removed, not moved: a credential nothing
/// accepts is worth nothing to keep. Only a plain file or a link at that one name, never followed.
pub fn remove_dead_agent_token() -> Vec<String> {
    let path = std::path::PathBuf::from(format!("{}/.skein/fleet-agent.token", fleet_root()));
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Vec::new();
    };
    if meta.is_dir() {
        return vec![format!(
            "{} is a directory, so it is left; it is not anything skein made",
            path.display()
        )];
    }
    vec![match std::fs::remove_file(&path) {
        Ok(()) => format!(
            "removed {}, the token of a fleet agent this skein no longer runs, which every box \
             could read",
            path.display()
        ),
        Err(e) => format!(
            "{} could not be removed ({e}); every box can read it, so remove it by hand",
            path.display()
        ),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// **The dead agent token is removed from the top of `.skein` once, and nothing else is
    /// touched** (SKEIN-2014): the token under `private/`, a file beside it, and the target of a
    /// link planted at the name all stay. What would make it fail: the removal not running (the
    /// token is still there), a second start saying something, or a link followed (its target is
    /// gone).
    #[test]
    fn the_dead_agent_token_is_removed_once_and_nothing_beside_it_is() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let skein = dir.join("fleet/.skein");
        let private = std::path::PathBuf::from(fleet_private_dir());
        std::fs::create_dir_all(&private).unwrap();
        let token = skein.join("fleet-agent.token");
        std::fs::write(&token, "skein-test-dead-agent").unwrap();
        std::fs::write(private.join("fleet-agent.token"), "kept").unwrap();
        std::fs::write(skein.join("fleet-agent.py"), "kept").unwrap();

        let said = remove_dead_agent_token();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("removed "), "{said:?}");
        assert!(
            std::fs::symlink_metadata(&token).is_err(),
            "the token is still there"
        );
        assert!(private.join("fleet-agent.token").exists());
        assert!(skein.join("fleet-agent.py").exists());
        assert!(
            remove_dead_agent_token().is_empty(),
            "a second start said something"
        );

        let target = dir.join("elsewhere");
        std::fs::write(&target, "kept").unwrap();
        std::os::unix::fs::symlink(&target, &token).unwrap();
        assert_eq!(remove_dead_agent_token().len(), 1);
        assert!(
            std::fs::symlink_metadata(&token).is_err(),
            "the link is still there"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "kept",
            "the link was followed"
        );
    }

    /// The pool directory must not read as a box.
    #[test]
    fn dockers_pool_is_hidden_from_the_box_enumeration_it_sits_beside() {
        // Locked and pinned, both halves. `$SKEIN_FLEET_ROOT` is process-global and this test only
        // READS it — which was already a race against the setters in this file, and is a loud one
        // now that `util::fleet_root` refuses an unset root instead of answering `/boxes`: the
        // window a setter leaves when it removes the variable used to be harmless and is now a
        // panic. A reader has to take the lock too (SKEIN-690).
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let root = docker_data_root();
        assert!(
            root.rsplit('/').next().is_some_and(|n| n.starts_with('.')),
            "every box is enumerated with `{}/*/`, which a non-dot directory would match — and a \
             directory read as a box is one nothing can say where its work came from: {root}",
            fleet_root()
        );
        assert!(
            root.starts_with(&fleet_root()),
            "the pool has to be on the boxes' own filesystem or it is not one pool: {root}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// A resize copies the box, it does not rebuild it — so the archive has to be the whole box, and
    /// it has to land somewhere that outlives the VM being destroyed.
    #[test]
    fn a_resize_copies_the_whole_box_to_a_place_the_rebuild_cannot_reach() {
        // `box_state` reads $SKEIN_HOME, which is process-global: without the lock this races any
        // other test that points it somewhere, and fails for a reason having nothing to do with resize.
        let _g = env_lock();
        // Pinned, because what this exercises resolves `config::skein_home`, which refuses an
        // unpinned test rather than answering with the real `~/.skein` (SKEIN-626).
        let skein_home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &skein_home);
        // And the fleet root beside it, for the same reason: `util::fleet_root` refuses an
        // unpinned test rather than answering `/boxes`, which on any machine running skein is the
        // live fleet (SKEIN-690).
        std::env::set_var("SKEIN_FLEET_ROOT", skein_home.join("fleet"));
        let archive = box_archive(&crate::util::Name::new("web-main").unwrap(), "resize-x");

        // On the host, under the box's own state directory — mounted into the sandbox precisely so
        // it survives one. A copy written anywhere under the fleet root would die with the very
        // thing it exists to outlive.
        assert!(
            archive.starts_with(
                &crate::state::boxes::of_box(&crate::config::skein_home(), "web-main")
                    .display()
                    .to_string()
            ),
            "the copy belongs beside the box's other durable host state: {archive}"
        );
        assert!(
            !archive.starts_with(&fleet_root()),
            "never under {}, which `sbx rm -f` destroys",
            fleet_root()
        );

        let script = archive_script(&crate::util::Name::new("web-main").unwrap(), &archive);
        // The whole box, `/tmp` and all: `tar -C <root> … .` rather than naming `tree` and `home`,
        // so a resize is invisible to whatever the agent had half-finished in scratch space.
        assert!(
            script.contains(&format!(
                "tar -C {} ",
                sh_quote(&box_root(&crate::util::Name::new("web-main").unwrap()))
            )),
            "the archive is taken from the box root, whole: {script}"
        );
        // The one exclusion that matters. `anchor.pid` names a process in the VM about to be
        // destroyed; restored, it would have the box claim a namespace that was never recreated.
        // Sockets need no exclusion — tar skips them and warns, which is right for a tmux socket
        // whose server is about to die, and `--warning=no-file-ignored` keeps that off the console.
        assert!(
            script.contains("--exclude=./anchor.pid"),
            "a stale anchor pid must not survive the rebuild: {script}"
        );
        assert!(
            !script.contains("--exclude=./tmp") && !script.contains("--exclude=./home"),
            "nothing else is excluded — an exact copy is the point: {script}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **Every secret skein keeps inside the sandbox is under one directory, and the launcher
    /// covers that directory** — ISO-2, and the reason it is a placement test at all.
    ///
    /// The literal is shared with `box-session.sh`, which puts a single `--tmpfs` over exactly this
    /// path. Two spellings of it is a cover that misses, so the string is asserted here rather than
    /// only read: a rename on either side has to fail somewhere, and the alternative is a
    /// credential in the open with every test still green.
    ///
    /// The literal is the DEFAULT's, asserted through [`fleet_private_dir_in`] with
    /// [`crate::util::DEFAULT_FLEET_ROOT`] in hand; the environment is pinned at a fixture, because a
    /// test may not pin the live fleet root (SKEIN-676).
    #[test]
    fn every_secret_skein_keeps_in_the_sandbox_is_under_one_covered_directory() {
        let _g = crate::testutil::env_lock();
        let fixture = crate::testutil::tempdir();
        let root = fixture.to_str().unwrap();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", root);
        let private = fleet_private_dir();
        let stale = stale_sandbox_secrets();
        drop(env);

        assert_eq!(
            fleet_private_dir_in(crate::util::DEFAULT_FLEET_ROOT),
            "/boxes/.skein/private"
        );
        assert_eq!(private, fleet_private_dir_in(root));
        // The paths the upgrade has to REMOVE, and none of them may be one it writes: a stale-path
        // helper that returned a current location would delete what it had just installed. The
        // agent's token was the other entry and went with the agent (SKEIN-521); the review
        // credential is still the owner's own GitHub token, which nothing rotates, so an upgraded
        // fleet still has a readable copy to take away.
        assert_eq!(
            stale,
            vec![format!("{root}/.skein/review-github.token")],
            "the readable copies an upgraded fleet still holds are not the ones being removed"
        );
        assert!(
            !stale.iter().any(|p| p.starts_with(&private)),
            "the sweep would delete a credential skein had just written under the cover: {stale:?}"
        );
    }

    // The layout is load-bearing rather than cosmetic: box-session.sh binds the box's own /tmp and
    // $HOME over the sandbox's, so anything skein must read from OUTSIDE the box — the tmux socket
    // and the anchor pid — has to live somewhere neither bind covers.
    ///
    /// **Under `env_lock`, because every path here is read out of `$SKEIN_FLEET_ROOT`.** Half a
    /// dozen tests in this file and one in `sandbox` set that variable around a fixture root, and
    /// they take the lock; this one only READ it and did not, so it saw whichever fixture root was
    /// current and failed with `/tmp/skein-test-…/boxes/web-main escaped the layout` — about one
    /// run in three, on a machine with enough cores to overlap them. A reader has to take the lock
    /// too: a lock only one side holds is not one.
    ///
    /// **And it splits the question in two, because a test may not pin the live fleet root**
    /// (SKEIN-676). It once pinned `$SKEIN_FLEET_ROOT` at `/boxes` and trusted a comment that
    /// nothing here opens a path; `util::fleet_root` now refuses that. Every path below is the root
    /// plus a suffix, so the shipped layout avoids the binds when (1) each path is its root plus
    /// that suffix, asserted under a fixture root, and (2) the shipped root itself is under neither
    /// `/tmp` nor a `/home`, asserted on [`crate::util::DEFAULT_FLEET_ROOT`] without the
    /// environment. A path that stopped deriving from the root fails (1); a default moved under
    /// `/tmp` fails (2).
    #[test]
    fn a_boxs_paths_avoid_everything_its_namespace_binds_over() {
        let _g = crate::testutil::env_lock();
        let fixture = crate::testutil::tempdir();
        let root = fixture.to_str().unwrap();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", root);
        for path in [
            box_root(&crate::util::Name::new("web-main").unwrap()),
            box_sock(&crate::util::Name::new("web-main").unwrap()),
            box_pidfile(&crate::util::Name::new("web-main").unwrap()),
            box_session_path(),
        ] {
            assert!(
                path.starts_with(&format!("{root}/")),
                "{path} escaped the layout"
            );
            assert!(
                !path[root.len()..].contains("/home/"),
                "{path} is under a private HOME"
            );
        }
        assert_eq!(
            box_sock(&crate::util::Name::new("web-main").unwrap()),
            format!("{root}/web-main/session.sock")
        );
        assert_eq!(
            box_pidfile(&crate::util::Name::new("web-main").unwrap()),
            format!("{root}/web-main/anchor.pid")
        );
        drop(env);

        let shipped = crate::util::DEFAULT_FLEET_ROOT;
        assert!(
            !format!("{shipped}/").starts_with("/tmp/"),
            "{shipped} is under the private /tmp"
        );
        assert!(
            !shipped.contains("/home/"),
            "{shipped} is under a private HOME"
        );
    }

    /// **A box clones the branch it needs, not every branch the repo has** — and can still get the
    /// rest when it wants them.
    ///
    /// Asked for in these words: "do not pull the entire git tree, just pull the branch, if needed
    /// the agent can pull the rest." A plain `git clone` brings every branch; on the fleet this was
    /// measured against, the mirrors run to 134 MB and each box paid for all of it.
    ///
    /// The second half is the part that is easy to get wrong. `--single-branch` does not only
    /// narrow the clone — it narrows `remote.origin.fetch` to that one branch, so a later
    /// `git fetch` in the box would go on bringing nothing and the agent could NOT pull the rest.
    /// Widening the refspec back is what turns a smaller clone into a lazier one.
    ///
    /// **What would make this fail:** dropping `--single-branch` lands `other` at clone time, so
    /// the first assertion goes; dropping the `git config remote.origin.fetch` line leaves the
    /// narrow refspec, `git fetch` brings nothing, and the second one goes.
    #[test]
    fn a_box_clones_one_branch_and_can_still_fetch_the_rest() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(&dir));

        let run = |script: &str| {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .output()
                .expect("sh")
        };
        // Two branches, so "only one arrived" is a fact about the clone rather than about a remote
        // that had nothing else to give.
        let git = "git -c user.email=t@example.com -c user.name=test -c init.defaultBranch=main";
        let remote = dir.join("remote.git");
        let seed = dir.join("seed");
        let made = run(&format!(
            "set -e; git init --bare -q -b main {r}; {git} init -q {s}; cd {s}; \
             echo hello > README.md; {git} add -A; {git} commit -qm seed; \
             {git} remote add origin {r}; {git} push -q origin main; \
             {git} checkout -qb other; echo more >> README.md; {git} commit -qam other; \
             {git} push -q origin other",
            r = remote.display(),
            s = seed.display(),
        ));
        if !made.status.success() {
            // Cleared before the refusal, so the panic `skip` raises under
            // `$SKEIN_TESTS_NO_SKIP` unwinds with this variable already put back.
            std::env::remove_var("SKEIN_FLEET_ROOT");
            crate::testutil::skip("no usable git here");
            return;
        }

        let script = clone_script(
            &crate::util::Name::new("clone-probe").unwrap(),
            &remote.to_string_lossy(),
            "main",
            "feat/x",
            "",
        );
        let cloned = run(&script);
        assert!(
            cloned.status.success(),
            "the clone script failed: {}",
            String::from_utf8_lossy(&cloned.stderr)
        );

        let tree = format!(
            "{}/tree",
            box_root(&crate::util::Name::new("clone-probe").unwrap())
        );
        let tracking = |what: &str| {
            String::from_utf8_lossy(
                &run(&format!(
                    "git -C {tree} for-each-ref --format='%(refname:short)' refs/remotes/origin | \
                     grep -c {what} || true"
                ))
                .stdout,
            )
            .trim()
            .to_string()
        };
        assert_eq!(
            tracking("other"),
            "0",
            "the clone brought a branch this box never asked for; on a repo with many branches \
             that is the whole history of every one of them"
        );
        assert_eq!(
            tracking("main"),
            "1",
            "the base branch is the one thing the clone must have — `git merge-base` resolves \
             against it, which is what a review box's diff is"
        );

        let fetched = run(&format!("git -C {tree} fetch origin --quiet"));
        assert!(fetched.status.success(), "the box cannot fetch at all");
        assert_eq!(
            tracking("other"),
            "1",
            "a box that fetches still gets nothing, so what was saved at clone time cannot be \
             recovered on demand — `remote.origin.fetch` is still the narrow one --single-branch \
             wrote"
        );
        // Put back, exactly as the neighbour below does: this variable is process-wide, and
        // a test that leaves it set decides what `fleet_root()` answers for every test after it.
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }
}
