//! Where a box's claims on shared files are kept (SKEIN-1873), so two boxes editing one `~/shared`
//! file see each other.
//!
//! A box claims a file with `skein-claim <path>` (`src/plugin/bin/skein-claim`), which writes one
//! file, named for a hash of the path, into the box's own drop-box,
//! `<fleet root>/.skein/claims/requests/<box>/`. The launcher makes that directory outside the box's
//! mount namespace and binds it, alone, read-write into that box — the `for asking in …` loop in
//! `src/box-session.sh` — so, as for [`crate::ports`], **the directory is the holder**: no box can
//! write a claim into another box's name. Every box reads every other box's claims through the
//! read-only queue root, which is the point: a claim is only worth anything if the others can see it.
//!
//! A claim beside the file in `~/shared` would not do: every box of the repo can write there, so
//! any box could write, remove or rename one under any name.
//!
//! Nothing in skein reads a claim. The queue is the boxes' own, and this module exists so the two
//! things outside a box that must know the path name it once: `fleet::disk`'s departure list, which
//! removes a destroyed box's claims, and its own-directories list, which keeps the stray sweep from
//! offering the queue for deletion.

/// The queue, **inside the sandbox** beside `ports` and `jobs`: a box must be able to write its own
/// claim, so it cannot be on the host.
pub fn claims_dir() -> String {
    format!("{}/.skein/claims", crate::util::fleet_root())
}

/// One box's claims, spelled once so what removes them with the box is what the launcher binds
/// (`fleet::disk`'s `box_side_state`).
pub(crate) fn box_requests_dir(box_name: &str) -> String {
    format!("{}/requests/{box_name}", claims_dir())
}
