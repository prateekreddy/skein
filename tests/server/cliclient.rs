//! The command line as a client of the server (SKEIN-1519): a verb that changes state asks the
//! server to make the change, and starts the server when it is not answering.

use super::*;

/// How long a line the server printed has to reach its log: far above what the log's reader
/// takes on an idle machine, which is milliseconds, so that only a line that never comes waits it.
const LOG_LAG: Duration = Duration::from_secs(10);

/// The installed fleet this file's verbs run against: a volume, a fleet root with the `skein-server`
/// this `cargo test` built where `bootstrap.sh` installs one, and a port of its own for the door.
///
/// **The port is held for the fixture's whole life** ([`common::fixture_port`], SKEIN-1959). Each
/// verb stops the server and the next one starts it again, so the number is free in between; it
/// was the kernel's pick, released, and another test's server took it there, which a verb then
/// probed instead of its own.
struct Installed {
    home: Scratch,
    root: PathBuf,
    port: u16,
    _held: common::FixturePort,
}

impl Installed {
    /// A fleet whose server is installed and has never run: no token, no door, no log.
    fn new(tag: &str) -> Installed {
        let home = doorway_stopped(Scratch::temp(&format!("skein-it-{tag}")));
        let root = fleet_root_in(&home);
        std::fs::create_dir_all(root.join(".skein")).unwrap();
        std::os::unix::fs::symlink(
            skein_server().get_program(),
            root.join(".skein/skein-server"),
        )
        .unwrap();
        let held = common::fixture_port();
        Installed {
            home,
            root,
            port: held.port,
            _held: held,
        }
    }

    /// Stop the door and the server behind it, and check that neither is still there: no process
    /// names the fleet root, and nothing on the port accepts this volume's token.
    ///
    /// **By its process and by its token, not by "anything on the port"** (SKEIN-1959). A connect
    /// that succeeds says something listens, not whose it is; with the number free between verbs,
    /// another test's server was the something (run 49614403722).
    fn server_down(&self) {
        let killed = stop_doorway(&self.root);
        assert!(
            killed.left.is_empty(),
            "the fixture's doorway or server outlived its stop: {:?}",
            killed.left
        );
        if let Some(answer) = self.answers_as_ours() {
            panic!(
                "the fixture's server still answers on :{} with this volume's token after its \
                 stop: {answer}",
                self.port
            );
        }
    }

    /// The answer, when what listens on the port accepts this volume's API token on the fence
    /// question, which only this fleet's own server does; `None` for no answer or a refusal.
    fn answers_as_ours(&self) -> Option<String> {
        let token = std::fs::read_to_string(self.home.join("private/api-token")).ok()?;
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        let ask = format!(
            "GET /api/fleet/owner HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
             Authorization: Bearer {}\r\n\r\n",
            token.trim()
        );
        stream.write_all(ask.as_bytes()).ok()?;
        let mut raw = Vec::new();
        let _ = stream.read_to_end(&mut raw);
        let answer = String::from_utf8_lossy(&raw).into_owned();
        answer.starts_with("HTTP/1.1 200").then_some(answer)
    }

    /// `skein <args>`, with the server stopped first. The server it starts inherits this
    /// environment through the tmux server it starts, so the pins every test server carries are
    /// here.
    fn verb(&self, args: &[&str]) -> (bool, String) {
        self.server_down();
        let (disk, figures) = common::roomy_disk();
        let out = Command::new(env!("CARGO_BIN_EXE_skein"))
            .args(args)
            .env("SKEIN_HOME", self.home.path())
            .env("SKEIN_FLEET_ROOT", &self.root)
            .env("SKEIN_SERVER_PORT", self.port.to_string())
            .env("SKEIN_WARDEN", common::NO_WARDEN)
            .env("SKEIN_GITHUB_API", common::NO_GITHUB)
            .env("SKEIN_TEST_DOCKER", common::NO_DOCKER)
            .env("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP)
            .env(disk, figures)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("SKEIN_BOX")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("LISTEN_FDS")
            .env_remove("LISTEN_PID")
            .env_remove(INHERITED_ONLY)
            .current_dir(self.home.path())
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.success(), said)
    }

    /// The server's own log, which the supervisor `skein` started keeps on the volume.
    fn log(&self) -> String {
        std::fs::read_to_string(self.home.join("server.log")).unwrap_or_default()
    }

    /// Whether `line` reaches the server's log, waiting for it a bounded while.
    ///
    /// **Waited for, not read once** (SKEIN-1959). The server prints the line before it answers,
    /// but the log is appended by a separate reader at the far end of a FIFO (`skein_logged` in
    /// `src/door.sh`), which nothing waits for. So the verb can be answered and exit before the
    /// line is in the file: try run 49620684304 read the log once, under the whole server binary,
    /// and found no `finish-arrival` line in 2 of 8 runs, though the verb had the route's own
    /// refusal. Only a line that never comes pays the full wait.
    fn logged(&self, line: &str) -> bool {
        let deadline = Instant::now() + LOG_LAG;
        loop {
            if self.log().contains(line) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Whether repo `id` is registered, and archived.
    fn repo(&self, id: &str) -> Option<bool> {
        let text = std::fs::read_to_string(self.home.join("repos.json")).ok()?;
        let repos: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
        repos
            .iter()
            .find(|r| r["id"] == id)
            .map(|r| r["archived"].as_bool().unwrap_or(false))
    }
}

/// **Every verb that writes through the server works with the server down: it starts the server,
/// and the change is the server's** (SKEIN-1519).
///
/// One fleet, installed and never started: no token, no door, no log. Each verb runs with the
/// fleet's server stopped first, so each one has to start it. The first is the fleet's first run.
/// That the write went through the server is read from the server's log, which says the verb that
/// asked beside the route it asked; the verbs that change the registry are also read there.
/// A verb refused by its route (a move that never happened, a clone of nothing) is refused in the
/// route's words, which is the same proof of the path.
///
/// # What was planted and watched to fail it
///
///   * `server_for` answering `None` at its top, as if no server were installed: every verb runs in
///     this process, the server never starts, and the first verb fails for not saying it started
///     one (try run 49578905830, both runs).
#[test]
fn each_verb_that_writes_starts_the_server_and_writes_through_it() {
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot run the doorway or its fleet");
    }
    let fleet = Installed::new("cliclient");
    let through = |fleet: &Installed, verb: &str, route: &str, said: &str| {
        let line = format!("`skein {verb}` from the command line: {route}");
        assert!(
            fleet.logged(&line),
            "`skein {verb}` did not go through the server: its log has no {line:?}. The verb \
             said:\n{said}\nThe server's log:\n{}",
            fleet.log()
        );
    };

    // First run: nothing has ever served this volume, and there is no token yet.
    assert!(!fleet.home.join("private/api-token").exists());
    let (ok, said) = fleet.verb(&["add", "--local", "notes"]);
    assert!(ok, "skein add --local, with no server ever started: {said}");
    assert!(said.contains("skein is starting it"), "{said}");
    assert_eq!(fleet.repo("notes"), Some(false), "{said}");
    through(&fleet, "add", "POST /api/repos", &said);

    let (ok, said) = fleet.verb(&["add", "http://127.0.0.1:1/acme/nothing.git"]);
    assert!(!ok, "a clone of nothing was added: {said}");
    through(&fleet, "add", "POST /api/repos", &said);

    let (ok, said) = fleet.verb(&["archive", "notes"]);
    assert!(ok, "skein archive: {said}");
    assert_eq!(fleet.repo("notes"), Some(true), "{said}");
    through(&fleet, "archive", "POST /api/repos/notes/archive", &said);

    let (ok, said) = fleet.verb(&["unarchive", "notes"]);
    assert!(ok, "skein unarchive: {said}");
    assert_eq!(fleet.repo("notes"), Some(false), "{said}");
    through(&fleet, "unarchive", "POST /api/repos/notes/archive", &said);

    // The four verbs of a move, on a repo that never moved: each is refused by its route.
    for (args, verb, route) in [
        (
            &["repo-arrived", "notes", "0000000000000000"][..],
            "repo-arrived",
            "POST /api/repos/notes/record-arrival",
        ),
        (
            &["unarchive", "notes", "--arrived", "0000000000000000"][..],
            "unarchive",
            "POST /api/repos/notes/finish-arrival",
        ),
        (
            &["bring-back", "notes"][..],
            "bring-back",
            "POST /api/repos/notes/bring-back",
        ),
        (
            &["delete-copy", "notes"][..],
            "delete-copy",
            "POST /api/repos/notes/delete-copy",
        ),
    ] {
        let (ok, said) = fleet.verb(args);
        assert!(!ok, "skein {args:?} on a repo that never moved: {said}");
        through(&fleet, verb, route, &said);
    }

    let (_, said) = fleet.verb(&["stop", "notes-idle"]);
    through(&fleet, "stop", "POST /api/boxes/notes-idle/stop", &said);

    let (ok, said) = fleet.verb(&["remove", "notes", "--confirm", "notes"]);
    assert!(ok, "skein remove: {said}");
    assert_eq!(fleet.repo("notes"), None, "{said}");
    through(&fleet, "remove", "DELETE /api/repos/notes", &said);

    fleet.server_down();
}

/// **`skein restart` with the server down starts it and restarts through its route, and a restart
/// that fails leaves its reason where the board and the next terminal read it** (SKEIN-1932).
///
/// The box has no repository, so the restart is refused before anything is stopped: that is the
/// failure the route did not keep before, and the one a box whose first start failed is restarted
/// into. The server's log says the route was asked by the verb, and `starts/<box>.err` holds the
/// sentence the terminal printed.
///
/// What would make it fail: `skein restart` running `restart_box` in its own process (no line in
/// the server's log), or `restart_box` no longer keeping a refusal from before its start (no
/// record).
#[test]
fn restart_starts_the_server_restarts_through_it_and_keeps_a_failure() {
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot run the doorway or its fleet");
    }
    let fleet = Installed::new("clirestart");
    // Its first start failed, which is all there is of it: a restart of nothing at all is refused.
    std::fs::create_dir_all(fleet.home.join("starts")).unwrap();
    std::fs::write(
        fleet.home.join("starts/nothing-here.err"),
        "an earlier failure",
    )
    .unwrap();
    let (ok, said) = fleet.verb(&["restart", "nothing-here", "--branch", "feat/x"]);
    assert!(!ok, "a box with no repository was restarted: {said}");
    assert!(said.contains("skein is starting it"), "{said}");
    let line = "`skein restart` from the command line: POST /api/boxes/nothing-here/restart";
    assert!(
        fleet.logged(line),
        "`skein restart` did not go through the server: its log has no {line:?}:\n{}",
        fleet.log()
    );
    let kept =
        std::fs::read_to_string(fleet.home.join("starts/nothing-here.err")).unwrap_or_default();
    assert!(
        kept.starts_with("no registered repo for box nothing-here"),
        "the failed restart left no start-failure record: {kept:?}"
    );
    assert!(
        said.contains(kept.lines().next().unwrap_or("?")),
        "the record is not what the terminal was told: {kept:?}\n{said}"
    );
    fleet.server_down();
}
