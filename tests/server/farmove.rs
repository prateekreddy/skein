//! A repo moved to a paired machine with a box of it running, over a link that is cut and by servers
//! that stop half way (SKEIN-2081). `movestream.rs` holds the move that nothing disturbs, of a repo
//! with no boxes, and `tests/move_repo.rs` what a box's move carries.
//!
//! A box's checkout lands at the path it had, so both machines run their boxes under one fleet root
//! path. Here that is one machine, so the second server and its boxes are in a mount namespace of
//! their own, where a directory of its own is at that path ([`with_fleet_at`]).

use super::link::Link;
use super::movestream::*;
use super::pair::{let_in, pair_through_the_pages};
use super::*;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;

/// What of the bundle takes long enough to send, and to import, for a test to act half way.
const BIG: usize = 96 << 20;
const BOX: &str = "web-main";

/// Run `cmd` where the directory `own` is at `at`, as this user, and nothing else differs. The
/// process keeps its pid.
fn with_fleet_at(cmd: &mut Command, own: &Path, at: &Path) {
    let path = |p: &Path| CString::new(p.as_os_str().as_bytes()).unwrap();
    let (own, at) = (path(own), path(at));
    // SAFETY: neither call can fail or touches memory.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let writes = [
        (c"/proc/self/setgroups", CString::new("deny").unwrap()),
        (
            c"/proc/self/uid_map",
            CString::new(format!("{uid} {uid} 1")).unwrap(),
        ),
        (
            c"/proc/self/gid_map",
            CString::new(format!("{gid} {gid} 1")).unwrap(),
        ),
    ];
    let ok = |r: i64| match r {
        -1 => Err(std::io::Error::last_os_error()),
        r => Ok(r as i32),
    };
    // SAFETY: only system calls between fork and exec, on strings made before the fork.
    unsafe {
        cmd.pre_exec(move || {
            ok(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS).into())?;
            for (file, text) in &writes {
                let fd = ok(libc::open(file.as_ptr(), libc::O_WRONLY).into())?;
                let text = text.as_bytes();
                ok(libc::write(fd, text.as_ptr().cast(), text.len()) as i64)?;
                libc::close(fd);
            }
            ok(libc::mount(
                own.as_ptr(),
                at.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND | libc::MS_REC,
                std::ptr::null(),
            )
            .into())?;
            Ok(())
        });
    }
}

/// `laptop`, where the repo is, and `mac-studio`, where it goes.
struct Machines {
    laptop: Option<Kid>,
    studio: Option<Kid>,
    from: String,
    to: String,
    link: Link,
    from_home: Scratch,
    to_home: Scratch,
}

/// Every box ends with the test however it ends: one left running holds the test process's output
/// open, and a failure would then be a run that never finishes.
impl Drop for Machines {
    fn drop(&mut self) {
        (self.laptop, self.studio) = (None, None);
        for home in [&self.from_home, &self.to_home] {
            for (pid, _) in common::processes_under(home.path()) {
                // SAFETY: a process of this test's own scratch directory.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
        }
    }
}

impl Machines {
    /// The directory the boxes of `home` are in.
    fn boxes(home: &Scratch) -> PathBuf {
        fleet_root_in(home)
    }

    fn start(home: &Scratch, name: &str, fleet: &Path, port: bool) -> (Kid, String) {
        let own = Machines::boxes(home);
        std::fs::create_dir_all(own.join(".skein")).unwrap();
        std::fs::write(own.join(".skein/machine-name"), name).unwrap();
        // The home of the sandbox its boxes are made in, never this runner's.
        let user = home.join("sandbox-home");
        std::fs::create_dir_all(user.join(".claude")).unwrap();
        let mut cmd = skein_server();
        cmd.env("SKEIN_HOME", home.path())
            .env("SKEIN_FLEET_ROOT", fleet)
            .env("SKEIN_WARDEN", "127.0.0.1:1")
            .env("SKEIN_MACHINE_LOOK", "1")
            .env("HOME", &user)
            .env("GIT_CONFIG_GLOBAL", home.join("test-gitconfig"))
            .env(common::roomy_disk().0, common::roomy_disk().1)
            .env_remove("SKEIN_MACHINE_ADDR")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if port {
            let _ = std::fs::remove_file(home.join("private/machine/port"));
            let_in(home);
            cmd.env("SKEIN_MACHINE_ADDR", "127.0.0.1:0");
        }
        if own != fleet {
            with_fleet_at(&mut cmd, &own, fleet);
        }
        let (child, addr) = serving(&mut cmd);
        (Kid(child), addr)
    }

    fn start_studio(&mut self) {
        self.studio = None;
        let fleet = Machines::boxes(&self.from_home);
        let (kid, to) = Machines::start(&self.to_home, "mac-studio", &fleet, true);
        (self.studio, self.to) = (Some(kid), to);
        self.link.leads_to(&port_of(&self.to_home));
    }

    fn start_laptop(&mut self) {
        self.laptop = None;
        let fleet = Machines::boxes(&self.from_home);
        let (kid, from) = Machines::start(&self.from_home, "laptop", &fleet, false);
        (self.laptop, self.from) = (Some(kid), from);
    }

    /// Two machines paired, with repo `web` on the laptop.
    fn new(tag: &str) -> Machines {
        let (from_home, to_home) = (
            token_home_for_boxes(&format!("farmove-{tag}-from")),
            token_home_for_boxes(&format!("farmove-{tag}-to")),
        );
        let fleet = Machines::boxes(&from_home);
        std::fs::create_dir_all(&fleet).unwrap();
        // The repo's address, as an add would have recorded it, leads git to the laptop's `up`.
        let address = format!(
            "[url \"file://{}/\"]\n\tinsteadOf = https://git.example.test/\n",
            from_home.join("up").display()
        );
        for home in [&from_home, &to_home] {
            std::fs::write(home.join("test-gitconfig"), &address).unwrap();
            std::fs::write(
                home.join("config.json"),
                r#"{"fleet_sandbox":"test-fleet"}"#,
            )
            .unwrap();
            let _env = common::env_lock();
            let mut pins = common::env_pins();
            pins.set("SKEIN_HOME", home.path())
                .set("SKEIN_FLEET_ROOT", Machines::boxes(home));
            common::plant_claude_rollout();
        }
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(from_home.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q", "--bare", "-b", "main", "up/acme/web.git"]);
        git(&["init", "-q", "-b", "main", "seed"]);
        std::fs::write(from_home.join("seed/README.md"), "hello\n").unwrap();
        git(&["-C", "seed", "add", "README.md"]);
        git(&["-C", "seed", "commit", "-qm", "first"]);
        git(&["-C", "seed", "push", "-q", "../up/acme/web.git", "main"]);
        let store = from_home.join("repos/web/store/data");
        {
            let _env = common::env_lock();
            let mut pins = common::env_pins();
            pins.set("SKEIN_HOME", from_home.path())
                .set("SKEIN_FLEET_ROOT", &fleet);
            skein::kit::ensure_store(&store).unwrap();
            skein::probes::ensure_probe_in(&store).unwrap();
        }
        std::fs::write(
            from_home.join("repos.json"),
            serde_json::json!([{ "id": "web", "source": "https://git.example.test/acme/web.git",
                "store": store }])
            .to_string(),
        )
        .unwrap();
        std::fs::write(to_home.join("repos.json"), "[]").unwrap();

        let (studio, to) = Machines::start(&to_home, "mac-studio", &fleet, true);
        let (laptop, from) = Machines::start(&from_home, "laptop", &fleet, false);
        let link = Link::to(&port_of(&to_home));
        pair_through_the_pages(&to, &from, &link.port);
        std::fs::write(store.join("big.bin"), vec![b'b'; BIG]).unwrap();
        Machines {
            laptop: Some(laptop),
            studio: Some(studio),
            from,
            to,
            link,
            from_home,
            to_home,
        }
    }

    fn move_it(&self) {
        let (status, raw) = post(
            &self.from,
            "/api/repos/web/move-to-machine",
            serde_json::json!({ "machine": "mac-studio" }),
        );
        assert_eq!(status, 200, "{raw}");
    }

    /// Wait until the stream to mac-studio has begun and is not whole.
    fn half_sent(&self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let pr = progress_until(&self.from, "web", &["send", "check", "done", "failed"], 60);
            assert_eq!(pr["stage"], "send", "the stream could not be caught: {pr}");
            if pr["written"].as_u64() > Some(1 << 20) {
                return;
            }
            assert!(Instant::now() < deadline, "nothing was sent: {pr}");
        }
    }

    fn ended(&self) -> serde_json::Value {
        progress_until(&self.from, "web", &["done", "failed", "cancelled"], 90)
    }

    /// The names of what mac-studio has of the repo, whatever it says of it.
    fn on_studio(&self) -> Vec<PathBuf> {
        let home = self.to_home.path();
        let mut all = vec![
            home.join("repos/web"),
            home.join(".skein-import/web"),
            Machines::boxes(&self.to_home).join(BOX),
            Machines::boxes(&self.to_home).join(".skein-import/web"),
        ];
        let arriving = home.join(".skein-import-files");
        all.extend(names_in(&arriving).into_iter().map(|n| arriving.join(n)));
        all.retain(|p| p.exists());
        all
    }

    fn studio_keeps_nothing(&self, when: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.on_studio().is_empty() {
            let left = self.on_studio();
            assert!(Instant::now() < deadline, "{when}, mac-studio has {left:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(row_on(&self.to, "web").is_null(), "{when}");
    }
}

/// The pid of `BOX`'s session as the skein at `home` records it, while it runs.
fn running_in(home: &Scratch) -> Option<u32> {
    let text = std::fs::read(home.join(format!("places/{BOX}.json"))).ok()?;
    let record: serde_json::Value = serde_json::from_slice(&text).ok()?;
    let pid = u32::try_from(record["ns_pid"].as_u64()?).ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    comm.starts_with("tmux: server").then_some(pid)
}

/// What `script` says, run in `BOX` by the tmux server that is its session, which the skein at
/// `home` started. `at` is its checkout as the box names it.
fn in_the_box(home: &Scratch, at: &Path, script: &str) -> String {
    let own = Machines::boxes(home).join(BOX);
    let said = own.join("tree/.said");
    let _ = std::fs::remove_file(&said);
    let run = format!(
        "cd {} && {{ {script}; }} > .said.tmp 2>&1; mv .said.tmp .said",
        at.display()
    );
    let out = Command::new("tmux")
        .arg("-S")
        .arg(own.join("session.sock"))
        .args(["run-shell", &run])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text =
        std::fs::read_to_string(&said).unwrap_or_else(|e| panic!("no answer ({e}): {out:?}"));
    std::fs::remove_file(&said).unwrap();
    text
}

/// **A repo with a box running moves, through a cut link and a mac-studio that stops while it takes
/// the repo in, and its box runs there on its own work.** Nothing half-moved is left on mac-studio
/// at any point, the repo comes back to the laptop each time the move is called off, and it is
/// never running on both.
///
/// What would make each part fail: mac-studio keeping what a cut stream brought; Cancel after it
/// leaving the repo archived, or its box unable to start; mac-studio, started again, keeping its
/// half of the import, so that it refuses the next move as part of an earlier one; the box not
/// started there, or started on another checkout than the one that travelled.
#[test]
fn a_running_box_moves_through_a_cut_link_and_a_stopped_server() {
    if !common::bwrap_works() || !have("tmux") || !have("python3") || !have("git") {
        return skip("this machine cannot make a bwrap namespace, or lacks tmux, python3 or git");
    }
    let mut m = Machines::new("box");
    let tree = Machines::boxes(&m.from_home).join(BOX).join("tree");
    let (status, raw) = post(
        &m.from,
        &format!("/api/boxes/{BOX}/create"),
        serde_json::json!({ "repo": "web" }),
    );
    assert_eq!(status, 202, "{raw}");
    let made = json_of(&raw)["id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(90);
    while running_in(&m.from_home).is_none() {
        if Instant::now() > deadline {
            let (_, act) = http_get(&m.from, &format!("/api/acts/{made}"));
            panic!("the box never started: {act}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    in_the_box(&m.from_home, &tree, "echo 'not committed' > work.txt");
    let start_here = |m: &Machines| {
        let (code, raw) = post(
            &m.from,
            &format!("/api/boxes/{BOX}/restart"),
            serde_json::json!({}),
        );
        assert_eq!(code, 200, "{raw}");
        until_box("the box did not start again on the laptop", &m.from_home);
    };

    // The link goes while the repo is on its way.
    m.move_it();
    m.half_sent();
    m.link.cut();
    let cut = Instant::now();
    let pr = m.ended();
    assert_eq!(pr["stage"], "failed", "{pr}");
    let took = cut.elapsed();
    assert!(
        took < Duration::from_secs(30),
        "it stood still for {took:?}"
    );
    assert!(
        pr["said"]
            .as_str()
            .is_some_and(|s| s.starts_with("Copying stopped:")
                && s.contains("Nothing was started on mac-studio")),
        "{pr}"
    );
    assert_eq!(running_in(&m.from_home), None, "it ran while it was moved");
    m.studio_keeps_nothing("after a cut link");
    let (status, raw) = post(&m.from, "/api/repos/web/move-cancel", serde_json::json!({}));
    assert_eq!(status, 200, "{raw}");
    start_here(&m);
    m.link.mend();

    // mac-studio stops while it takes the repo in.
    m.move_it();
    let receipt = m.to_home.join(".skein-import/web/receipt.json");
    until_there(&receipt);
    m.studio = None;
    assert!(
        receipt.exists() && std::fs::read_to_string(m.to_home.join("repos.json")).unwrap() == "[]",
        "the import had ended, so this proves nothing"
    );
    let pr = m.ended();
    assert_eq!(pr["stage"], "failed", "{pr}");
    assert!(
        pr["said"]
            .as_str()
            .is_some_and(|s| s.contains("Unarchive on that page calls the move off")),
        "{pr}"
    );
    m.start_studio();
    m.studio_keeps_nothing("after it stopped half way");
    let (status, raw) = post(
        &m.from,
        "/api/repos/web/archive",
        serde_json::json!({ "archived": false }),
    );
    assert_eq!(status, 200, "{raw}");
    start_here(&m);

    // And then nothing is in its way.
    m.move_it();
    let pr = m.ended();
    assert_eq!(pr["stage"], "done", "{pr}");
    assert!(
        pr["said"]
            .as_str()
            .is_some_and(|s| s.contains(&format!("Started there: {BOX}."))),
        "{pr}"
    );
    assert_eq!(running_in(&m.from_home), None, "it runs on both");
    until_box("it does not run on mac-studio", &m.to_home);
    assert_eq!(
        in_the_box(
            &m.to_home,
            &tree,
            "git log --format=%s -1; cat work.txt; git status --porcelain work.txt"
        ),
        "first\nnot committed\n?? work.txt\n"
    );
    assert!(
        !tree.join(".said.tmp").exists() && !tree.join(".said").exists(),
        "the box there works in the laptop's checkout"
    );
    let (code, raw) = post(
        &m.from,
        &format!("/api/boxes/{BOX}/restart"),
        serde_json::json!({}),
    );
    assert_eq!(code, 500, "the laptop started it too: {raw}");
}

fn until_box(what: &str, home: &Scratch) {
    let deadline = Instant::now() + Duration::from_secs(90);
    while running_in(home).is_none() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// **A move whose link died without a word once the whole repo was sent is called off**
/// (SKEIN-2104): Cancel ends the wait at once, the repo runs on the laptop again, and the copy that
/// landed on mac-studio cannot be started there by hand, so it is live on one machine only.
///
/// What would make it fail: Cancel refused once the last chunk has gone, or not ending the wait; the
/// repo left archived; mac-studio's copy able to run without the laptop's answer.
#[test]
fn a_move_that_waits_on_a_dead_link_is_called_off() {
    let m = Machines::new("quiet");
    m.move_it();
    m.half_sent();
    m.link.go_quiet();
    progress_until(&m.from, "web", &["check"], 60);
    let deadline = Instant::now() + Duration::from_secs(90);
    while row_on(&m.to, "web").is_null() {
        assert!(Instant::now() < deadline, "the import never landed");
        std::thread::sleep(Duration::from_millis(100));
    }
    let pr = progress_until(&m.from, "web", &["check", "done", "failed"], 5);
    assert_eq!(pr["stage"], "check", "its answer arrived: {pr}");

    let (status, raw) = post(&m.from, "/api/repos/web/move-cancel", serde_json::json!({}));
    assert_eq!(status, 200, "{raw}");
    let pr = progress_until(&m.from, "web", &["done", "failed", "cancelled"], 20);
    assert_eq!(pr["stage"], "cancelled", "{pr}");
    assert!(
        pr["said"]
            .as_str()
            .is_some_and(|s| s.starts_with("web runs here again. mac-studio had the whole copy")),
        "{pr}"
    );
    let here = row_on(&m.from, "web");
    assert!(
        here["archived"] != true && here["moving"].is_null(),
        "{here}"
    );
    let left = names_in(&m.from_home.join("moves"));
    assert!(left.is_empty(), "its bundle was kept: {left:?}");

    let (status, raw) = post(
        &m.to,
        "/api/repos/web/archive",
        serde_json::json!({ "archived": false }),
    );
    assert_ne!(status, 200, "mac-studio runs it too: {raw}");
    assert_eq!(row_on(&m.to, "web")["archived"], true);
}

/// **A move asked for again is taken at once after a cut link, and after a Cancel that came while
/// mac-studio took the whole copy in it is refused with what to wait for** (SKEIN-2155). A stream
/// cut short is never imported, so nothing of it is in the way; a whole copy is imported to its end.
///
/// What would make it fail: a part of a stream left there and counted as an import; the import that
/// runs said to be a part kept from an earlier one, whose folders the person is told to remove.
#[test]
fn a_move_asked_for_again_is_taken_or_says_what_it_waits_for() {
    let m = Machines::new("again");
    let cancel = || {
        let (status, raw) = post(&m.from, "/api/repos/web/move-cancel", serde_json::json!({}));
        assert_eq!(status, 200, "{raw}");
        progress_until(&m.from, "web", &["cancelled"], 30)
    };
    let again = || loop {
        let answer = post(
            &m.from,
            "/api/repos/web/move-to-machine",
            serde_json::json!({ "machine": "mac-studio" }),
        );
        // The laptop reads cancelled just before what drove that move has ended.
        if body_of(&answer.1) != "web is already being moved." {
            return answer;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    m.move_it();
    m.half_sent();
    m.link.cut();
    let pr = m.ended();
    assert_eq!(pr["stage"], "failed", "{pr}");
    m.link.mend();
    cancel();
    let (status, raw) = again();
    assert_eq!(status, 200, "{raw}");

    progress_until(&m.from, "web", &["check"], 60);
    let receipt = m.to_home.join(".skein-import/web/receipt.json");
    until_there(&receipt);
    cancel();
    let (status, raw) = again();
    assert!(
        row_on(&m.to, "web").is_null(),
        "the import had ended, so this proves nothing"
    );
    let why = body_of(&raw);
    assert_eq!(status, 409, "{raw}");
    assert!(
        why.contains("mac-studio is still taking in a copy of web")
            && !why.contains(".skein-import"),
        "{why}"
    );

    // It ends there as the words say, and the copy is the person's to remove.
    let deadline = Instant::now() + Duration::from_secs(90);
    let why = loop {
        let (status, raw) = again();
        assert_eq!(status, 409, "it took the place of a whole copy: {raw}");
        if !body_of(&raw).contains("still taking in") {
            break raw;
        }
        assert!(Instant::now() < deadline, "the import never ended: {raw}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        why.contains("mac-studio already has a repo called web"),
        "{why}"
    );
    assert_eq!(row_on(&m.to, "web")["archived"], true);
}

/// Wait for the file at `path`.
fn until_there(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(90);
    while !path.exists() {
        assert!(Instant::now() < deadline, "{path:?} never came");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Where the laptop's skein stops in [`a_restart_of_the_laptop_at_each_stage_of_a_move`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    Packing,
    Sending,
    Importing,
    Imported,
    Recorded,
}

impl Machines {
    /// The command a stopped laptop left packing.
    fn kill_the_rest(&self) {
        for (pid, argv) in common::processes_under(self.from_home.path()) {
            // mac-studio's skein names the laptop's fleet root too.
            if argv.contains("send-repo") {
                // SAFETY: a process of this test's own scratch directory.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
        }
    }

    /// Bring the move to `at` and stop the laptop's skein there, with the command that packs.
    fn stopped_at(&mut self, at: At) {
        self.move_it();
        match at {
            At::Packing => {
                progress_until(&self.from, "web", &["pack"], 60);
            }
            At::Sending => self.half_sent(),
            At::Importing => {
                self.half_sent();
                progress_until(&self.from, "web", &["check"], 60);
            }
            At::Imported | At::Recorded => {
                self.half_sent();
                self.link.go_quiet();
                let deadline = Instant::now() + Duration::from_secs(90);
                while row_on(&self.to, "web").is_null() {
                    assert!(Instant::now() < deadline, "the import never landed");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        self.laptop = None;
        self.kill_the_rest();
        if at == At::Recorded {
            let file = self.from_home.join("repos.json");
            let mut rows: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
            rows[0]["moving"]["arrived"] = true.into();
            rows[0]["moving"]["stage"] = "start".into();
            std::fs::write(&file, rows.to_string()).unwrap();
        }
        self.link.mend();
    }
}

/// **A move goes on over a restart of the laptop's skein, from whatever stage it was at**
/// (SKEIN-2115), and ends with the repo running on mac-studio and nowhere else. What each stage
/// left before the move was on the repo's record, and what is done with it now:
///
/// - packing: archived, and nothing went on; packed again.
/// - sending: the same; mac-studio is asked, has none of it, and it is sent whole.
/// - sent, waiting for the import: the same, with the whole bundle on mac-studio, which does not
///   import what came over a connection that ended; asked after, and sent whole again. An import
///   that had begun goes on, and is asked after until it has landed.
/// - imported there, not recorded here: the copy waited there for a code nobody had; recorded here
///   and started there.
/// - recorded here, not started there: archived on both; started there.
///
/// At every one the laptop said nothing was being moved, and refused Cancel.
///
/// What would make it fail: `drive_moves` driving nothing; a stage taken from anything but the
/// record; what became of a copy guessed and not asked.
#[test]
fn a_restart_of_the_laptop_at_each_stage_of_a_move() {
    for at in [
        At::Packing,
        At::Sending,
        At::Importing,
        At::Imported,
        At::Recorded,
    ] {
        let mut m = Machines::new(&format!("at-{at:?}").to_lowercase());
        m.stopped_at(at);
        m.start_laptop();
        let pr = m.ended();
        assert_eq!(pr["stage"], "done", "{at:?}: {pr}");
        let here = row_on(&m.from, "web");
        assert!(
            here["archived"] == true
                && here["moving"]["arrived"] == true
                && here["moving"]["restarted"] == true,
            "{at:?}: {here}"
        );
        let there = row_on(&m.to, "web");
        assert!(
            there["archived"] != true && there["arrival"].is_null(),
            "{at:?}: {there}"
        );
        let left = names_in(&m.from_home.join("moves"));
        assert!(left.is_empty(), "{at:?}: its bundle was kept: {left:?}");
    }
}

/// **While mac-studio cannot be asked what became of the copy, neither machine starts it**, the
/// page says so and what to do, and Cancel still brings it back (SKEIN-2115). Asked again once
/// mac-studio answers, the move goes on by itself.
///
/// What would make it fail: a copy that may be there taken for lost, so that the repo is packed
/// again or called off; Cancel refused after a restart; a copy whose move was called off started.
#[test]
fn a_copy_that_cannot_be_asked_after_starts_nowhere() {
    for cancel in [false, true] {
        let mut m = Machines::new(if cancel { "unasked-off" } else { "unasked" });
        m.stopped_at(At::Imported);
        m.studio = None;
        m.start_laptop();
        let deadline = Instant::now() + Duration::from_secs(60);
        let here = loop {
            let here = row_on(&m.from, "web");
            if here["moving"]["said"].is_string() {
                break here;
            }
            assert!(Instant::now() < deadline, "it says nothing: {here}");
            std::thread::sleep(Duration::from_millis(200));
        };
        let said = here["moving"]["said"].as_str().unwrap();
        assert!(
            said.contains("web runs on neither machine") && said.contains("Start mac-studio"),
            "{said}"
        );
        assert!(
            here["archived"] == true && here["moving"]["arrived"] != true,
            "{here}"
        );
        if cancel {
            let (status, raw) = post(&m.from, "/api/repos/web/move-cancel", serde_json::json!({}));
            assert_eq!(status, 200, "{raw}");
            let pr = m.ended();
            assert_eq!(pr["stage"], "cancelled", "{pr}");
            assert!(row_on(&m.from, "web")["archived"] != true);
        }
        m.start_studio();
        if !cancel {
            let pr = m.ended();
            assert_eq!(pr["stage"], "done", "{pr}");
            assert_eq!(row_on(&m.from, "web")["archived"], true);
            assert!(row_on(&m.to, "web")["archived"] != true);
            continue;
        }
        // Longer than a pass of the reconciler that would start it.
        std::thread::sleep(Duration::from_secs(35));
        assert_eq!(row_on(&m.to, "web")["archived"], true);
    }
}

/// **A move by file cut off by a restart is called off, unless the command that writes the file
/// goes on by itself** (SKEIN-2115): the passphrase is kept nowhere, so it is not begun again.
///
/// What would make it fail: the repo left archived with a file that will never be whole; a command
/// that still runs taken for one that ended, and the repo unarchived under it.
#[test]
fn a_restart_during_a_move_by_file_keeps_the_file_or_the_repo() {
    for killed in [true, false] {
        let mut m = Machines::new(if killed { "file-cut" } else { "file-on" });
        let (status, raw) = post(
            &m.from,
            "/api/repos/web/move-to-file",
            serde_json::json!({ "passphrase": "correct horse battery" }),
        );
        assert_eq!(status, 200, "{raw}");
        progress_until(&m.from, "web", &["pack", "seal"], 60);
        m.laptop = None;
        if killed {
            m.kill_the_rest();
        }
        m.start_laptop();
        let pr = m.ended();
        let row = row_on(&m.from, "web");
        let left = names_in(&m.from_home.join("moves"));
        if killed {
            assert_eq!(pr["stage"], "cancelled", "{pr}");
            assert!(
                pr["said"]
                    .as_str()
                    .unwrap()
                    .contains("the move was called off")
                    && row["move_ended"]["restarted"] == true,
                "{pr}"
            );
            assert!(
                row["archived"] != true && left.is_empty(),
                "{row}: {left:?}"
            );
        } else {
            assert_eq!(pr["stage"], "done", "{pr}");
            assert!(
                row["archived"] == true && left.len() == 1,
                "{row}: {left:?}"
            );
        }
    }
}
