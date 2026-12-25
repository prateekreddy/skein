//! A box's run state, its checkout and its branch, as skein reads them from inside the fleet.
//!
//! The module keeps its old name, and the name is the history: it was what `sbx` said about the
//! boxes it held, back when a box was a sandbox of its own and `sbx ls` was the register of which
//! boxes existed. A box is not a sandbox any more, and `sbx ls` is a question about the host's
//! machine that a process inside the fleet cannot put, so the listing, its parser and the
//! `$SKEIN_LS_CMD` seam that stood in for it are gone (SKEIN-1513). What is left reads the placement
//! records and the box's own files, which answer the same questions without a subprocess.

use crate::fleet::fleet_liveness;
use crate::place::shared_record;

/// A box's run state, as the fleet's liveness sweep reports it: running, stopped, or not known.
pub use crate::state::box_status::Live as Liveness;

/// One box's run state: its placement record's anchor, asked of the fleet's liveness sweep.
///
/// `Unknown` is never "stopped": a box skein never placed has no anchor to ask, and a placed box
/// missing from the sweep is one that could not be looked at. Whoever only needs to know whether it
/// may say a box is not running asks [`crate::fleet::known_stopped`].
pub(crate) fn box_liveness(name: &str) -> Liveness {
    // Its anchor IS its liveness: the tmux server lives exactly as long as the box, so a live pid
    // is a running box and a dead one is a stopped box with its tree intact. Asked of the sandbox,
    // not of the host's /proc — see `fleet_liveness`.
    match shared_record(name).and_then(|_| fleet_liveness().get(name).copied()) {
        Some(true) => Liveness::Running,
        Some(false) => Liveness::Stopped,
        None => Liveness::Unknown,
    }
}

/// Why box `name` cannot be reached inside just now, for the line of whoever needs it running, or
/// `None` when it is: that it is not running, or that skein could not tell (SKEIN-2095).
pub(crate) fn not_up(name: &str) -> Option<NotUp> {
    match box_liveness(name) {
        Liveness::Running => None,
        _ if crate::fleet::known_stopped(name) => Some(NotUp::NotRunning),
        _ => Some(NotUp::CannotTell),
    }
}

/// [`not_up`]'s two answers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NotUp {
    NotRunning,
    CannotTell,
}

/// The current branch of the git working tree at `dir`, read host-side — so skein can show a box's
/// branch without the registry. None if `dir` isn't a repo or HEAD is detached.
///
/// **Read from `HEAD`, not asked of git**, and the reason is a measurement. This is the only per-box
/// signal on the board tick, and it was the only one that forked: `git rev-parse --abbrev-ref HEAD`
/// per row, every two seconds, for every open browser tab, with no gate to amortise it — twelve
/// forks a tick for a twelve-box fleet, counted in `tests/board_cost.rs`. `HEAD` is a symref in a
/// text file, so the fork was never buying anything.
///
/// Four shapes, and all four are real:
///
/// * `ref: refs/heads/<branch>` — the ordinary case. The branch may contain slashes, so the prefix
///   is stripped rather than the last component taken.
/// * a bare object id — a detached HEAD, which is not a branch. `rev-parse --abbrev-ref` printed
///   `HEAD` here and the caller threw it away; this returns `None` for the same reason.
/// * `.git` as a **file** holding `gitdir: <path>` — a worktree or a submodule. Followed one level,
///   which is as deep as git itself goes.
/// * `dir` **is** the git directory — a bare repo or a mirror, which has `HEAD` and `objects` and no
///   `.git` at all.
///
/// And it searches **upward**, because `git -C` does: the board's `dir` is a checkout root today,
/// but a subdirectory used to answer, and silently ceasing to would be a regression nothing reports.
pub(crate) fn git_branch_for(dir: &str) -> Option<String> {
    if dir.is_empty() {
        return None;
    }
    let mut here: &std::path::Path = std::path::Path::new(dir);
    loop {
        if let Some(branch) = branch_at(here) {
            return Some(branch);
        }
        here = here.parent()?;
    }
}

/// The branch `HEAD` names in the repository at `dir`, if `dir` is one.
///
/// `dir` is usually a box's tree, which the box writes and skein-server reads as the same user, so
/// both files go through [`crate::boxfile`]: a link at `.git` or at `HEAD` is refused rather than
/// followed, and a FIFO there answers `None` at once instead of parking the board's thread
/// (SKEIN-1301).
fn branch_at(dir: &std::path::Path) -> Option<String> {
    use crate::boxfile::{read_text, SIGNAL_CAP};
    let dot = dir.join(".git");
    // Reading a directory fails, which is how the two `.git` shapes tell themselves apart without
    // a second stat in the common case. The fallback asks about `.git` itself, not what a link
    // there points at.
    let git_dir = match read_text(&dot, SIGNAL_CAP) {
        Ok(text) => {
            let target = std::path::Path::new(text.trim().strip_prefix("gitdir:")?.trim());
            match target.is_absolute() {
                true => target.to_path_buf(),
                false => dir.join(target),
            }
        }
        Err(_) if std::fs::symlink_metadata(&dot).is_ok_and(|m| m.is_dir()) => dot,
        // No `.git` here. `dir` may still BE a repository — the shape `src/repos/` calls a mirror.
        Err(_) if dir.join("objects").is_dir() => dir.to_path_buf(),
        Err(_) => return None,
    };
    let head = read_text(&git_dir.join("HEAD"), SIGNAL_CAP).ok()?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?.trim();
    (!branch.is_empty()).then(|| branch.to_string())
}

/// Look up a box's checkout by name: what skein recorded, never what the box says.
///
/// A placed box's checkout is its placement record's `tree`, which skein writes when it starts the
/// box. Its registry entry's `dir` came first until SKEIN-1954, and the box writes that entry: a box
/// could name any directory skein can read, and the Files tab's host fallback listed it, and
/// `digest::read_journal` read a journal out of it. A box the fleet never placed has no checkout
/// skein can name.
pub fn lookup_dir(name: &str) -> Option<String> {
    shared_record(name)
        .map(|r| r.tree)
        .filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_config, save_config, Config};
    use crate::place::{forget_place, record_place, PlaceRecord};
    use crate::repos::REPOS_CACHE;
    use crate::testutil::*;
    use std::env;
    use std::fs;

    /// **No reader takes a box skein cannot tell about for a stopped one** (SKEIN-2095). Two placed
    /// boxes: `barred` has a session listening at a socket this process may not connect to, and
    /// `stopped` has none. Whoever says of the second that it is not running, or passes over it as
    /// stopped, must not of the first; the second is here so that a reader that never says so fails.
    ///
    /// What would make it fail: any reader here asking `== Running` and saying "not running" of the
    /// rest, or a reader of the sweep's map taking a missing box for one that is down. The shell half,
    /// which a stop and a start ask, is `sandbox`'s and `fleet::start`'s to hold.
    #[test]
    fn no_reader_takes_cannot_tell_for_stopped() {
        use crate::files::Scope;
        use std::os::unix::fs::PermissionsExt as _;
        // SAFETY: takes nothing and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            crate::testutil::skip("root may connect to any socket");
            return;
        }
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        let (home, root) = (dir.join("skein"), dir.join("fleet"));
        pins.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &root);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let mut config = load_config();
        config.fleet_sandbox = "skein-fleet".into();
        save_config(&config).unwrap();
        crate::tracking::upsert_connection(Some("shared"), "shared", "http://127.0.0.1:9", None)
            .unwrap();
        crate::tracking::set_connection_token("shared", "skein-test-plane-x").unwrap();
        let [barred, stopped] = ["barred-main", "stopped-main"].map(|n| {
            let name = crate::util::Name::new(n).unwrap();
            fs::create_dir_all(root.join(n)).unwrap();
            fs::create_dir_all(crate::state::boxes::of_box(&home, n)).unwrap();
            record_place(
                &name,
                &PlaceRecord {
                    sandbox: "skein-fleet".into(),
                    ns_pid: 4242,
                    sock: root.join(n).join("session.sock").display().to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            // Whatever is known of it, its last stop is on record.
            fs::create_dir_all(crate::reports::box_reports_dir(n)).unwrap();
            crate::fleet::say_stopped(&name, crate::reports::StopReason::Cockpit);
            name
        });
        let sock = root.join("barred-main/session.sock");
        let _listening = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        fs::set_permissions(&sock, fs::Permissions::from_mode(0o000)).unwrap();

        assert_eq!(box_liveness(&barred), Liveness::Unknown);
        assert_eq!(box_liveness(&stopped), Liveness::Stopped);

        // What each says to a person of a box it needs running.
        type Says = fn(&crate::util::Name) -> String;
        let says: [(&str, Says); 7] = [
            ("the whole box's files", |n| {
                crate::files::list_box_files_in(Scope::Box, n, "").unwrap_err()
            }),
            ("a file of the whole box", |n| {
                crate::files::read_box_file_in(Scope::Box, n, "etc/hosts").unwrap_err()
            }),
            ("wiring it to the tracker", |n| {
                crate::tracking::sync_provision_box(n).unwrap_err()
            }),
            ("its own rules", |n| {
                crate::box_rules::read_box_rules(n).unwrap().note
            }),
            ("restarting its agent", |n| {
                crate::sandbox::restart_agent_session(n, None).unwrap_err()
            }),
            ("linking a browser", |n| {
                let pass = crate::fleet::browsers::link_running_boxes();
                let line = pass.log.iter().find(|l| l.contains(n.as_str()));
                line.expect("a line for the box").clone()
            }),
            ("not_up", |n| match not_up(n).expect("neither is up") {
                NotUp::NotRunning => "it is not running".into(),
                NotUp::CannotTell => "skein could not tell".into(),
            }),
        ];
        for (what, said) in says {
            let down = said(&stopped);
            let known = down.contains("not running") || down.contains("only while it is running");
            assert!(known, "{what}, of a stopped box: {down}");
            let said = said(&barred);
            assert!(said.contains("skein could not tell"), "{what}: {said}");
            assert!(!said.contains("not running"), "{what}: {said}");
        }

        // What each does with it.
        let rows = crate::board::load_views();
        let row = |n: &str| rows.iter().find(|r| r.name == n).expect("a row");
        assert_eq!(row(&stopped).state, "stale");
        assert_ne!(row(&stopped).stopped, "");
        assert_ne!(row(&barred).state, "stale");
        assert_eq!(row(&barred).stopped, "", "the row says who stopped it");
        assert_eq!(crate::board::engine_state(&stopped), "stale");
        assert_eq!(crate::board::engine_state(&barred), "unknown");
        assert!(crate::fleet::known_stopped(&stopped) && !crate::fleet::known_stopped(&barred));
        assert!(crate::fleet::unstopped_record(&stopped).is_none());
        assert!(crate::fleet::unstopped_record(&barred).is_some());
        let both = [&barred, &stopped].map(|n| n.to_string());
        assert_eq!(crate::fleet::may_be_running(both), ["barred-main"]);
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Every shape of `HEAD` this has to read, against real directories rather than a mock.
    ///
    /// Written when the fork became a file read: `git rev-parse` handled all of these and a naive
    /// `read HEAD` handles two, so the cases that would regress silently are the point of the test.
    /// Nothing here runs git — the fixtures are the files git writes, which is exactly the claim
    /// being made.
    #[test]
    fn a_branch_is_read_from_head_in_every_shape_a_repo_takes() {
        let root = tempdir();

        // The ordinary checkout, and a branch with slashes in it: the prefix is stripped rather
        // than the last component taken, or `feat/auth` reads as `auth`.
        let plain = root.join("plain");
        fs::create_dir_all(plain.join(".git")).unwrap();
        fs::write(plain.join(".git/HEAD"), "ref: refs/heads/feat/auth\n").unwrap();
        assert_eq!(
            git_branch_for(plain.to_str().unwrap()).as_deref(),
            Some("feat/auth")
        );

        // Upward, because `git -C` does. A subdirectory answered before and must keep answering.
        let deep = plain.join("src/web");
        fs::create_dir_all(&deep).unwrap();
        assert_eq!(
            git_branch_for(deep.to_str().unwrap()).as_deref(),
            Some("feat/auth")
        );

        // Detached: HEAD is an object id, which is not a branch. `rev-parse --abbrev-ref` printed
        // "HEAD" here and the caller threw it away.
        let loose = root.join("detached");
        fs::create_dir_all(loose.join(".git")).unwrap();
        fs::write(
            loose.join(".git/HEAD"),
            "9f1c0a2b3d4e5f60718293a4b5c6d7e8f9012345\n",
        )
        .unwrap();
        assert_eq!(git_branch_for(loose.to_str().unwrap()), None);

        // A worktree or a submodule: `.git` is a FILE pointing at the real directory.
        let real = root.join("linked-gitdir");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("HEAD"), "ref: refs/heads/wt\n").unwrap();
        let linked = root.join("worktree");
        fs::create_dir_all(&linked).unwrap();
        fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", real.to_string_lossy()),
        )
        .unwrap();
        assert_eq!(
            git_branch_for(linked.to_str().unwrap()).as_deref(),
            Some("wt")
        );

        // And the relative form of the same thing, which is what git writes for a submodule.
        let rel = root.join("submodule");
        fs::create_dir_all(&rel).unwrap();
        fs::write(rel.join(".git"), "gitdir: ../linked-gitdir\n").unwrap();
        assert_eq!(git_branch_for(rel.to_str().unwrap()).as_deref(), Some("wt"));

        // A bare repo or a mirror: no `.git` at all, and `HEAD` sits beside `objects`.
        let bare = root.join("mirror.git");
        fs::create_dir_all(bare.join("objects")).unwrap();
        fs::write(bare.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(
            git_branch_for(bare.to_str().unwrap()).as_deref(),
            Some("main")
        );

        // Not a repository, and an empty path. Neither may walk out of the filesystem looking.
        let bare_dir = root.join("just-a-folder");
        fs::create_dir_all(&bare_dir).unwrap();
        assert_eq!(git_branch_for(""), None);
        // `tempdir()` is not inside a checkout, so nothing above it answers either.
        assert_eq!(git_branch_for(bare_dir.to_str().unwrap()), None);
    }

    /// A box writes its own tree, so what sits at `.git` and `.git/HEAD` is the box's choice.
    ///
    /// Fails if `branch_at` reads `HEAD` with a plain open again: the FIFO parks the reader past
    /// `within`'s deadline. The two links fail it if either read follows a link, or if the
    /// directory test on `.git` follows one — each link points at a real repository whose `HEAD`
    /// names `elsewhere`, so following it answers `Some("elsewhere")` (SKEIN-1301).
    #[test]
    fn a_link_or_fifo_a_box_plants_at_its_git_head_is_not_read() {
        let root = tempdir();
        let real = root.join("real");
        fs::create_dir_all(real.join(".git")).unwrap();
        fs::write(real.join(".git/HEAD"), "ref: refs/heads/elsewhere\n").unwrap();
        // The control: the target itself answers, so a `None` below is the refusal and not a
        // fixture that could never answer.
        assert_eq!(
            git_branch_for(real.to_str().unwrap()).as_deref(),
            Some("elsewhere")
        );

        let fifo_tree = root.join("fifo");
        fs::create_dir_all(fifo_tree.join(".git")).unwrap();
        let fifo = fifo_tree.join(".git/HEAD");
        crate::boxfile::plant_fifo(&fifo);
        let at = fifo_tree.to_str().unwrap().to_string();
        let answer = crate::boxfile::within(&fifo, "reading a FIFO at .git/HEAD", move || {
            git_branch_for(&at)
        });
        assert_eq!(answer, None);

        let head_link = root.join("head-link");
        fs::create_dir_all(head_link.join(".git")).unwrap();
        std::os::unix::fs::symlink(real.join(".git/HEAD"), head_link.join(".git/HEAD")).unwrap();
        assert_eq!(git_branch_for(head_link.to_str().unwrap()), None);

        let dot_link = root.join("dot-link");
        fs::create_dir_all(&dot_link).unwrap();
        std::os::unix::fs::symlink(real.join(".git"), dot_link.join(".git")).unwrap();
        assert_eq!(git_branch_for(dot_link.to_str().unwrap()), None);
    }

    /// The claim the measurement rests on: reading a branch forks nothing.
    ///
    /// **Asserted against a git that is there and would answer**, which is a stronger claim than
    /// the one this made before and costs the rest of the crate nothing. It used to set `PATH=""`
    /// for the length of the call. `PATH` is process-global; the env lock serialises the tests that
    /// *write* it and does nothing for the ones that read it by *spawning*; so for that window no
    /// test anywhere in this process could find `sh`, `bash` or anything else. That is SKEIN-421 —
    /// and it was never one module's problem: under a harness holding this narrowing and the
    /// model-call module's (gone since SKEIN-1802) at a 50% duty cycle, `cargo test --lib` failed **10 runs of 10**, with
    /// 21 distinct tests across `ai`, `diff`, `fleet`, `gitgate`, `place`, `sandbox` and
    /// `substrate` red over those runs. With both narrowings given a tail: 0 of 10 (SKEIN-428).
    ///
    /// The decoy replaces the narrowing and keeps the meaning. It goes first on a `PATH` that still
    /// finds a shell, and it **hands every call on to the real git**, so a test spawning git beside
    /// this one is not touched. What it does is leave a mark when it is asked about *this*
    /// repository — so the assertion below is about git not being FORKED, where emptying the `PATH`
    /// only ever showed it was not FOUND.
    #[test]
    fn reading_a_branch_does_not_need_git_on_the_path() {
        let _g = env_lock();
        let root = tempdir();
        let repo = root.join("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/no-git\n").unwrap();

        let real = env::var("PATH").unwrap_or_default();
        let decoy = root.join("decoy");
        fs::create_dir_all(&decoy).unwrap();
        let forked = root.join("git-was-forked");
        // `$PWD` as well as the arguments, because a fork could name the repository with `-C` or
        // just run in it. Matching on the path is what keeps another test's git — which lands here
        // too, since this `PATH` is the whole process's — from being read as evidence about this
        // one.
        crate::testutil::write_executable(decoy.join("git"), format!(
                "#!/bin/sh\ncase \"$* $PWD\" in *{repo}*) : > {forked} ;; esac\nPATH={real} exec git \"$@\"\n",
                repo = crate::util::sh_quote(repo.to_str().unwrap()),
                forked = crate::util::sh_quote(forked.to_str().unwrap()),
                real = crate::util::sh_quote(&real),
            ));

        // `/bin:/usr/bin` is what glibc falls back to when `PATH` is unset — the smallest tail that
        // leaves every other test in this process able to start a program.
        env::set_var("PATH", format!("{}:/bin:/usr/bin", decoy.display()));
        let branch = git_branch_for(repo.to_str().unwrap());
        env::set_var("PATH", real);
        assert_eq!(branch.as_deref(), Some("no-git"));
        assert!(
            !forked.exists(),
            "git_branch_for forked git for {} — the decoy first on the PATH was run, so the \
             branch on the board costs a process per box after all",
            repo.display()
        );
    }

    // Three resolutions once asked `sbx ls` who a box is. A box in the fleet is not a sandbox and
    // never appeared there, so each one quietly failed for the whole fleet: its workspace was
    // unknown. The placement record answers instead.
    #[test]
    fn a_box_in_the_fleet_can_still_be_found_by_name() {
        let _g = env_lock();
        let home = tempdir();
        env::set_var("SKEIN_HOME", &home);
        // The registry is each box's reports, under the fleet root (SKEIN-1948).
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        fs::write(home.join("sandboxes.json"), "{}").unwrap();
        save_config(&Config {
            fleet_sandbox: "skein-fleet".into(),
            ..load_config()
        })
        .unwrap();
        record_place(
            "web-main",
            &PlaceRecord {
                sandbox: "skein-fleet".into(),
                ns_pid: 1,
                home: "/boxes/web-main/home".into(),
                tree: "/boxes/web-main/tree".into(),
                sock: "/boxes/web-main/session.sock".into(),
                generation: "test-boot".into(),
                ns_start: 1,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(
            lookup_dir("web-main").as_deref(),
            Some("/boxes/web-main/tree"),
            "a placed box knows its own checkout from its placement record"
        );
        forget_place("web-main");
        env::remove_var("SKEIN_HOME");
        *REPOS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}
