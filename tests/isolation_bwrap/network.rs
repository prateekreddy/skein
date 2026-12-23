//! A box is never discoverable on a socket it cannot reach, nothing but the socket directory
//! comes through the run cover, and a box of one repo reaches a running box of another by
//! message and by nothing else.

use super::*;

// ---------------------------------------------------------------------------------------------
// The peer network — SKEIN-572, and across repos SKEIN-1618
// ---------------------------------------------------------------------------------------------

/// The `/run` cover and the peer network that opens one named hole in it, as the box's walls name
/// them (`fleet::walls`, SKEIN-1518 slice 8b), rendered as skein hands them over.
///
/// The walls are the spec's, and they are applied by `skein box-start` itself ([`applied_walls`]),
/// so what is tested is what a start runs. Only the walls under the sandbox's `HOME` and `/run`:
/// the rest are the mount cover, which these fixtures do not build.
fn run_and_peer_walls(privileged: bool, home: &Path, runtime: &Path) -> String {
    let home = home.to_string_lossy();
    let runtime = runtime.to_string_lossy();
    let walls: Vec<skein::fleet::Wall> = skein::fleet::cover(&skein::fleet::CoverOf {
        name: "web-main",
        fleet_root: "/nonexistent-fleet",
        root: "/nonexistent-fleet/web-main",
        state: "/nonexistent-state/web-main",
        privileged,
        home: &home,
        runtime_dir: &runtime,
        ..Default::default()
    })
    .into_iter()
    .filter(|w| {
        let at = w.mount.at();
        at.starts_with(home.as_ref()) || at.starts_with(runtime.as_ref()) || at.starts_with("/run/")
    })
    .collect();
    skein::util::sh_quote(&skein::fleet::render_walls(&walls))
}

/// A sandbox holding one peer that is **registered and listening**, and one box's view of it.
///
/// The two halves of Claude Code's session messaging, as files: a registration under
/// `~/.claude/sessions/` that `ListAgents` reads, and an inbox socket under the runtime directory's
/// `cc-socks/` that `SendMessage` connects to. Both are planted here the way a live peer would
/// leave them, so "can this box reach that peer" is asked of the kernel rather than of an argv.
struct Peers {
    dir: Scratch,
    /// The sandbox's own `$HOME`, shared by every box — where the session registry lives.
    sandbox_home: PathBuf,
    /// This box's private `$HOME`, bound over the path above the way the launcher binds it.
    box_home: PathBuf,
    /// `$SKEIN_RUNTIME_DIR` — `/run/user/<uid>` under the name that lets a test plant a file in it
    /// without writing into the live fleet's runtime directory beside real agents' sockets.
    runtime: PathBuf,
    /// Held open for the lifetime of the fixture: a socket nothing is listening on refuses
    /// `connect()` whatever the mounts say, which would make every transport answer "no" and every
    /// assertion below vacuous.
    _peer: std::os::unix::net::UnixListener,
    /// Two more listeners in the runtime directory, for the same reason: a rootless Docker's socket
    /// where the fleet image's daemon puts it, and one where agent's user manager keeps its own.
    _docker: std::os::unix::net::UnixListener,
    _manager: std::os::unix::net::UnixListener,
}

impl Peers {
    fn make(tag: &str) -> Peers {
        let dir = Scratch::temp(&format!("skein-peers-{tag}"));
        let sandbox_home = dir.join("sandbox-home");
        let box_home = dir.join("box-home");
        let runtime = dir.join("runtime");
        for p in [
            sandbox_home.join(".claude/sessions"),
            box_home.join(".claude"),
            runtime.join("cc-socks"),
            // Something under the runtime directory that is NOT the socket directory. The cover
            // this block opens a hole in is only worth anything if the hole is the size of one
            // directory, and nothing here says so unless something else is there to stay hidden.
            runtime.join("some-daemon"),
            runtime.join("systemd"),
        ] {
            fs::create_dir_all(&p).unwrap();
        }
        // The peer, as `ListAgents` would find it: a registration naming the socket it listens on.
        fs::write(
            sandbox_home.join(".claude/sessions/4242.json"),
            r#"{"pid":4242,"name":"other-main","messagingSocketPath":"cc-socks/4242.sock"}"#,
        )
        .unwrap();
        fs::write(
            runtime.join("some-daemon/state"),
            "a neighbour's runtime state\n",
        )
        .unwrap();
        fs::write(runtime.join("bus-socket-marker"), "not the peer network\n").unwrap();
        let peer = std::os::unix::net::UnixListener::bind(runtime.join("cc-socks/4242.sock"))
            .expect("a listening peer");
        let docker = std::os::unix::net::UnixListener::bind(runtime.join("docker.sock"))
            .expect("a listening rootless Docker");
        let manager = std::os::unix::net::UnixListener::bind(runtime.join("systemd/private"))
            .expect("a listening user manager");
        Peers {
            sandbox_home,
            box_home,
            runtime,
            _peer: peer,
            _docker: docker,
            _manager: manager,
            dir,
        }
    }

    /// What this box can reach of that peer, and of the runtime directory around it.
    ///
    /// Seven lines: `discovery`, `transport`, `neighbour`, `socket-dir`, `secrets`, `docker` and
    /// `manager`, the last two whether the box connects to those sockets. `peers` is what an old
    /// host puts in `$SKEIN_BOX_PEERS`, the per-repo switch that is gone (SKEIN-1618) — `None` for
    /// a host that does not set it. Nothing reads it, and the tests below say so.
    fn seen(&self, privileged: bool, peers: Option<&str>) -> String {
        self.seen_under(privileged, peers, None)
    }

    /// [`Peers::seen`], with a fifth line, `secrets`: whether the box sees a file planted in
    /// `/run/secrets`. With `secrets` given, the box's namespace is built inside one whose `/run`
    /// is a tmpfs holding that directory as `/run/secrets`, so the cover is asked about a
    /// directory this test made rather than the machine's (which may not exist, and is shared).
    fn seen_under(&self, privileged: bool, peers: Option<&str>, secrets: Option<&Path>) -> String {
        // python3 rather than sh: only a syscall can answer the transport half, and a directory
        // listing is exactly the wrong question — a path that resolves says nothing about whether
        // anything is listening at the other end of it.
        let probe = "import os,socket,sys\n\
                     reg, sock, neighbour, socks = sys.argv[1:5]\n\
                     print('discovery', 'yes' if os.path.isfile(reg) else 'no')\n\
                     s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n\
                     try:\n\
                     \x20   s.connect(sock); print('transport yes')\n\
                     except OSError as e:\n\
                     \x20   print('transport no-' + e.__class__.__name__)\n\
                     print('neighbour', 'yes' if os.path.isfile(neighbour) else 'no')\n\
                     print('socket-dir', 'yes' if os.path.isdir(socks) else 'no')\n\
                     print('secrets', 'yes' if os.path.exists('/run/secrets/planted') else 'no')\n\
                     for name, at in (('docker', 'docker.sock'), ('manager', 'systemd/private')):\n\
                     \x20   s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n\
                     \x20   try:\n\
                     \x20       s.connect(os.path.join(os.path.dirname(socks), at)); print(name, 'yes')\n\
                     \x20   except OSError:\n\
                     \x20       print(name, 'no')\n";
        let args = [
            self.sandbox_home
                .join(".claude/sessions/4242.json")
                .to_string_lossy()
                .into_owned(),
            self.runtime
                .join("cc-socks/4242.sock")
                .to_string_lossy()
                .into_owned(),
            self.runtime
                .join("some-daemon/state")
                .to_string_lossy()
                .into_owned(),
            self.runtime.join("cc-socks").to_string_lossy().into_owned(),
        ];
        let quoted: Vec<String> = args
            .iter()
            .map(|a| skein::util::sh_quote(a))
            .collect::<Vec<_>>();
        let runner = format!(
            "set -uo pipefail\n\
             export HOME={home}\n\
             {peers}\
             export SKEIN_FLEET_ROOT={fleet} SKEIN_BOX_PRIVILEGED={priv} SKEIN_BOX_WALLS={walls}\n\
             box=web-main\n\
             binds=(--bind {boxhome} {home})\n\
             {block}\n\
             exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} -- \
             /bin/sh -c 'exec python3 -c \"$1\" \"$2\" \"$3\" \"$4\" \"$5\"' skein-probe {probe} {args}\n",
            // The launcher's own `--bind "$home" "$HOME"` (`grep -n 'binds=(--bind' box-session.sh`),
            // reproduced here for the reason `seen_by_box` reproduces the conversation bind: the
            // block under test binds two paths BACK through this one, so testing it without the
            // private HOME would assert that a box can read the shared registry — which is true of
            // every path in the sandbox and proves nothing about the peer network.
            home = skein::util::sh_quote(self.sandbox_home.to_string_lossy().as_ref()),
            boxhome = skein::util::sh_quote(self.box_home.to_string_lossy().as_ref()),
            // Where `skein box-start --walls` makes this box's drop-boxes: the fixture's own.
            fleet = skein::util::sh_quote(self.dir.path().join("fleet").to_string_lossy().as_ref()),
            walls = run_and_peer_walls(privileged, &self.sandbox_home, &self.runtime),
            priv = if privileged { "1" } else { "0" },
            peers = match peers {
                None => String::new(),
                Some(v) => format!("export SKEIN_BOX_PEERS={}\n", skein::util::sh_quote(v)),
            },
            block = applied_walls(),
            probe = skein::util::sh_quote(probe),
            args = quoted.join(" "),
        );
        let out = match secrets {
            None => box_runner("bash").arg("-c").arg(&runner).output(),
            Some(dir) => box_runner("bwrap")
                .args(["--dev-bind", "/", "/", "--tmpfs", "/run", "--bind"])
                .arg(dir)
                .args(["/run/secrets", "--", "bash", "-c"])
                .arg(&runner)
                .output(),
        }
        .expect("bash");
        assert!(
            out.status.success(),
            "the namespace could not be built: {}\n--- script ---\n{runner}",
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = &self.dir;
        String::from_utf8_lossy(&out.stdout).to_string()
    }
}

/// One answer out of a [`Peers::seen`] report.
pub(super) fn answer<'a>(report: &'a str, key: &str) -> &'a str {
    report
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("the probe said nothing about {key}:\n{report}"))
}

/// **A box is never discoverable on a socket it cannot reach, and every box is on the network**
/// (SKEIN-572, SKEIN-1618, docs/decisions/a-box-is-covered-not-enumerated.md, R11).
///
/// The invariant first: whichever side of the privileged switch a box is on, the registry that
/// advertises it and the socket that serves it are reachable together or not at all. Half-open is
/// the state this fleet was actually in — six sessions in the shared registry, every one
/// advertising a socket, exactly one resolving — and it is worse than either whole state, because a
/// sender addresses a box the registry says is live, the message goes out through Anthropic's
/// servers or nowhere, and nothing tells either end.
///
/// And no switch: `$SKEIN_BOX_PEERS` took a repo's boxes off the network until the owner retired
/// it on 2026-12-09. A host that still sets it, to anything, gets a box on the network.
///
/// **What would make this fail.** Dropping the `cc-socks` bind gives discovery without transport,
/// which is precisely what the `--tmpfs` over `/run/user/<uid>` did on the day it landed and what
/// no test here noticed for months. Dropping the `.claude/sessions` bind gives the mirror image.
/// Either one breaks the first `assert_eq!` below. Reading `$SKEIN_BOX_PEERS` again breaks the
/// second, at `Some("0")`.
#[test]
fn a_box_is_never_discoverable_on_a_socket_it_cannot_reach() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so the peer network's two halves were \
             NOT checked against each other",
        );
    }
    let f = Peers::make("invariant");
    for privileged in [false, true] {
        for setting in [None, Some("1"), Some("0"), Some("off")] {
            let report = f.seen(privileged, setting);
            let discovery = answer(&report, "discovery") == "yes";
            let transport = answer(&report, "transport") == "yes";
            assert_eq!(
                discovery, transport,
                "SKEIN_BOX_PEERS={setting:?} privileged={privileged} leaves the peer network \
                 half-open: discovery and transport must move together, and a box that is \
                 advertised but unreachable is the failure this asserts against:\n{report}"
            );
            assert!(
                discovery,
                "SKEIN_BOX_PEERS={setting:?} privileged={privileged} took a box off the peer \
                 network; there is no switch any more, and a box quietly off a network its peers \
                 believe it is on is addressed and never hears:\n{report}"
            );
        }
    }
}

/// **The cover that remains: one hole, the size of one directory** (docs/decisions/a-box-is-covered-not-enumerated.md, R11).
///
/// Opening `cc-socks` is only safe if the next path under `/run/user/<uid>` cannot be opened by
/// accident, and until now that cover had no test at all — the suite's other runners stop at the
/// mount cover. So what is asserted is a neighbour's runtime state
/// still gone with the hole open, which it always is.
///
/// **What would make this fail.** Binding `$runtime_dir` back instead of `$runtime_dir/cc-socks`,
/// or dropping the `--tmpfs` and relying on the bind alone — both leave `neighbour` readable, and
/// both are the shape of edit somebody makes while fixing a socket that will not connect.
#[test]
fn nothing_but_the_socket_directory_comes_through_the_run_cover() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so what the /run cover still hides was \
             NOT checked",
        );
    }
    let f = Peers::make("containment");

    let open = f.seen(false, None);
    assert_eq!(
        answer(&open, "transport"),
        "yes",
        "the hole is not open at all, so what it does not reach proves nothing:\n{open}"
    );
    assert_eq!(
        answer(&open, "neighbour"),
        "no",
        "the peer network's bind carried the whole runtime directory through the cover, not just \
         the socket directory:\n{open}"
    );
}

/// **A rootless Docker's socket comes through the `/run` cover, and agent's user manager's does
/// not** (SKEIN-2016, SKEIN-2026).
///
/// In the fleet image both are in agent's runtime directory. A box reaches Docker by decision (R11).
/// The user manager would let it start a process outside its box and lift the fleet's ceilings with
/// `systemctl --user set-property`, so it stays behind the cover. `image/docker-check.sh` checks the
/// other half on the built image: that the manager's socket is in that directory and none of its
/// sockets is abstract.
///
/// The workshop box has no `/run` cover and connects to both, so the covered box's refusal is the
/// cover's and not a socket nothing listens on.
///
/// **What would make this fail.** Dropping `rootless_docker` from the walls (`docker` reads `no`);
/// dropping the runtime directory's `--tmpfs`, or binding the whole directory back to reach the
/// Docker socket (`manager` reads `yes`).
#[test]
fn a_rootless_dockers_socket_comes_through_the_run_cover_and_the_user_managers_does_not() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so which sockets come through the /run \
             cover was NOT checked",
        );
    }
    let f = Peers::make("rootless");
    let ordinary = f.seen(false, None);
    assert_eq!(
        answer(&ordinary, "docker"),
        "yes",
        "a box cannot connect to the rootless Docker's socket, so its docker finds no daemon:\n\
         {ordinary}"
    );
    assert_eq!(
        answer(&ordinary, "manager"),
        "no",
        "a box connects to agent's user manager, which starts processes outside every box:\n\
         {ordinary}"
    );
    let workshop = f.seen(true, None);
    assert_eq!(
        (answer(&workshop, "docker"), answer(&workshop, "manager")),
        ("yes", "yes"),
        "the box with no /run cover cannot connect either, so the refusal above proves nothing:\n\
         {workshop}"
    );
}

/// **The `/run` cover is an ordinary box's, and the workshop box is given `/run` as it is**
/// (R11 in docs/decisions/a-box-is-covered-not-enumerated.md).
///
/// Every box is the same uid, so `/run/user/<uid>` and the world-writable `/run/secrets` are
/// shared by all of them unless covered. An ordinary box sees neither a neighbour's runtime state
/// nor a file planted in `/run/secrets`; the workshop box, skein's developer box, keeps both,
/// because it has to keep reaching the fleet. `/run/docker.sock` is not covered, on purpose: the
/// launcher's comment and that record's R11 say why.
///
/// **What would make this fail.** Dropping either `--tmpfs` (the ordinary box sees `neighbour` or
/// `secrets`), or putting the covers under the wrong side of the privileged check (the ordinary box
/// sees them and the workshop box does not).
#[test]
fn the_run_cover_is_an_ordinary_boxs_and_the_workshop_box_keeps_run() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so the /run cover was NOT checked",
        );
    }
    let f = Peers::make("runcover");
    let secrets = f.dir.join("secrets");
    fs::create_dir_all(&secrets).unwrap();
    fs::write(secrets.join("planted"), "another box's secret\n").unwrap();

    let ordinary = f.seen_under(false, None, Some(&secrets));
    for (what, key) in [
        ("runtime directory", "neighbour"),
        ("/run/secrets", "secrets"),
    ] {
        assert_eq!(
            answer(&ordinary, key),
            "no",
            "an ordinary box sees the {what} every box shares:\n{ordinary}"
        );
    }
    let workshop = f.seen_under(true, None, Some(&secrets));
    for (what, key) in [
        ("runtime directory", "neighbour"),
        ("/run/secrets", "secrets"),
    ] {
        assert_eq!(
            answer(&workshop, key),
            "yes",
            "the workshop box lost the {what}, so the cover is on the wrong side of the \
             privileged check:\n{workshop}"
        );
    }
}

/// **A box of one repo reaches a running box of another by message, and nothing else of that
/// repo** (SKEIN-1618; `docs/decisions/repos-are-the-trust-boundary.md`, level 2).
///
/// The wall between repos has one opening, and this asks a real namespace about both sides of it
/// at once: the launcher's mount cover and its peer network block, run in the order the launcher
/// runs them, for `web-main` in a fleet that also holds the repo `other` and its box `other-main`.
/// `other-main` is running: it is in the session registry `ListAgents` reads, and it listens on
/// the socket `SendMessage` connects to. So `web-main` must find it and connect to it. And the
/// other repo's checkout, store, memory, `~/shared`, state and git token must each still be out of
/// reach, with real bytes in every one so that "cannot read it" is not an empty fixture.
///
/// Neither half is new: the peer network was always the sandbox's and never a repo's, and the
/// cover is `a_box_run_under_bwrap_can_reach_its_own_repo_and_no_one_elses`. What this adds is the
/// two in one namespace, which is the only place "only messaging crosses" can be asked.
///
/// **What would make this fail, each watched.** Either bind of the peer network block dropped
/// (`found` or `reached` reads `no`). The mount cover leaving a mount, the state directory's
/// parent or the fleet root uncovered: the other repo's store, memory and `~/shared`, then its
/// conversation and token, then its checkout read `see`. The control keeps the wall honest the
/// other way, and was not watched failing: a cover so wide that the box lost its own store would
/// read `gone` for `mine.md`.
#[test]
fn a_box_reaches_another_repos_running_box_by_message_and_nothing_else_of_that_repo() {
    if !bwrap_works() {
        return skip(
            "bwrap cannot create a user namespace here, so what crosses the wall between repos \
             was NOT checked",
        );
    }
    let fleet = Fleet::make("peerwall");
    // What is the other repo's, beyond what the fleet fixture already holds: its checkout, its
    // shared working files, and the token the host placed for its box.
    let theirs = [
        (
            fleet.fleet_root.join("other-main/tree/README.md"),
            "another repo's checkout",
        ),
        (
            fleet.repos.join("other/store/data/memory/theirs.md"),
            "another repo's store and memory",
        ),
        (
            fleet.repos.join("other/store/shared-home/notes.md"),
            "another repo's ~/shared",
        ),
        (
            fleet.state_parent.join("other-main/conversation.jsonl"),
            "another repo's box's conversation",
        ),
        (
            fleet
                .state_parent
                .join("other-main/git-tokens/owner%2Fother"),
            "another repo's git token",
        ),
    ];
    for (path, _) in &theirs {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "theirs\n").unwrap();
    }
    let mine = fleet.store().join("memory/mine.md");

    // The sandbox's own home and runtime directory, which are no repo's: `other-main` registered
    // in the first and listening in the second, as a running session leaves them.
    let sandbox_home = fleet.dir.join("sandbox-home");
    let runtime = fleet.dir.join("runtime");
    fs::create_dir_all(sandbox_home.join(".claude/sessions")).unwrap();
    fs::create_dir_all(runtime.join("cc-socks")).unwrap();
    let registration = sandbox_home.join(".claude/sessions/4242.json");
    fs::write(
        &registration,
        r#"{"pid":4242,"name":"other-main","messagingSocketPath":"cc-socks/4242.sock"}"#,
    )
    .unwrap();
    let socket = runtime.join("cc-socks/4242.sock");
    let _other_main = std::os::unix::net::UnixListener::bind(&socket).expect("a listening peer");

    // python3, for the reason `Peers::seen` gives: only a syscall answers the transport half.
    let probe = "import os,socket,sys\n\
                 reg, sock = sys.argv[1:3]\n\
                 try:\n\
                 \x20   found = 'other-main' in open(reg).read()\n\
                 except OSError:\n\
                 \x20   found = False\n\
                 print('found', 'yes' if found else 'no')\n\
                 s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\n\
                 try:\n\
                 \x20   s.connect(sock); print('reached yes')\n\
                 except OSError as e:\n\
                 \x20   print('reached no-' + e.__class__.__name__)\n\
                 for p in sys.argv[3:]:\n\
                 \x20   try:\n\
                 \x20       open(p).read(); print('see', p)\n\
                 \x20   except OSError:\n\
                 \x20       print('gone', p)\n";
    let mut args = vec![
        registration.to_string_lossy().into_owned(),
        socket.to_string_lossy().into_owned(),
        mine.to_string_lossy().into_owned(),
    ];
    args.extend(theirs.iter().map(|(p, _)| p.to_string_lossy().into_owned()));
    let quoted: Vec<String> = args.iter().map(|a| skein::util::sh_quote(a)).collect();
    let q = |p: &Path| skein::util::sh_quote(p.to_string_lossy().as_ref());
    let runner = format!(
        "set -uo pipefail\n\
         export HOME={home}\n\
         binds=(--bind {boxhome} {home})\n\
         box=web-main\n\
         root={root}\n\
         state={state}\n\
         export SKEIN_FLEET_ROOT={fleet} SKEIN_BOX_PRIVILEGED=0 \
         SKEIN_BOX_WALLS={walls} SKEIN_BOX_STORE={store}\n\
         {cover}\n\
         exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} -- \
         /bin/sh -c 'probe=\"$1\"; shift; exec python3 -c \"$probe\" \"$@\"' skein-probe {probe} {args}\n",
        home = q(&sandbox_home),
        // The box's private home over the sandbox's, as the launcher binds it: the peer block
        // binds the registry BACK through this, and without it the registry is readable for the
        // reason every path in the sandbox is.
        boxhome = q(&fleet.dir.join("boxhome")),
        root = q(&fleet.fleet_root.join("web-main")),
        state = q(&fleet.state_parent.join("web-main")),
        fleet = q(&fleet.fleet_root),
        walls = fleet.walls_with(
            "web-main",
            Born::Covered,
            &fleet.store().to_string_lossy(),
            "",
            &sandbox_home.to_string_lossy(),
            &runtime.to_string_lossy(),
        ),
        store = q(&fleet.store()),
        cover = applied_walls(),
        probe = skein::util::sh_quote(probe),
        args = quoted.join(" "),
    );
    let out = box_runner("bash")
        .arg("-c")
        .arg(&runner)
        .output()
        .expect("bash");
    assert!(
        out.status.success(),
        "the namespace could not be built: {}\n--- script ---\n{runner}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = String::from_utf8_lossy(&out.stdout).to_string();

    assert_eq!(
        answer(&report, "found"),
        "yes",
        "a box does not find a running box of another repo, so it cannot message it:\n{report}"
    );
    assert_eq!(
        answer(&report, "reached"),
        "yes",
        "a box finds a running box of another repo and cannot reach its inbox:\n{report}"
    );
    assert_eq!(
        verdict(&report, &mine),
        "see",
        "the box lost its own repo's memory, so the wall below proves nothing:\n{report}"
    );
    for (path, what) in &theirs {
        assert_eq!(
            verdict(&report, path),
            "gone",
            "{what} is readable from a box of a different repo; only messages cross the wall \
             between repos:\n{report}"
        );
    }
}
