//! What skein's own acts ask of the fleet sandbox, each command by a few words only it holds: the
//! sets a test gives `place::seam::expecting` when it reaches an act on the way to something else
//! (SKEIN-2081).
//!
//! **A command an act gains is added here, or every test of that act fails with it printed.** That
//! is what these are for: whoever adds one to a start, a restart or a delete is shown each test that
//! answers for it, and decides there whether doing nothing is still a fair answer.
//!
//! Shared by the library's tests and `tests/common/mod.rs`, which cannot see each other.

/// The launcher and the files beside it, installed.
pub const INSTALL: &[&str] = &["mkdir -p … && cat > … && chmod 755 "];

/// The sandbox brought into line with this build, before any box starts: its packages, the fleet's
/// folder, the cockpit's port, the fleet's login, Docker's configuration and the tools its boxes share. [`INSTALL`] follows it.
pub const FLEET: &[&str] = &[
    "SKEIN_APPROVED_APT=",
    " ] && exit 0; mkdir -p ",
    "cat \"$HOME\"/",
    "native.cgroupdriver=",
    "review-github.token",
    "echo \"up $pid\"",
    "skein_door_reload '",
    "skein_door_start '",
    "'npm' 'install' '--global' ",
];

/// A box started, once the sandbox is ready for it. Doing nothing answers the check that the sandbox
/// sees the repo's store with no, which ends the start there: a test of what comes after says `ok`.
pub const START: &[&str] = &[
    "tree=0; sess=0",
    "test -d … && echo ok",
    "git config remote.origin.fetch ",
    "printf %s \"$HOME\"",
    " --launch ",
    "SKEIN_BELONGS",
    "SKEIN_PROVISION=1",
];

/// A box's session ended, and its containers stopped.
pub const STOP: &[&str] = &[" ps -q --filter "];

/// A box deleted: its login saved if it is the last that works, ended as a stop ends it, its
/// containers removed and its files too.
pub const DELETE: &[&str] = &["SKEIN_LOGIN_ROOT=", "SKEIN_LEFT"];

/// A box's agent ended and opened again on its conversation.
pub const REOPEN: &[&str] = &[
    "kill-session -t skein-agent",
    "new-session -d -s skein-agent",
];

/// The sandbox's memory, processors and disk, read.
pub const READINGS: &[&str] = &["/proc/meminfo"];

/// What a box's checkout holds that no remote has, asked of git inside the box.
pub const UNPUSHED: &[&str] = &["git rev-list --count --branches --not --remotes"];

/// A box given its own tracker token, and its client set up again to use it.
pub const WIRE: &[&str] = &["cat > \"$HOME/.config/sync/env\"", "sync-install.sh"];
