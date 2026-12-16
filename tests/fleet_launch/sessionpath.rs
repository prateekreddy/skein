//! The PATH a started box's own agent session runs on, and a crossing into that box (SKEIN-851,
//! SKEIN-1492, SKEIN-1216).

use super::*;
use realbox::{said_for, RealFleet};

const PROBE_BIN: &str = "skein-test-probe";

/// **A box's own agent session runs on the box's PATH, a crossing into that box lands on the same
/// PATH, and the launcher's block reads no profile of the box's.**
///
/// `box-session.sh` derives the session's PATH from `$HOME` and its own fixed PATH;
/// `Place::wrap` derives a crossing's from the placement record's `home`, with
/// `place::box_path`. Two producers of one value, one in a shell script installed with no skein
/// binary in reach and one in Rust, and nothing makes them agree except this. So the box is
/// started as skein starts it, its agent prints the PATH it was given, and a crossing into the
/// same box prints its own. The agent is a login shell, as skein starts every agent (`bash -lc`),
/// so a host's `/etc/profile.d` may append to its PATH (Ubuntu's snapd appends `/snap/bin`): the
/// session's PATH is asserted to BEGIN with the box's, in order, and the crossing's to be it.
///
/// The box's own copy of `skein-test-probe` in `~/.local/bin` is what the session runs, by name,
/// and it says so: `command -v` alone answers about a directory entry.
///
/// The launcher's own block must not be a login shell (SKEIN-1492): as `bash -lc` it sourced
/// `~/.bash_profile` out of the box's own home first, a file the box writes, on the stdout skein
/// reads the anchor from. The box's home here holds a `.bash_profile` that prints a line and notes
/// that it ran. The agent's login shell runs it (the control: the note is there), and the launch's
/// stdout does not carry its line.
///
/// # What would make this fail
///
///   * Deleting `export PATH="$box_path"` from the session block: the session runs on the
///     launcher's fixed PATH, which does not begin with the box's.
///   * Spelling the block `bash -lc` again: the profile's line is on the launch's stdout.
///   * Reordering or dropping a directory in `box_path`, or in `place::box_path`: the session's
///     PATH does not begin with the crossing's.
#[test]
fn a_box_session_and_a_crossing_into_it_agree_on_the_boxs_path() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so the PATH a started \
             box's session and a crossing into it run on was NOT checked",
        );
        return;
    }
    let f = RealFleet::realbox("sessionpath");
    crate::common::write_executable(
        f.sandbox_home.join(".local/bin").join(PROBE_BIN),
        "#!/bin/sh\nprintf %s box\n",
    );
    let own_home = f.box_root("web-main").join("home");
    fs::create_dir_all(&own_home).unwrap();
    fs::write(
        own_home.join(".bash_profile"),
        "echo skein-test-profile-said\necho ran >> /tmp/profile-ran\n",
    )
    .unwrap();
    let probe = format!(
        "printf 'path %s\\n' \"$PATH\"\n\
         printf 'ran %s\\n' \"$({PROBE_BIN} 2>/dev/null || echo none)\"\n"
    );
    let running = f.start("web-main", None, &[], &probe);
    let said = f.report("web-main");
    let launched = running.launched().to_string();
    let crossed = running
        .place(&f.sandbox_home)
        .exec("printf %s \"$PATH\"", Duration::from_secs(30));
    running.end();
    let expected = skein::place::box_path(&f.sandbox_home.display().to_string());

    assert!(
        f.box_root("web-main").join("tmp/profile-ran").exists(),
        "the agent's login shell did not run the box's own `.bash_profile`, so the launcher's not \
         running it below would prove nothing:\n{said}"
    );
    assert!(
        !launched.contains("skein-test-profile-said"),
        "the launcher's block sourced the box's own `.bash_profile`, on the stdout skein reads the \
         box's anchor from (SKEIN-1492):\n{launched}"
    );
    assert_eq!(
        said_for(&said, "ran"),
        "box",
        "a box's own agent session did not run the box's own `{PROBE_BIN}`:\n{said}"
    );
    let session = said_for(&said, "path");
    assert!(
        session == expected || session.starts_with(&format!("{expected}:")),
        "a started box's agent session does not run on the box's PATH as `place::box_path` \
         builds it, {expected}:\n{said}"
    );
    // The last line: a crossing is a login shell in the box too, so the box's own profile has
    // already printed its line ahead of the probe's.
    let crossed = crossed.expect("cross into the started box");
    assert_eq!(
        crossed.lines().last().unwrap_or(""),
        expected,
        "box-session.sh starts a box's session on one PATH and a crossing into that same box lands \
         on another, so which agent a box runs depends on how it was reached"
    );
}
