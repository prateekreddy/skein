//! The machine port on this computer, open while the guest asks for it (SKEIN-2087,
//! `docs/designs/jobs-on-another-machine.md`, "As built: the switch and the line").
//!
//! The person turns on "Let my other machines reach this skein" in the cockpit, and skein's server
//! writes [`ASK`] beside its pairings, on the share. While that file is there this listens on
//! [`PORT`] on every address of this computer and passes each connection to the guest; when it goes,
//! the listener and every connection through it end at once. What came of it, and the addresses this
//! computer is reached at, are written to [`HOST`] for the page.
//!
//! - **Nothing is restarted.** A running passt or gvproxy cannot be told to forward another port
//!   without giving the guest or a file on the host the means to forward any. So at every start the
//!   network helper gets one forward more, from a loopback port of this computer to the guest's
//!   machine port, where nothing listens while the switch is off, and the way in from the network
//!   is opened and closed here.
//! - **The guest chooses nothing but on or off.** The port number is this file's; the request's
//!   contents are never read. A guest that asked with no person behind it would open the way to
//!   its own port, which is the most this can do.
//! - The share is the guest's to write, so its folder is opened as a move's is
//!   ([`crate::handoff::Folder`]): never through a link, and only regular files read.
//! - The bytes passed on are TLS the guest ends. Nothing here reads them.

use crate::handoff::Folder;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The machine port, here and in the guest: skein's `machine::pair::DEFAULT_PORT`.
pub const PORT: u16 = 7879;

/// Where skein keeps its pairings, in the share.
const FOLDER: [&str; 2] = ["private", "machine"];
const ASK: &str = "open-port";
const HOST: &str = "host.json";

/// How often a port that would not open is tried again, and the addresses are read again.
const AGAIN: Duration = Duration::from_secs(5);

/// Connections passed on at once; one more is dropped. skein's own doorstep holds 16 that have not
/// proved themselves, so this is a bound on this process and not on the machines paired.
const MOST: usize = 64;

pub struct LetIn {
    share: PathBuf,
    /// Where on this computer's loopback the network helper takes connections for the guest's port.
    inner: u16,
    /// Where the port is opened.
    at: (Ipv4Addr, u16),
    open: Option<Relay>,
    why: Option<String>,
    addresses: Vec<(String, Ipv4Addr)>,
    looked: Option<Instant>,
    said: Option<String>,
    /// The last thing wrong with the folder, so that it is said once.
    odd: Option<String>,
}

impl LetIn {
    /// Closed, whatever an earlier run left asked for: the server in the guest asks again once it
    /// holds the port there.
    pub fn new(share: &Path) -> Result<LetIn, String> {
        let inner = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|l| l.local_addr())
            .map_err(|e| format!("find a free loopback port: {e}"))?
            .port();
        let mut new = LetIn {
            share: share.to_path_buf(),
            inner,
            at: (Ipv4Addr::UNSPECIFIED, PORT),
            open: None,
            why: None,
            addresses: Vec::new(),
            looked: None,
            said: None,
            odd: None,
        };
        if let Some(folder) = new.folder() {
            // The guest can make one that will not go, a folder say; that must not stop its VM.
            if let Err(e) = folder.remove(ASK) {
                new.say_odd(e);
            }
        }
        new.look();
        Ok(new)
    }

    pub fn inner(&self) -> u16 {
        self.inner
    }

    fn folder(&mut self) -> Option<Folder> {
        match Folder::below(&self.share, &FOLDER) {
            Ok(folder) => folder,
            Err(e) => {
                self.say_odd(e);
                None
            }
        }
    }

    fn say_odd(&mut self, what: String) {
        if self.odd.as_ref() != Some(&what) {
            eprintln!("skein-krun: the machine port: {what}");
            self.odd = Some(what);
        }
    }

    /// Make the port what the guest asks for now. Called a few times a second; never waits for
    /// another machine.
    pub fn look(&mut self) {
        let folder = self.folder();
        let asked = match folder.as_ref().map(|f| f.read(ASK)) {
            Some(Ok(there)) => there.is_some(),
            Some(Err(e)) => {
                self.say_odd(e);
                false
            }
            None => false,
        };
        let again = self.looked.is_none_or(|at| at.elapsed() >= AGAIN);
        if !asked {
            if self.open.take().is_some() {
                eprintln!("skein-krun: port {} is closed to other machines", self.at.1);
            }
            self.why = None;
        } else if self.open.is_none() && (self.why.is_none() || again) {
            match Relay::open(self.at, self.inner) {
                Ok(relay) => {
                    eprintln!("skein-krun: port {} is open to other machines", self.at.1);
                    self.open = Some(relay);
                    self.why = None;
                }
                Err(e) => self.why = Some(refused(&e, self.at.1)),
            }
        }
        if again {
            self.looked = Some(Instant::now());
            self.addresses = addresses();
        }
        let now = self.answer();
        if let Some(folder) = folder.filter(|_| self.said.as_ref() != Some(&now)) {
            match folder.write(HOST, |mut f| {
                f.write_all(now.as_bytes()).map_err(|e| e.to_string())
            }) {
                Ok(()) => self.said = Some(now),
                Err(e) => self.say_odd(e),
            }
        }
    }

    fn answer(&self) -> String {
        let addresses: Vec<String> = self
            .addresses
            .iter()
            .map(|(name, ip)| format!("{{\"interface\":{},\"ip\":\"{ip}\"}}", json(name)))
            .collect();
        format!(
            "{{\"open\":{},\"port\":{},\"why\":{},\"addresses\":[{}]}}\n",
            self.open.is_some(),
            self.at.1,
            self.why.as_deref().map_or("null".into(), json),
            addresses.join(",")
        )
    }
}

impl Drop for LetIn {
    /// The VM has ended, and with it what this said.
    fn drop(&mut self) {
        self.open = None;
        if let Some(folder) = self.folder() {
            let _ = folder.remove(HOST);
        }
    }
}

/// Why the port could not be opened. When another program has it: whether that is `skein-warden`,
/// whose default port is this one too and which answers a caller it does not know with its name, and
/// what to do. The port is tried again by itself.
fn refused(e: &std::io::Error, port: u16) -> String {
    let said = plain(e);
    if e.kind() != std::io::ErrorKind::AddrInUse {
        return said;
    }
    if is_warden(port).unwrap_or(false) {
        format!(
            "{said}, by skein-warden. Stop it and start it again with SKEIN_WARDEN_PORT set to \
             another port, and do what its start line then says; this port opens by itself"
        )
    } else {
        format!("{said}, by another program. Once that is stopped, this port opens by itself")
    }
}

fn is_warden(port: u16) -> std::io::Result<bool> {
    let long = Duration::from_millis(500);
    let mut s = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), long)?;
    s.set_read_timeout(Some(long))?;
    s.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
    let mut said = Vec::new();
    // A warden's answer is short, and another program's may have no end.
    for _ in 0..4 {
        let mut more = [0u8; 1024];
        let n = s.read(&mut more)?;
        said.extend_from_slice(&more[..n]);
        if n == 0 || String::from_utf8_lossy(&said).contains("this warden") {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&said).contains("this warden"))
}

/// An error without Rust's `(os error N)`.
fn plain(e: &std::io::Error) -> String {
    let said = e.to_string();
    said.split(" (os error").next().unwrap_or(&said).to_string()
}

fn json(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether an interface is one another machine can be behind: not one this computer made for its
/// own containers and VMs.
fn faces_out(name: &str) -> bool {
    const INSIDE: [&str; 13] = [
        "docker", "br-", "veth", "virbr", "vnet", "incusbr", "lxcbr", "lxdbr", "podman", "cni",
        "flannel", "vmnet", "bridge",
    ];
    !INSIDE.iter().any(|own| name.starts_with(own))
}

/// This computer's IPv4 addresses that another machine may reach it at, with the interface each is
/// on, in the system's order.
fn addresses() -> Vec<(String, Ipv4Addr)> {
    let mut found = Vec::new();
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `first` is where the call puts the list it makes.
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return found;
    }
    let mut at = first;
    while !at.is_null() {
        // SAFETY: an entry of the list, which lives until it is freed below.
        let entry = unsafe { &*at };
        at = entry.ifa_next;
        let up = entry.ifa_flags & libc::IFF_UP as libc::c_uint != 0;
        if !up || entry.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: the address is not null, and its family says what it is.
        if i32::from(unsafe { (*entry.ifa_addr).sa_family }) != libc::AF_INET {
            continue;
        }
        // SAFETY: an AF_INET address is a `sockaddr_in`, read without assuming its alignment, and
        // the name is a C string.
        let (addr, name) = unsafe {
            (
                std::ptr::read_unaligned(entry.ifa_addr.cast::<libc::sockaddr_in>()),
                std::ffi::CStr::from_ptr(entry.ifa_name)
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        let ip = Ipv4Addr::from(u32::from_be(addr.sin_addr.s_addr));
        if !ip.is_loopback()
            && !ip.is_link_local()
            && !ip.is_unspecified()
            && faces_out(&name)
            && !found.iter().any(|(_, had)| *had == ip)
        {
            found.push((name, ip));
        }
    }
    // SAFETY: the list `getifaddrs` made, freed once and not used after.
    unsafe { libc::freeifaddrs(first) };
    found
}

/// The connections being passed on, each as its two ends.
type Ends = Arc<Mutex<HashMap<u64, (TcpStream, TcpStream)>>>;

/// The open port: a listener, and what goes through it. Dropping it closes both before it returns.
struct Relay {
    stop: Arc<AtomicBool>,
    ends: Ends,
    listening: Option<JoinHandle<()>>,
}

impl Relay {
    fn open(at: (Ipv4Addr, u16), inner: u16) -> std::io::Result<Relay> {
        let listener = TcpListener::bind(at)?;
        listener.set_nonblocking(true)?;
        let (stop, ends) = (Arc::new(AtomicBool::new(false)), Ends::default());
        let listening = {
            let (stop, ends) = (stop.clone(), ends.clone());
            std::thread::spawn(move || accept(&listener, inner, &stop, &ends))
        };
        Ok(Relay {
            stop,
            ends,
            listening: Some(listening),
        })
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // First the listener, so nothing is added to what is ended next.
        if let Some(l) = self.listening.take() {
            let _ = l.join();
        }
        for (theirs, ours) in self.ends.lock().unwrap_or_else(|e| e.into_inner()).values() {
            let _ = theirs.shutdown(Shutdown::Both);
            let _ = ours.shutdown(Shutdown::Both);
        }
    }
}

fn accept(listener: &TcpListener, inner: u16, stop: &AtomicBool, ends: &Ends) {
    let mut next = 0u64;
    while !stop.load(Ordering::SeqCst) {
        let mut ready = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one `pollfd`, for the length of the call.
        unsafe { libc::poll(&mut ready, 1, 100) };
        let theirs = match listener.accept() {
            Ok((theirs, _)) => theirs,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            // One that ended before it was taken, or no descriptors left: neither ends the port.
            Err(_) => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        next += 1;
        // The helper is on this computer's loopback, so this answers at once either way.
        let _ = pass_on(theirs, inner, next, ends);
    }
}

fn pass_on(theirs: TcpStream, inner: u16, id: u64, ends: &Ends) -> std::io::Result<()> {
    if ends.lock().unwrap_or_else(|e| e.into_inner()).len() >= MOST {
        return Ok(());
    }
    // An accepted socket inherits not waiting from its listener on macOS.
    theirs.set_nonblocking(false)?;
    let ours = TcpStream::connect((Ipv4Addr::LOCALHOST, inner))?;
    for s in [&theirs, &ours] {
        let _ = s.set_nodelay(true);
    }
    let (mut from_them, mut to_us) = (theirs.try_clone()?, ours.try_clone()?);
    let (mut from_us, mut to_them) = (ours.try_clone()?, theirs.try_clone()?);
    ends.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, (theirs, ours));
    // Their end of sending is passed on, so a request that closes its half still gets its answer.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut from_them, &mut to_us);
        let _ = to_us.shutdown(Shutdown::Write);
    });
    // The guest's end of sending is the end of the connection.
    let ends = ends.clone();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut from_us, &mut to_them);
        let _ = to_them.shutdown(Shutdown::Both);
        let _ = from_us.shutdown(Shutdown::Both);
        ends.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    /// A share whose pairings folder is there, and the guest's machine port: a listener that
    /// answers each line with it in capitals, standing where the network helper's forward leads.
    struct Rig {
        top: PathBuf,
        dir: PathBuf,
        let_in: LetIn,
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let top =
                std::env::temp_dir().join(format!("skein-letin-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&top);
            let dir = top.join("private/machine");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(ASK), "left by an earlier run").unwrap();
            let mut let_in = LetIn::new(&top).unwrap();
            assert!(!dir.join(ASK).exists(), "an earlier run's request stands");
            let guest = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let_in.inner = guest.local_addr().unwrap().port();
            std::thread::spawn(move || {
                for mut s in guest.incoming().flatten() {
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 256];
                        while let Ok(n @ 1..) = s.read(&mut buf) {
                            let _ = s.write_all(buf[..n].to_ascii_uppercase().as_slice());
                        }
                        let _ = s.write_all(b"end");
                    });
                }
            });
            // A free port of this computer's loopback, so nothing is opened to its network.
            let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let_in.at = (Ipv4Addr::LOCALHOST, free.local_addr().unwrap().port());
            Rig { top, dir, let_in }
        }
        fn host(&self) -> String {
            fs::read_to_string(self.dir.join(HOST)).unwrap()
        }
        fn connect(&self) -> std::io::Result<TcpStream> {
            let s = TcpStream::connect(self.let_in.at)?;
            s.set_read_timeout(Some(Duration::from_secs(5)))?;
            Ok(s)
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.top);
        }
    }

    /// **The port is open only while the request is there, and closing ends what goes through it.**
    ///
    /// What would make it fail: a listener kept from the start; the request's end not looked for;
    /// a connection left running after it (the read below would wait out its five seconds); or the
    /// client's half-close taken for the end of the connection (no `end` comes back).
    #[test]
    fn the_port_is_open_only_while_it_is_asked_for() {
        let mut r = Rig::new("open");
        r.let_in.look();
        assert!(r.connect().is_err(), "open before anybody asked");
        assert!(r.host().starts_with("{\"open\":false,"), "{}", r.host());

        fs::write(r.dir.join(ASK), "").unwrap();
        r.let_in.look();
        assert!(r.host().starts_with("{\"open\":true,"), "{}", r.host());
        let mut s = r.connect().unwrap();
        s.write_all(b"hello").unwrap();
        s.shutdown(Shutdown::Write).unwrap();
        let mut got = String::new();
        s.read_to_string(&mut got).unwrap();
        assert_eq!(got, "HELLOend");

        let mut held = r.connect().unwrap();
        held.write_all(b"x").unwrap();
        let mut one = [0u8; 1];
        held.read_exact(&mut one).unwrap();
        fs::remove_file(r.dir.join(ASK)).unwrap();
        r.let_in.look();
        assert!(r.connect().is_err(), "still open");
        let ended = held.read(&mut [0u8; 8]);
        assert!(
            !matches!(&ended, Ok(1..))
                && !matches!(&ended, Err(e) if matches!(e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
            "a connection outlived the port: {ended:?}"
        );
        assert!(r.host().starts_with("{\"open\":false,"), "{}", r.host());
    }

    /// **A port something else has is said, with what has it, and taken once it is free.** What would
    /// make it fail: the reason dropped, a warden not told from another program, or no second try.
    #[test]
    fn a_port_that_is_taken_is_said_and_tried_again() {
        let mut r = Rig::new("taken");
        let other = TcpListener::bind(r.let_in.at).unwrap();
        fs::write(r.dir.join(ASK), "").unwrap();
        r.let_in.look();
        assert!(
            r.host().contains("\"open\":false") && r.host().contains("\"why\":\"Address already"),
            "{}",
            r.host()
        );
        assert!(r.host().contains("by another program"), "{}", r.host());

        // A warden's answer to a caller it does not know (`Warden::serve`, warden/src/serve.rs).
        other.set_nonblocking(true).unwrap();
        drop(other.accept());
        other.set_nonblocking(false).unwrap();
        let warden = std::thread::spawn(move || {
            let (mut s, _) = other.accept().unwrap();
            assert!(s.read(&mut [0u8; 64]).unwrap() > 0);
            s.write_all(b"HTTP/1.1 401 Unauthorized\r\n\r\n").unwrap();
            s.write_all(b"{\"error\":\"this warden does not know who is asking\"}")
                .unwrap();
        });
        r.let_in.looked = None;
        r.let_in.look();
        assert!(r.host().contains("by skein-warden."), "{}", r.host());
        assert!(r.host().contains("SKEIN_WARDEN_PORT"), "{}", r.host());
        warden.join().unwrap();
        r.let_in.looked = None;
        r.let_in.look();
        assert!(r.host().contains("\"open\":true"), "{}", r.host());
        assert!(r.host().contains("\"why\":null"), "{}", r.host());
    }

    /// **Nothing in the share is read or written through a link**: a request that is one asks for
    /// nothing, an answer goes over one and not through it, and a folder that is one is not used.
    /// What would make it fail: any of the three opened by its path.
    #[test]
    fn a_link_in_the_share_leads_nowhere() {
        let mut r = Rig::new("link");
        let own = r.top.join("own");
        fs::write(&own, "the host's own").unwrap();
        symlink(&own, r.dir.join(ASK)).unwrap();
        fs::remove_file(r.dir.join(HOST)).unwrap();
        symlink(&own, r.dir.join(HOST)).unwrap();
        r.let_in.said = None;
        r.let_in.look();
        assert!(r.connect().is_err(), "a link was taken for a request");
        assert!(r.host().starts_with("{\"open\":false,"));
        assert_eq!(fs::read_to_string(&own).unwrap(), "the host's own");

        let real = r.top.join("elsewhere");
        fs::rename(&r.dir, &real).unwrap();
        fs::remove_file(real.join(ASK)).unwrap();
        fs::write(real.join(ASK), "").unwrap();
        symlink(&real, &r.dir).unwrap();
        r.let_in.look();
        assert!(r.connect().is_err(), "a folder that is a link was used");
    }

    /// **What the guest leaves where the request goes cannot stop its VM from starting**, and is no
    /// request. What would make it fail: `new` returning the error of removing it.
    #[test]
    fn a_folder_where_the_request_goes_is_no_request_and_stops_nothing() {
        let r = Rig::new("folder");
        fs::create_dir_all(r.dir.join(ASK).join("in it")).unwrap();
        let mut again = LetIn::new(&r.top).unwrap();
        again.at = r.let_in.at;
        again.look();
        assert!(r.connect().is_err(), "a folder was taken for a request");
    }

    /// **The addresses offered are ones another machine can be behind.** What would make it fail:
    /// this computer's own bridges let through, or loopback.
    #[test]
    fn only_addresses_that_face_out_are_offered() {
        for own in [
            "docker0",
            "br-1f2e",
            "vethab",
            "virbr0",
            "incusbr0",
            "bridge100",
        ] {
            assert!(!faces_out(own), "{own}");
        }
        for out in ["eth0", "en0", "wlan0", "tailscale0", "utun4", "enp3s0"] {
            assert!(faces_out(out), "{out}");
        }
        assert!(addresses().iter().all(|(_, ip)| !ip.is_loopback()));
        assert_eq!(json("a\"b\\c\n"), r#""a\"b\\c\u000a""#);
    }
}
