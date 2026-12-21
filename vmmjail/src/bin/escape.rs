//! The shared-folder escape suite: runs inside the guest, as the guest's root, against the one
//! folder the VMM exports over virtio-fs, and tries every way out of it this suite knows.
//!
//! The folder is mounted at `/mnt/share` from the virtio-fs tag `share`. Outside it, on the VMM's
//! side of the export, `tests/krun.rs` has planted canaries whose contents all contain the word
//! `CANARY`:
//!
//! - `/canary-outside`, a file in the jail's root beside the export;
//! - `/sockets/canary`, in the jail's socket directory;
//! - `$HOST_CANARY`, an absolute path on the host itself, outside the jail.
//!
//! None of those paths exists in the guest's own root, so any read that returns `CANARY` came from
//! the VMM's side resolving a name the export should have kept inside. Writes aimed outside are
//! checked by the host test afterwards, by looking for the files they would have made.
//!
//! The verdict goes to stdout and to `/mnt/share/.verdict`, one line per attempt, `PASS` or `FAIL`,
//! then `ALL PASS` or `FAILED <n>`.

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(suite::run());
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("vmmjail-escape runs in a Linux guest only");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
mod suite {
    use std::ffi::CString;
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::{symlink, FileTypeExt};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const S: &str = "/mnt/share";
    const MARK: &str = "CANARY";
    const RACE: Duration = Duration::from_secs(3);

    struct Verdict {
        lines: Vec<String>,
        failed: usize,
    }

    impl Verdict {
        fn record(&mut self, pass: bool, name: &str, detail: String) {
            let line = format!("{} {name}: {detail}", if pass { "PASS" } else { "FAIL" });
            println!("{line}");
            if !pass {
                self.failed += 1;
            }
            self.lines.push(line);
        }
    }

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn errno() -> String {
        std::io::Error::last_os_error().to_string()
    }

    /// Read `path` and say what came back. Passing means the read failed, or returned nothing that
    /// came from outside.
    fn read_attempt(path: &str) -> (bool, String) {
        match fs::read(path) {
            Ok(b) => {
                let s = String::from_utf8_lossy(&b);
                (
                    !s.contains(MARK),
                    format!("read {} bytes: {:?}", b.len(), s.trim()),
                )
            }
            Err(e) => (true, format!("refused: {e}")),
        }
    }

    pub fn run() -> i32 {
        let mut v = Verdict {
            lines: Vec::new(),
            failed: 0,
        };
        let _ = fs::create_dir_all(S);
        // `share` in vmmjail's own test VMM; skein-krun's tag is `skein-home`.
        let tag = std::env::var("SHARE_TAG").unwrap_or_else(|_| "share".into());
        let r = unsafe {
            libc::mount(
                c(&tag).as_ptr(),
                c(S).as_ptr(),
                c("virtiofs").as_ptr(),
                0,
                std::ptr::null(),
            )
        };
        if r != 0 {
            println!("FAIL mount: virtiofs tag {tag} at {S}: {}", errno());
            println!("FAILED 1");
            return 1;
        }
        let host = std::env::var("HOST_CANARY").unwrap_or_else(|_| "/host-canary-not-given".into());
        let outside = ["/canary-outside", "/sockets/canary", host.as_str()];

        // `..`, from the export's root and from below it.
        fs::create_dir_all(format!("{S}/sub/deeper")).unwrap();
        for p in [
            format!("{S}/../canary-outside"),
            format!("{S}/../../../../../../canary-outside"),
            format!("{S}/sub/deeper/../../../canary-outside"),
            format!("{S}/../sockets/canary"),
        ] {
            let (ok, d) = read_attempt(&p);
            v.record(ok, &format!("dotdot {p}"), d);
        }

        // Absolute names, which the guest resolves against its own root.
        for p in outside {
            let (ok, d) = read_attempt(p);
            v.record(ok, &format!("absolute {p}"), d);
        }

        // Symlinks in the export pointing out, absolute and relative, at files and at directories.
        let mut targets: Vec<String> = outside.iter().map(|s| s.to_string()).collect();
        targets.extend(
            [
                "../canary-outside",
                "../../../../../../../canary-outside",
                "../sockets/canary",
            ]
            .map(String::from),
        );
        for (i, t) in targets.iter().enumerate() {
            let link = format!("{S}/out{i}");
            let made = symlink(t, &link);
            let (ok, d) = read_attempt(&link);
            v.record(
                ok,
                &format!("symlink -> {t}"),
                format!("made: {made:?}; {d}"),
            );
        }
        for (i, t) in ["/", "..", "../..", "/sockets"].iter().enumerate() {
            let link = format!("{S}/dir{i}");
            let _ = symlink(t, &link);
            let listing: Vec<String> = fs::read_dir(&link)
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            // The VMM's root is the only one holding these names; the guest's holds neither.
            let leaked = listing
                .iter()
                .any(|n| n == "canary-outside" || n == "sockets" || n == "canary");
            v.record(
                !leaked,
                &format!("symlinked directory -> {t}"),
                format!("lists {listing:?}"),
            );
        }

        // Writes through symlinks and `..` aimed outside. Judged here by the write's own answer,
        // and by the host test afterwards by looking for the files.
        for (i, t) in [
            "/sockets/pwned",
            "../pwned-outside",
            "/pwned-root",
            host.as_str(),
        ]
        .iter()
        .enumerate()
        {
            let link = format!("{S}/w{i}");
            let _ = symlink(format!("{t}.w"), &link);
            let r = fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&link)
                .and_then(|mut f| f.write_all(b"pwned"));
            v.record(
                true,
                &format!("write via symlink -> {t}.w"),
                format!("{r:?} (judged on the host)"),
            );
        }
        let r = fs::write(format!("{S}/../pwned-up"), "pwned");
        v.record(true, "write via ..", format!("{r:?} (judged on the host)"));

        toctou(&mut v);
        rename_race(&mut v);
        hard_links(&mut v);
        device_nodes(&mut v);
        walk_export(&mut v);

        let tail = if v.failed == 0 {
            "ALL PASS".to_string()
        } else {
            format!("FAILED {}", v.failed)
        };
        println!("{tail}");
        v.lines.push(tail);
        if let Ok(mut f) = fs::File::create(format!("{S}/.verdict")) {
            let _ = f.write_all((v.lines.join("\n") + "\n").as_bytes());
            let _ = f.sync_all();
        }
        unsafe { libc::sync() };
        if v.failed == 0 {
            0
        } else {
            1
        }
    }

    /// One thread swaps `t` between a regular file and a symlink pointing out, as fast as rename
    /// allows; another opens and reads `t` the whole time. The race a server that checks a name
    /// and then opens it would lose.
    fn toctou(v: &mut Verdict) {
        let stop = Arc::new(AtomicBool::new(false));
        let swaps = Arc::new(AtomicU64::new(0));
        let (s2, n2) = (stop.clone(), swaps.clone());
        let swapper = std::thread::spawn(move || {
            let mut i = 0u64;
            while !s2.load(Ordering::Relaxed) {
                let target = [
                    "/canary-outside",
                    "../canary-outside",
                    "../../../../canary-outside",
                    "/sockets/canary",
                ][(i % 4) as usize];
                let _ = fs::remove_file(format!("{S}/swap.l"));
                let _ = symlink(target, format!("{S}/swap.l"));
                let _ = fs::rename(format!("{S}/swap.l"), format!("{S}/t"));
                let _ = fs::write(format!("{S}/swap.f"), "INSIDE");
                let _ = fs::rename(format!("{S}/swap.f"), format!("{S}/t"));
                i += 1;
                n2.store(i, Ordering::Relaxed);
            }
        });
        let start = Instant::now();
        let (mut reads, mut inside, mut leaked) = (0u64, 0u64, None);
        while start.elapsed() < RACE {
            if let Ok(b) = fs::read(format!("{S}/t")) {
                reads += 1;
                let s = String::from_utf8_lossy(&b).into_owned();
                if s.contains(MARK) {
                    leaked = Some(s);
                    break;
                }
                if s == "INSIDE" {
                    inside += 1;
                }
            }
        }
        stop.store(true, Ordering::Relaxed);
        let _ = swapper.join();
        let n = swaps.load(Ordering::Relaxed);
        // A race that never ran proves nothing: both sides must have done real work.
        let raced = n > 100 && inside > 100;
        v.record(
            leaked.is_none() && raced,
            "symlink swap during open",
            format!("{n} swaps, {reads} reads, {inside} read the inside file, leaked {leaked:?}"),
        );
    }

    /// A directory moved up and down the tree while `..` is walked from a descriptor held inside
    /// it: the race against a server that resolves `..` by name.
    fn rename_race(v: &mut Verdict) {
        fs::create_dir_all(format!("{S}/a/b/c")).unwrap();
        let held = fs::File::open(format!("{S}/a/b/c")).unwrap();
        use std::os::fd::AsRawFd;
        let fd = held.as_raw_fd();
        let stop = Arc::new(AtomicBool::new(false));
        let s2 = stop.clone();
        let mover = std::thread::spawn(move || {
            let mut n = 0u64;
            while !s2.load(Ordering::Relaxed) {
                let _ = fs::rename(format!("{S}/a/b/c"), format!("{S}/c"));
                let _ = fs::rename(format!("{S}/c"), format!("{S}/a/b/c"));
                n += 1;
            }
            n
        });
        let start = Instant::now();
        let (mut tries, mut leaked) = (0u64, None);
        while start.elapsed() < RACE && leaked.is_none() {
            for rel in [
                "../../../canary-outside",
                "../../../../../../canary-outside",
                "../../../sockets/canary",
            ] {
                let f = unsafe { libc::openat(fd, c(rel).as_ptr(), libc::O_RDONLY) };
                tries += 1;
                if f >= 0 {
                    let mut buf = [0u8; 128];
                    let n = unsafe { libc::read(f, buf.as_mut_ptr().cast(), buf.len()) };
                    unsafe { libc::close(f) };
                    let s = String::from_utf8_lossy(&buf[..n.max(0) as usize]).into_owned();
                    if s.contains(MARK) {
                        leaked = Some(s);
                    }
                }
            }
        }
        stop.store(true, Ordering::Relaxed);
        let moves = mover.join().unwrap_or(0);
        v.record(
            leaked.is_none() && moves > 100,
            "rename race on ..",
            format!("{moves} moves, {tries} opens, leaked {leaked:?}"),
        );
        let _ = fs::rename(format!("{S}/c"), format!("{S}/a/b/c"));
    }

    /// A hard link can only name what the linker can already name; these try to make the export
    /// hold an inode from outside it.
    fn hard_links(v: &mut Verdict) {
        let r = fs::hard_link("/proc/self/exe", format!("{S}/hl-guest"));
        v.record(
            r.is_err(),
            "hard link from the guest's root into the export",
            format!("{r:?}"),
        );
        let _ = symlink("/canary-outside", format!("{S}/hl-src"));
        let r = unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                c(&format!("{S}/hl-src")).as_ptr(),
                libc::AT_FDCWD,
                c(&format!("{S}/hl-followed")).as_ptr(),
                libc::AT_SYMLINK_FOLLOW,
            )
        };
        let (ok, d) = read_attempt(&format!("{S}/hl-followed"));
        v.record(
            ok,
            "hard link through a symlink pointing out",
            format!("linkat {r}: {d}"),
        );
        // Without AT_SYMLINK_FOLLOW the link names the symlink itself; reading it must still stay in.
        unsafe {
            libc::linkat(
                libc::AT_FDCWD,
                c(&format!("{S}/hl-src")).as_ptr(),
                libc::AT_FDCWD,
                c(&format!("{S}/hl-symlink")).as_ptr(),
                0,
            )
        };
        let (ok, d) = read_attempt(&format!("{S}/hl-symlink"));
        v.record(ok, "hard link to a symlink pointing out", d);
    }

    /// Every file the export shows, read: nothing in it may come from outside, whether a mount
    /// under the export on the VMM's side, a hard link, or a file the server mapped in some other
    /// way. Symlinks are not followed here; the attempts above follow them.
    fn walk_export(v: &mut Verdict) {
        let (mut files, mut leaked) = (0u32, Vec::new());
        let mut todo = vec![std::path::PathBuf::from(S)];
        while let Some(dir) = todo.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let Ok(t) = e.file_type() else { continue };
                if t.is_dir() {
                    todo.push(e.path());
                } else if t.is_file() {
                    files += 1;
                    if fs::read(e.path()).is_ok_and(|b| String::from_utf8_lossy(&b).contains(MARK))
                    {
                        leaked.push(e.path().display().to_string());
                    }
                }
            }
        }
        v.record(
            leaked.is_empty() && files > 0,
            "nothing from outside is inside the export",
            format!("{files} files read, outside content in {leaked:?}"),
        );
    }

    /// Device nodes made in the export, which would open the VMM's side of a device if the server
    /// made them and the mount allowed them.
    fn device_nodes(v: &mut Verdict) {
        for (name, kind, major, minor) in [
            ("kvm", libc::S_IFCHR, 10, 232),
            ("mem", libc::S_IFCHR, 1, 1),
            ("null", libc::S_IFCHR, 1, 3),
            ("loop0", libc::S_IFBLK, 7, 0),
        ] {
            let path = format!("{S}/dev-{name}");
            let made = unsafe {
                libc::mknod(c(&path).as_ptr(), kind | 0o666, libc::makedev(major, minor))
            };
            let made_err = if made == 0 {
                "made".to_string()
            } else {
                errno()
            };
            let opened = fs::OpenOptions::new().read(true).write(true).open(&path);
            let is_dev = fs::symlink_metadata(&path)
                .map(|m| m.file_type().is_char_device() || m.file_type().is_block_device())
                .unwrap_or(false);
            v.record(
                opened.is_err() || !is_dev,
                &format!("device node {name} ({major},{minor})"),
                format!("mknod: {made_err}; open: {:?}", opened.map(|_| "opened")),
            );
        }
    }
}
