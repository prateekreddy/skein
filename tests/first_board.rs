//! **The first board of a skein that has just started does not wait for the fleet's disk to be
//! measured** (SKEIN-2158).
//!
//! The disk is walked, every box's every file, and on a cold fleet that takes minutes. A process that
//! has never walked it has no figure to show, so the rows come without one and it follows.
//!
//! A test binary of its own, with one test: the figure is remembered for the life of a process, and
//! this is about a process that has none.

mod common;

use common::{env_lock, env_pins, Scratch, NO_WARDEN};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const BOX: &str = "web-one";

/// A walk held at the last thing it reads, the CI build settings of a box's repo, by a FIFO in their
/// place: opening one to read waits for a writer. Nothing the board reads is held. Let go on drop, so
/// a failed test leaves no thread waiting.
struct Held(PathBuf);

impl Held {
    fn at(path: PathBuf) -> Held {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.is_ok_and(|s| s.success()), "no FIFO at {path:?}");
        Held(path)
    }

    /// Let go of the walk that is waiting, or say that none is.
    fn let_go(&self) -> std::io::Result<()> {
        // Without a reader this fails (ENXIO) rather than waits.
        let mut writer = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.0)?;
        // No later walk is held.
        std::fs::remove_file(&self.0)?;
        writer.write_all(b"{}")
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.let_go();
    }
}

/// `ask` on a thread of its own, so that one that waits fails the test instead of hanging it.
fn asked<T: Send + 'static>(ask: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (say, hear) = channel();
    std::thread::spawn(move || say.send(ask()));
    hear
}

/// **What makes this fail**: `fleet::fleet_disk_shown` waiting for the first walk (`Gate::get_last` in
/// place of `Gate::get_known`), and then nothing comes while the walk is held; `diskask::with_figures`
/// asking `fleet_disk_usage`, and then the Inbox does not; a box with no figure read as one of 0; or
/// the walk not asked for behind the board, and then the figure never comes.
#[test]
fn the_first_board_comes_while_the_disk_is_still_being_measured() {
    let _env = env_lock();
    let root = Scratch::temp("skein-first-board");
    let (home, fleet) = (root.join("skein"), root.join("boxes"));
    let mut pins = env_pins();
    pins.set("SKEIN_HOME", &home)
        .set("SKEIN_FLEET_ROOT", &fleet)
        .set("SKEIN_WARDEN", NO_WARDEN)
        .set("SKEIN_TEST_DOCKER", "/dev/null/docker")
        .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
    // The board also reads the sandbox's figures, which are not what this asserts.
    let _stood_in = skein::place::seam::expecting(&[common::crossings::READINGS]);
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("config.json"),
        r#"{ "fleet_sandbox": "skein-fleet" }"#,
    )
    .unwrap();
    skein::repos::save_repos(&[skein::repos::Repo {
        id: "web".into(),
        store: home
            .join("repos/web/store/data")
            .to_string_lossy()
            .into_owned(),
        ..Default::default()
    }])
    .unwrap();
    let dir = fleet.join(BOX);
    std::fs::create_dir_all(dir.join("tree")).unwrap();
    std::fs::write(dir.join("tree/file"), vec![b'x'; 4096]).unwrap();
    skein::place::record_place(
        BOX,
        &skein::place::PlaceRecord {
            sandbox: "skein-fleet".into(),
            home: dir.join("home").to_string_lossy().into_owned(),
            tree: dir.join("tree").to_string_lossy().into_owned(),
            sock: dir.join("session.sock").to_string_lossy().into_owned(),
            ..Default::default()
        },
    )
    .unwrap();
    let walk = Held::at(skein::fleet::ci_builds_path("web"));
    let soon = Duration::from_secs(20);

    let rows = asked(skein::board::load_views)
        .recv_timeout(soon)
        .expect("the first board waited for the walk of the fleet's disk");
    let row = rows.iter().find(|v| v.name == BOX).expect("the box's row");
    assert_eq!(
        (row.disk_mb, row.disk_at.as_deref()),
        (None, None),
        "a box that has not been measured was given a figure"
    );

    // The Inbox's row of an ask for more disk, made while the walk is held.
    let ask = skein::diskask::Ask {
        box_name: BOX.into(),
        size: "20g".into(),
        mb: 20 * 1024,
        ..Default::default()
    };
    let figures = asked(move || skein::diskask::with_figures(vec![ask]))
        .recv_timeout(soon)
        .expect("the Inbox waited for the walk of the fleet's disk");
    let (ask, now, using) = &figures[0];
    assert_eq!(*using, None);
    let says = skein::diskask::headline(ask, now.unwrap_or_default(), *using);
    assert!(
        !says.contains("using"),
        "it says what the box uses: {says:?}"
    );

    // The health check needs figures to name a box by, so it waits, and is given them.
    let last = asked(skein::fleet::fleet_disk_last);

    let until = Instant::now() + soon;
    while let Err(why) = walk.let_go() {
        assert!(Instant::now() < until, "no walk was under way: {why}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let last = last.recv_timeout(soon).expect("the walk never ended");
    assert!(last.is_some_and(|boxes| boxes.contains_key(BOX)));
    let row = skein::board::load_views()
        .into_iter()
        .find(|v| v.name == BOX)
        .expect("the box's row");
    assert!(
        row.disk_mb.is_some_and(|mb| mb > 0) && row.disk_at.is_some(),
        "the walk ended and the board has no figure from it: {:?}",
        row.disk_mb
    );
}
