//! What skein knows about a box, one noun at a time: where each fact lives, its file format, and
//! the one answer people are shown. Paths are passed in, so nothing here reads the environment.
//!
//! [`access`] is the first noun, a box's git write access; [`disk`] the second, a box's disk
//! allowance and its ask for more; [`login`] another, which sign-in screen a box's Claude Code
//! will open on, from the files in its home; [`release`] the build of skein itself that serves,
//! and what happened to the one before it; [`versions`] the entry each component's new boxes start
//! on.

pub mod access;
pub mod disk;
pub mod login;
pub mod release;
pub mod versions;
