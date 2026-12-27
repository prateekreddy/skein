//! What skein knows about a box, one noun at a time: where each fact lives, its file format, and
//! the one answer people are shown. Paths are passed in, so nothing here reads the environment.
//!
//! [`access`] is the first noun, a box's git write access; [`disk`] the second, a box's disk
//! allowance and its ask for more; [`login`] another, which sign-in screen a box's Claude Code
//! will open on, from the files in its home; [`notice`] the boxes being restarted onto
//! this build and the notice each has; [`release`] the build of skein itself that serves,
//! and what happened to the one before it; [`versions`] the entry each component's new boxes
//! start on; [`box_status`] the one word a board row shows for a box, derived from what is
//! observed about it. [`places`], [`starts`] and [`declared`] own the paths, file formats and
//! write discipline of a box's placement record, its start records and what skein decided about
//! it; [`boxes`] the paths of each box's own state directory; [`runs`] the paths of what a repo
//! keeps of its boxes' runs.

pub mod access;
pub mod belongs;
pub mod box_status;
pub mod boxes;
pub mod connections;
pub mod declared;
pub mod disk;
pub mod github_names;
pub mod home;
pub mod identities;
pub mod launch;
pub mod locks;
pub mod login;
pub mod notice;
pub mod places;
pub mod release;
pub mod repos;
pub mod runs;
pub mod server_start;
pub mod settings;
pub mod starts;
pub mod versions;
