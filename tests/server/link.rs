//! A network between two servers of a test, which the test can cut.

use super::*;
use std::net::Shutdown;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The network between the two machines: a port that carries every connection made to it to `to`,
/// until it is cut.
pub(super) struct Link {
    pub(super) port: String,
    up: Arc<AtomicBool>,
    to: Arc<Mutex<String>>,
    open: Arc<Mutex<Vec<TcpStream>>>,
    quiet: Arc<AtomicBool>,
}

impl Link {
    pub(super) fn to(far: &str) -> Link {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let link = Link {
            port: listener.local_addr().unwrap().to_string(),
            up: Arc::new(AtomicBool::new(true)),
            to: Arc::new(Mutex::new(far.to_string())),
            open: Arc::default(),
            quiet: Arc::default(),
        };
        let (up, to, open) = (link.up.clone(), link.to.clone(), link.open.clone());
        let quiet = link.quiet.clone();
        std::thread::spawn(move || {
            for near in listener.incoming().flatten() {
                let Ok(far) = TcpStream::connect(to.lock().unwrap().as_str()) else {
                    continue;
                };
                let mut open = open.lock().unwrap();
                // Asked under the lock `cut` closes them under, so none slips past it.
                if !up.load(Ordering::SeqCst) {
                    continue;
                }
                for (from, into, back) in [(&near, &far, false), (&far, &near, true)] {
                    let quiet = quiet.clone();
                    let (mut from, mut into) =
                        (from.try_clone().unwrap(), into.try_clone().unwrap());
                    std::thread::spawn(move || {
                        let mut buf = vec![0u8; 1 << 16];
                        while let Some(n) = from.read(&mut buf).ok().filter(|n| *n > 0) {
                            let lost = back && quiet.load(Ordering::SeqCst);
                            if !lost && into.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                        if !(back && quiet.load(Ordering::SeqCst)) {
                            let _ = into.shutdown(Shutdown::Write);
                        }
                    });
                }
                open.push(near);
                open.push(far);
            }
        });
        link
    }

    /// Every connection through it ends, and none is made until [`Link::mend`].
    pub(super) fn cut(&self) {
        let mut open = self.open.lock().unwrap();
        self.up.store(false, Ordering::SeqCst);
        for end in open.drain(..) {
            let _ = end.shutdown(Shutdown::Both);
        }
    }

    /// Nothing the far machine says arrives from now on, its hanging up included, and no
    /// connection ends: what the near one sees of a link that dies without a word.
    pub(super) fn go_quiet(&self) {
        self.quiet.store(true, Ordering::SeqCst);
    }

    pub(super) fn mend(&self) {
        self.quiet.store(false, Ordering::SeqCst);
        self.up.store(true, Ordering::SeqCst);
    }

    /// The far machine is at `far` from now on: a server started again picks another port.
    pub(super) fn leads_to(&self, far: &str) {
        *self.to.lock().unwrap() = far.to_string();
    }
}
