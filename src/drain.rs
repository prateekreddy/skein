//! What a command writes, read while it runs and for a bounded time after it has ended.
//!
//! A pipe ends when its last writer closes it, and a process the command left behind may hold it
//! open for as long as it lives. So whoever runs a command waits for the command, and then for its
//! pipes only so long.

use std::io::Read;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// How long what a command wrote may still be arriving after the command itself has exited.
///
/// Its exit closes its ends of the pipes, so in the ordinary case their end is seen within
/// microseconds and this is never waited on at all. It is for a command that leaves a grandchild
/// holding stdout, where the choice is between a wait that never ends and output that is short. Two
/// seconds buys the first without risking the second.
pub const DRAIN: Duration = Duration::from_secs(2);

/// The pipes of one command, each read on a thread of its own so that none of them fills.
pub struct Drain {
    /// Held by each reader for as long as it reads, and never sent on.
    reading: Sender<()>,
    ended: Receiver<()>,
}

impl Default for Drain {
    fn default() -> Self {
        let (reading, ended) = channel();
        Drain { reading, ended }
    }
}

impl Drain {
    /// Read `pipe` to its end, handing `each` what arrives as it arrives, and an empty piece at
    /// the end. `start` starts the thread, and its refusal is handed back.
    pub fn read<T>(
        &self,
        mut pipe: impl Read + Send + 'static,
        mut each: impl FnMut(&[u8]) + Send + 'static,
        start: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<T>,
    ) -> std::io::Result<()> {
        let reading = self.reading.clone();
        start(Box::new(move || {
            let mut some = [0u8; 8192];
            loop {
                match pipe.read(&mut some) {
                    Ok(0) => break,
                    Ok(n) => each(&some[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            each(&[]);
            // What `each` holds goes first, so that whoever hears the end finds nothing still held.
            drop(each);
            drop(reading);
        }))
        .map(drop)
    }

    /// Once the command has ended: whether every pipe has too, waiting for them while `wait` gives
    /// a time to wait. `false` is that something the command left behind still holds one open; what
    /// it writes from then on goes to `each` and nobody waits for it.
    pub fn finish(self, mut wait: impl FnMut() -> Option<Duration>) -> bool {
        drop(self.reading);
        while let Some(wait) = wait() {
            if self.ended.recv_timeout(wait) == Err(RecvTimeoutError::Disconnected) {
                return true;
            }
        }
        false
    }
}

/// Lines out of the pieces [`Drain::read`] hands on.
#[derive(Default)]
pub struct Lines(Vec<u8>);

impl Lines {
    /// Take `piece`, and hand `line` each line it ends, newline and all. The empty piece at the end
    /// of a pipe ends a last line that has no newline.
    pub fn take(&mut self, piece: &[u8], mut line: impl FnMut(&[u8])) {
        let mut from = self.0.len();
        self.0.extend_from_slice(piece);
        while let Some(at) = self.0[from..].iter().position(|b| *b == b'\n') {
            let rest = self.0.split_off(from + at + 1);
            line(&std::mem::replace(&mut self.0, rest));
            from = 0;
        }
        if piece.is_empty() && !self.0.is_empty() {
            line(&std::mem::take(&mut self.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A line is handed on whole, however its bytes arrive.** What would make it fail: a line cut
    /// where a piece ends, or a last line with no newline lost.
    #[test]
    fn a_line_is_whole_however_it_arrives() {
        let (mut lines, mut said) = (Lines::default(), Vec::new());
        for piece in ["on", "e\ntwo\nth", "ree", ""] {
            let each = |l: &[u8]| said.push(String::from_utf8_lossy(l).into_owned());
            lines.take(piece.as_bytes(), each);
        }
        assert_eq!(said, ["one\n", "two\n", "three"]);
    }
}
