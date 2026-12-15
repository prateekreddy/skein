//! The command line as a client of the server (SKEIN-1519): a verb that changes state asks the
//! server to make the change, and starts the server when it is not answering.

use super::*;

/// The installed fleet this file's verbs run against: a volume, a fleet root with the `skein-server`
/// this `cargo test` built where `bootstrap.sh` installs one, and a port of its own for the door.
struct Installed {
    home: Scratch,
    root: PathBuf,
    port: u16,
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
        Installed {
            home,
            root,
            port: free_port(),
        }
    }

    /// Stop the door and the server behind it, and check nothing answers on the port after.
    fn server_down(&self) {
        let killed = stop_doorway(&self.root);
        assert!(
            killed.left.is_empty(),
            "the fixture's server outlived its stop: {:?}",
            killed.left
        );
        assert!(
            TcpStream::connect(("127.0.0.1", self.port)).is_err(),
            "something still answers on :{} with the fixture's server stopped",
            self.port
        );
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
            .env("SKEIN_REGISTRY", "")
            .env(disk, figures)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("SKEIN_SHARED")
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
///     this process, the server never starts, and the first log assertion fails.
///   * The verb header left off the request (`named` false in `call`): the server serves the
///     change and logs nothing, and the same assertion fails.
#[test]
fn each_verb_that_writes_starts_the_server_and_writes_through_it() {
    if !have("tmux") || !have("python3") {
        return skip("this machine lacks tmux/python3, so it cannot run the doorway or its fleet");
    }
    let fleet = Installed::new("cliclient");
    let through = |fleet: &Installed, verb: &str, route: &str| {
        let line = format!("`skein {verb}` from the command line: {route}");
        assert!(
            fleet.log().contains(&line),
            "`skein {verb}` did not go through the server: its log has no {line:?}:\n{}",
            fleet.log()
        );
    };

    // First run: nothing has ever served this volume, and there is no token yet.
    assert!(!fleet.home.join("private/api-token").exists());
    let (ok, said) = fleet.verb(&["add", "--local", "notes"]);
    assert!(ok, "skein add --local, with no server ever started: {said}");
    assert!(said.contains("skein is starting it"), "{said}");
    assert_eq!(fleet.repo("notes"), Some(false), "{said}");
    through(&fleet, "add", "POST /api/repos");

    let (ok, said) = fleet.verb(&["add", "http://127.0.0.1:1/acme/nothing.git"]);
    assert!(!ok, "a clone of nothing was added: {said}");
    through(&fleet, "add", "POST /api/repos");

    let (ok, said) = fleet.verb(&["archive", "notes"]);
    assert!(ok, "skein archive: {said}");
    assert_eq!(fleet.repo("notes"), Some(true), "{said}");
    through(&fleet, "archive", "POST /api/repos/notes/archive");

    let (ok, said) = fleet.verb(&["unarchive", "notes"]);
    assert!(ok, "skein unarchive: {said}");
    assert_eq!(fleet.repo("notes"), Some(false), "{said}");
    through(&fleet, "unarchive", "POST /api/repos/notes/archive");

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
        through(&fleet, verb, route);
    }

    let _ = fleet.verb(&["stop", "notes-idle"]);
    through(&fleet, "stop", "POST /api/boxes/notes-idle/stop");

    let (ok, said) = fleet.verb(&["remove", "notes"]);
    assert!(ok, "skein remove: {said}");
    assert_eq!(fleet.repo("notes"), None, "{said}");
    through(&fleet, "remove", "DELETE /api/repos/notes");

    fleet.server_down();
}
