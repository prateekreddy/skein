//! How many directories an idle server lists and how many files it opens, counted by the kernel
//! (SKEIN-2029).
//!
//! That is what an idle server spent a whole core on: `resource_signal::write_every_box` runs
//! once a minute over every box, and a box is a checkout, build folders and caches, tens of
//! thousands of directories. CPU time says little on a busy machine, so this counts: an inotify
//! watch on every directory of a made-up fleet reports each time one is opened to be listed, and
//! each time a file in one is opened. `inbox::keep_every_box` and `inbox::read_outboxes` run every
//! ten and every two seconds over records on the host's disk, where an open is a round trip.

#![cfg(target_os = "linux")]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Counts, by the kernel's own report, how often each directory under a tree is opened.
struct Listings {
    fd: OwnedFd,
    dirs: BTreeMap<i32, PathBuf>,
}

impl Listings {
    /// Watch every directory under `roots`.
    fn watch(roots: &[PathBuf]) -> Listings {
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        assert!(raw >= 0, "inotify: {}", std::io::Error::last_os_error());
        let mut out = Listings {
            fd: unsafe { OwnedFd::from_raw_fd(raw) },
            dirs: BTreeMap::new(),
        };
        for root in roots {
            out.add(root);
        }
        out.take();
        out
    }

    /// Watch `root` and every directory under it.
    fn add(&mut self, root: &Path) {
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in fs::read_dir(&dir).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    stack.push(e.path());
                }
            }
            let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).unwrap();
            let wd =
                unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), libc::IN_OPEN) };
            assert!(
                wd >= 0,
                "watching {}: {}",
                dir.display(),
                std::io::Error::last_os_error()
            );
            self.dirs.insert(wd, dir);
        }
    }

    /// Each directory listed since the last call, once for each time.
    fn take(&mut self) -> Vec<PathBuf> {
        self.drain().0
    }

    /// Each directory listed since the last call, once for each time, and how many times a file in
    /// one was opened.
    fn drain(&mut self) -> (Vec<PathBuf>, usize) {
        let (mut out, mut files) = (Vec::new(), 0);
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return (out, files);
            }
            let mut at = 0usize;
            while at < n as usize {
                // SAFETY: the kernel writes whole events, each `len` bytes of name after its header.
                let e = unsafe {
                    buf.as_ptr()
                        .add(at)
                        .cast::<libc::inotify_event>()
                        .read_unaligned()
                };
                assert_eq!(e.mask & libc::IN_Q_OVERFLOW, 0, "events were lost");
                if e.mask & libc::IN_ISDIR != 0 && e.len == 0 {
                    out.extend(self.dirs.get(&e.wd).cloned());
                } else if e.mask & libc::IN_ISDIR == 0 {
                    files += 1;
                }
                at += std::mem::size_of::<libc::inotify_event>() + e.len as usize;
            }
        }
    }
}

/// `n` directories `d0`.. under `at`, each holding `files` small files.
fn dirs(at: &Path, n: usize, files: usize) {
    for d in 0..n {
        let dir = at.join(format!("d{d}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..files {
            fs::write(dir.join(format!("f{f}")), b"x").unwrap();
        }
    }
}

/// Build session `n` of box `at`'s build folder, as cargo leaves one behind per build.
fn session(at: &Path, n: usize) -> PathBuf {
    let s = at.join(format!(
        "tree/target/debug/incremental/app-0123456789abcdef/s-{n:08x}-0abc"
    ));
    fs::create_dir_all(&s).unwrap();
    fs::write(s.join("query.o"), vec![b'o'; 8192]).unwrap();
    s
}

const BOXES: [&str; 3] = ["app-a", "app-b", "app-c"];

/// A fleet of [`BOXES`], all of repo `app`, each with a checkout, a worktree, a build folder with
/// two old sessions, a `node_modules` and a download cache; and the repo's own cache and tools.
fn fleet(home: &Path, root: &Path) {
    let store = home.join("repos/app/store/data");
    common::register_store(&store, &["app"]);
    dirs(&home.join("repos/app/store/cache/cargo/registry"), 40, 2);
    dirs(
        &root.join(".repo-tools/app/rustup/toolchains/1.90.0"),
        40,
        2,
    );
    for name in BOXES {
        fs::create_dir_all(home.join("boxes").join(name)).unwrap();
        let at = root.join(name);
        dirs(&at.join("tree/src"), 40, 5);
        dirs(&at.join("tree/.worktrees/lane/src"), 40, 5);
        dirs(&at.join("vartmp/web/node_modules"), 40, 5);
        dirs(&at.join("home/.cargo/registry"), 40, 2);
        dirs(&at.join("tree/target/debug/build"), 40, 2);
        fs::write(at.join("tree/target/.rustc_info.json"), b"{}").unwrap();
        fs::create_dir_all(at.join("tree/target/debug/deps")).unwrap();
        for n in 0..3 {
            session(&at, n);
        }
    }
}

/// The first levels of each listed directory's path, counted, for a failure's words.
fn grouped(listed: &[PathBuf], base: &Path) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for p in listed {
        let rel = p.strip_prefix(base).unwrap_or(p);
        let key: PathBuf = rel.components().take(4).collect();
        *out.entry(key.display().to_string()).or_default() += 1;
    }
    out
}

/// A [`fleet`] pinned for this test, its disk `pct` full as the sandbox answers it, and nothing
/// remembered from another test's fleet.
fn pinned(pct: u64) -> (common::Scratch, impl Sized) {
    let dir = common::Scratch::temp("skein-listing-it");
    let (home, root) = (dir.path().join("home"), dir.path().join("fleet"));
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", &home);
    env.set("SKEIN_FLEET_ROOT", &root);
    env.set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
    env.set("SKEIN_WARDEN", "127.0.0.1:1");
    let seam = skein::place::seam::install(Box::new(move |argv| {
        let out = match argv.iter().any(|a| a.contains("/proc/meminfo")) {
            true => format!(
                "printf 'mem_total 8192\\nmem_used 1024\\ncpus 4\\ndisk_dev /dev/x\\n\
                 disk_total 100000\\ndisk_used {pct}000\\ndisk_avail 10000\\n'"
            ),
            false => return None,
        };
        Some(vec!["sh".into(), "-c".into(), out])
    }));
    use skein::fleet::Remembered;
    skein::fleet::disturbing(&[Remembered::BoxDisk, Remembered::FleetResources], || ());
    fleet(&home, &root);
    (dir, (env, seam))
}

/// **A box that builds is not listed again for each build** (SKEIN-2029): four resource ticks, a
/// build session gone before each, list fewer directories together than one box holds.
///
/// What would make it fail: the clean list walked again whenever something on it is gone, or the
/// box's disk walked again for it while nothing is asked of the box; each lists the whole box on
/// every tick. The first tick is asserted to list them all, so a watch that saw nothing cannot pass.
#[test]
fn ticks_over_a_building_box_list_less_than_the_box() {
    let _lock = common::env_lock();
    let (dir, _pins) = pinned(50);
    let (home, root) = (dir.path().join("home"), dir.path().join("fleet"));
    let mut seen = Listings::watch(&[root.clone(), home.join("repos")]);
    let all = seen.dirs.len();
    let one = seen
        .dirs
        .values()
        .filter(|d| d.starts_with(root.join("app-a")))
        .count();
    // As a launcher makes them; not among what is watched, since the tick only asks if they are there.
    for name in BOXES {
        fs::create_dir_all(skein::reports::box_reports_dir(name)).unwrap();
    }

    skein::resource_signal::write_every_box().unwrap();
    let first = seen.take();
    assert!(
        first.len() >= all,
        "the first tick listed {} of {all} directories, so the count sees nothing",
        first.len()
    );

    let mut later = Vec::new();
    for n in 0..4 {
        let sessions = root.join("app-a/tree/target/debug/incremental/app-0123456789abcdef");
        fs::remove_dir_all(sessions.join(format!("s-{n:08x}-0abc"))).unwrap();
        session(&root.join("app-a"), n + 3);
        seen.take();
        skein::resource_signal::write_every_box().unwrap();
        later.extend(seen.take());
    }
    eprintln!(
        "listing-cost: {all} directories, {one} in the box that builds; the first tick listed {}, \
         the next four {}",
        first.len(),
        later.len()
    );
    assert!(
        later.len() < one,
        "four ticks over one building box listed {} directories, and the box holds {one}: {:#?}",
        later.len(),
        grouped(&later, dir.path())
    );
}

/// **A fleet whose disk is past its line is swept once, not at every health report**
/// (SKEIN-2029): the first report lists the build folders, and nine more list nearly nothing. An
/// orphaned build is still named by all of them, with when it was found, until it is gone or
/// written to: its offer is an `rm -rf`.
///
/// What would make it fail: `health::disk` asking the sweeps at each report; the remembered
/// answer offered after its folder went, or after another build used it.
#[test]
fn a_full_disk_is_swept_once_for_many_health_reports() {
    let _lock = common::env_lock();
    let (dir, _pins) = pinned(90);
    let (home, root) = (dir.path().join("home"), dir.path().join("fleet"));
    let orphan = |name: &str| {
        let build = root.join("app-b/vartmp").join(name);
        fs::create_dir_all(build.join("debug/deps")).unwrap();
        fs::write(build.join(".rustc_info.json"), b"{}").unwrap();
        let from = root.join("app-b/gone/src/lib.rs");
        fs::write(
            build.join("debug/deps/app.d"),
            format!("app: {}\n", from.display()),
        )
        .unwrap();
        build
    };
    let (removed, reused) = (orphan("build-one"), orphan("build-two"));
    let named = |fix: &str| [&removed, &reused].map(|b| fix.contains(&b.display().to_string()));
    // The boxes' own five-minute walk, so that what is counted is the reports'.
    skein::fleet::fleet_disk_usage();
    let mut seen = Listings::watch(&[root.clone(), home.join("repos")]);

    let fix = skein::health::health_report()["disk"].fix.clone();
    let first = seen.take();
    assert_eq!(named(&fix), [true, true], "{fix}");
    assert!(
        fix.contains("skein looked for the folders below at "),
        "{fix}"
    );
    assert!(
        first.len() > seen.dirs.len() / 4,
        "the first report listed {} directories, so it swept nothing",
        first.len()
    );

    let mut later = Vec::new();
    for _ in 0..9 {
        let fix = skein::health::health_report()["disk"].fix.clone();
        assert_eq!(named(&fix), [true, true], "{fix}");
        later.extend(seen.take());
    }
    eprintln!(
        "listing-cost: {} directories; past the line the first report listed {}, the next nine {}",
        seen.dirs.len(),
        first.len(),
        later.len()
    );
    assert!(
        later.len() < first.len(),
        "nine more health reports listed {} directories, the sweep {}: {:#?}",
        later.len(),
        first.len(),
        grouped(&later, dir.path())
    );

    fs::remove_dir_all(&removed).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(reused.join("debug/deps/other.d"), b"other: src\n").unwrap();
    let fix = skein::health::health_report()["disk"].fix.clone();
    assert_eq!(named(&fix), [false, false], "{fix}");
}

/// **An idle fleet's inboxes and outboxes are read once, not at every pass** (SKEIN-2029): a box
/// with thirty questions answered and two hundred messages has its files read by the first passes,
/// and ten more of each open none. An answer lost from the inbox is back at the next pass, and a new
/// envelope is copied at the next pass.
///
/// What would make it fail: `inbox::keep` or `outbox::copy_box` reading whatever it has read before;
/// `mailbox::write_answer` reading the inbox again for each answer (the bound on one working pass);
/// or either not seeing that a file came or went.
#[test]
fn quiet_inboxes_and_outboxes_are_not_read_again() {
    let _lock = common::env_lock();
    let (dir, _pins) = pinned(50);
    let (home, root) = (dir.path().join("home"), dir.path().join("fleet"));
    let (outbox, inbox) = (
        root.join(".skein/outbox/app-a"),
        home.join("boxes/app-a/inbox"),
    );
    fs::create_dir_all(&outbox).unwrap();
    fs::create_dir_all(&inbox).unwrap();
    let ask = |n: usize| {
        let id = format!("q-{n:08x}");
        let body = serde_json::json!({"schema": 1, "id": id, "kind": "question",
            "at": "2026-12-01T10:00:00Z",
            "body": {"question": format!("keep table {n}?"), "options": ["Keep it", "Drop it"]}});
        fs::write(outbox.join(format!("{id}.json")), body.to_string()).unwrap();
        id
    };
    let answers = |id: &str| {
        let here = fs::read_dir(&inbox).unwrap().flatten();
        here.map(|e| e.path())
            .filter(|p| p.to_string_lossy().contains(&format!(".{id}.")))
            .collect::<Vec<_>>()
    };
    let ids: Vec<String> = (0..30).map(ask).collect();
    for n in 0..200 {
        let said = serde_json::json!({"from": "skein", "to": "app-a", "kind": "note",
            "body": format!("note {n}"), "ts": "2026-12-01T10:00:00Z"});
        fs::write(inbox.join(format!("{n:04}-skein.json")), said.to_string()).unwrap();
    }
    assert_eq!(skein::inbox::read_outboxes(), Vec::<String>::new());
    for id in &ids {
        assert_eq!(
            answers(id).len(),
            1,
            "question {id} was not answered received"
        );
    }
    // Past the two seconds in which a second write could leave the same times.
    let settle = || std::thread::sleep(std::time::Duration::from_secs(4));
    settle();
    let mut seen = Listings::watch(&[root.join(".skein"), home.clone()]);
    let pass = || {
        assert_eq!(skein::inbox::read_outboxes(), Vec::<String>::new());
        skein::inbox::keep_every_box().unwrap()
    };

    assert_eq!(pass(), 0);
    let (_, first) = seen.drain();
    let files = 200 + 3 * ids.len();
    assert!(
        first >= 200,
        "the first pass opened {first} files, so the count sees nothing"
    );
    assert!(
        first < 4 * files,
        "one pass opened {first} files over {files}: the inbox is read again for each answer"
    );
    for _ in 0..10 {
        assert_eq!(pass(), 0);
    }
    let (listed, later) = seen.drain();
    eprintln!(
        "listing-cost: {files} messages, envelopes and copies; the first pass opened {first} files, \
         the next ten {later}, listing {} directories",
        listed.len()
    );
    // Each pass opens a lock or two and the settings; it reads none of the files above.
    assert!(
        later < files,
        "ten passes with nothing new opened {later} files over {files}: {:#?}",
        grouped(&listed, dir.path())
    );

    let lost = answers(&ids[7]).pop().unwrap();
    fs::remove_file(&lost).unwrap();
    assert_eq!(pass(), 1, "a lost answer is not back at the next pass");
    assert!(lost.exists());
    settle();
    pass();
    let new = ask(99);
    pass();
    assert_eq!(answers(&new).len(), 1, "a new question was not copied");
}
