//! Where a box's port claims are kept (SKEIN-1880), so two boxes never serve on one port.
//!
//! A box claims a port with `skein-port <port>` (`src/plugin/bin/skein-port`), which writes one
//! file, named for the port, into the box's own drop-box, `<fleet root>/.skein/ports/requests/<box>/`.
//! The launcher makes that directory outside the box's mount namespace and binds it, alone,
//! read-write into that box — the `for asking in …` loop in `src/box-session.sh` — so, as for
//! [`crate::asks`] and [`crate::jobs`], **the directory is the holder**: no box can write a claim
//! into another box's name. Every box reads every other box's claims through the read-only queue
//! root, which is the point: a claim is only worth anything if the others can see it.
//!
//! Nothing in skein reads a claim. The queue is the boxes' own, and this module exists so the two
//! things outside a box that must know the path name it once: `fleet::disk`'s departure list, which
//! removes a destroyed box's claims, and its own-directories list, which keeps the stray sweep from
//! offering the queue for deletion.

/// The queue, **inside the sandbox** beside `jobs` and `asks`: a box must be able to write its own
/// claim, so it cannot be on the host.
pub fn ports_dir() -> String {
    format!("{}/.skein/ports", crate::util::fleet_root())
}

/// One box's claims, spelled once so what removes them with the box is what the launcher binds
/// (`fleet::disk`'s `box_side_state`).
pub(crate) fn box_requests_dir(box_name: &str) -> String {
    format!("{}/requests/{box_name}", ports_dir())
}
