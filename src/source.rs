//! Source — how a subject is reached (architecture §2.3).
//!
//! A Source is a way of observing and acting on something. Four of them, and the point of naming
//! them is a law that can be checked: **no code reaches anything except through a Source.**
//!
//! **Why this is a primitive at all**, because the first attempt got it wrong twice over. An earlier
//! draft promoted `enter` to the primitive — and the cheapest, most-used signal in the whole system
//! reaches a box **by socket, without nsenter**, so "nothing reaches a box except through `enter`"
//! was false on day one. The same draft left `github` outside the primitive set entirely, which is a
//! world-facing transport carrying credentials.
//!
//! **This is *how* a thing was reached, not which copy of it was read.** A second `Source` once
//! said which copy (the box, the store, the host's checkout); the shared word hid that they were
//! different axes, and nothing read the second one, so it is gone (SKEIN-1804). docs/decisions/a-signal-says-where-it-came-from.md §2.2 says a signal
//! carries "which Source produced it" (docs/decisions/five-nouns-replace-the-primitives.md §2.3) — that is this type, and `Answer` carries it.
//!
//! **Never privileged.** Reaching a subject is precisely the thing that must not require privilege,
//! which is why this module depends on nothing: a Source that had to ask `config` where something
//! lived, or `fleet` who owned it, would be a Source that could be denied.

use serde::Serialize;
use std::fmt;

/// The four ways anything is reached.
///
/// Serialised, so it can ride to the cockpit on an [`crate::answer::Answer`]: `enter` is a crossing
/// that spawns a process and `socket` is a write to a socket, and that difference is what someone
/// looking at a slow or stale pane is trying to establish. It is in the tooltip rather than the
/// text — the note changes what you should believe, and this changes what you should check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// A box's namespace, via `nsenter`.
    ///
    /// Two details are load-bearing and both were learned from a real box rather than from a manual
    /// page: the **user and mount namespaces must be joined together** — joining mount alone is
    /// refused — and **credentials must be preserved**, or `setgroups` fails for an unprivileged
    /// caller.
    ///
    /// A third is the reason this is an `exec` and not a library call: joining a user namespace is
    /// refused for a **multithreaded** caller, so an in-process `setns` from the threaded server is
    /// impossible. The extra process is mandatory, not a cost someone could optimise away.
    Enter,
    /// A box's tmux server, without entering it.
    ///
    /// The cheapest and most-used reach in the system, and the one that makes `enter` insufficient
    /// as the primitive. It is still a crossing: the socket is `0700` and owned by the box.
    Socket,
    /// The volume, and paths visible in the fleet.
    File,
    /// GitHub, and the warden.
    Http,
}

impl Source {
    pub const ALL: [Source; 4] = [Source::Enter, Source::Socket, Source::File, Source::Http];

    pub fn name(self) -> &'static str {
        match self {
            Source::Enter => "enter",
            Source::Socket => "socket",
            Source::File => "file",
            Source::Http => "http",
        }
    }

    /// **What one reach through this Source forks**, which is where docs/decisions/five-nouns-replace-the-primitives.md §2.3 says cost lives: *"each
    /// declares its cost and its failure modes"*.
    ///
    /// It used to be a number on the Signal, and that number had to branch on the deployment —
    /// `Signal::FleetLiveness` cost a fork on a host and nothing in the fleet. But a fork is a
    /// property of **how a subject is reached**, not of what is being observed: the same signal
    /// about the same subject reaches by `file` and `socket` in one deployment and through a
    /// process in another. So the cost was never one number, and keying an axis on the deployment
    /// would have keyed it on `in_fleet()` — the predicate being deleted.
    ///
    /// `enter` is the one that costs, and mandatorily: joining a user namespace is refused for a
    /// multithreaded caller, so an in-process `setns` from the threaded server is impossible. The
    /// extra process is the mechanism, not an inefficiency (see [`Source::Enter`]).
    ///
    /// `socket`, `file` and `http` fork nothing. A socket connect, a read, and a TCP request are
    /// all things this process does itself.
    pub fn forks(self) -> u32 {
        match self {
            Source::Enter => 1,
            Source::Socket | Source::File | Source::Http => 0,
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
