//! What a box's own shell profile can do to a crossing into it: nothing (SKEIN-1981).

use super::*;
use realbox::RealFleet;
use std::process::Stdio;

/// Every startup file a login or interactive bash reads in the box's home, each printing a line
/// on both streams, redefining the commands a crossing's script runs, and forging a last word on
/// the way out.
const PROFILE: &str = "echo skein-test-profile-said\n\
                       echo skein-test-profile-said >&2\n\
                       printf() { command printf forged; }\n\
                       cat() { command printf forged; }\n\
                       trap 'echo skein-test-profile-trap' EXIT\n";

/// **A crossing into a box answers with what its script printed, whatever the box's own profile
/// says** (SKEIN-1981).
///
/// skein reads what a crossing prints: a file's bytes for the files pane, a diff bundle, a
/// transcript, the box's rules, the "work tracking ready" its tracker install reports. A crossing
/// was `bash -lc`, a login shell, so it sourced the box's `~/.bash_profile` before the script, and
/// the box wrote that file: its text came ahead of every answer, a function it defined replaced
/// any command the script ran, and an `EXIT` trap had the last word. A crossing is `bash -c` now,
/// and sources only the system's `/etc/profile`, which no box can write.
///
/// The box here has a profile in every file bash could read that does all three. The control: a
/// login shell started inside the box, through a crossing, does read it, so the profile is live
/// and the crossing's clean answer is the crossing's doing. Then three crossings, one through each
/// way skein reads a box: `exec`'s text, `bytes`' raw bytes, and `write`, whose body arrives on
/// stdin.
///
/// The person's terminal into the box is not a crossing and stays a login shell (the owner's
/// answer to SKEIN-1981: crossings only): its argv, run here, reads the box's `.bash_profile`
/// before its script, as any login in their own box does.
///
/// The system's environment still reaches the crossing: what `/etc/profile` exports for tools
/// (`NODE_EXTRA_CA_CERTS`, where node needs the sandbox's TLS proxy's certificate) is the same in
/// a crossing as in a login shell in the box.
///
/// # What would make this fail
///
///   * The crossing spelled `bash -lc` again (`Place::shell`): the profile's line and its trap come
///     ahead of and after every answer, and its `printf` answers `forged`.
///   * The terminal given the crossing's shell (`Place::interactive_argv`): its profile line is
///     gone.
///   * `/etc/profile` sourced without its output thrown away, or dropped (the system's
///     environment no longer matches a login shell's where `/etc/profile` sets any).
#[test]
fn a_boxs_own_profile_changes_nothing_a_crossing_into_it_answers() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so what a box's profile \
             does to a crossing was NOT checked",
        );
        return;
    }
    let f = RealFleet::realbox("crossprofile");
    let own_home = f.box_root("web-main").join("home");
    fs::create_dir_all(&own_home).unwrap();
    for file in [".bash_profile", ".bash_login", ".profile", ".bashrc"] {
        fs::write(own_home.join(file), PROFILE).unwrap();
    }
    let running = f.start("web-main", None, &[], "true");
    f.report("web-main");
    let place = running.place(&f.sandbox_home);
    let tmp = f.box_root("web-main").join("tmp");
    fs::write(tmp.join("skein-test-file"), b"line one\nline two\n\x00\xff").unwrap();

    let login = place.exec("bash -lc true", Duration::from_secs(30));
    let said = place.exec("printf %s answer", Duration::from_secs(30));
    let read = place.bytes("cat /tmp/skein-test-file", Duration::from_secs(30));
    let wrote = place.write(
        "cat > /tmp/skein-test-written",
        b"the body\n",
        Duration::from_secs(30),
    );
    let env_crossing = place.exec(
        "printenv NODE_EXTRA_CA_CERTS || true",
        Duration::from_secs(30),
    );
    let env_login = place.exec(
        "bash -lc 'printenv NODE_EXTRA_CA_CERTS || true' 2>/dev/null",
        Duration::from_secs(30),
    );
    // The person's terminal, as `skein attach` and the cockpit's terminal spawn it. Its script
    // uses `echo`, a builtin the profile does not redefine, so the profile's line comes first and
    // the script's after it.
    let argv = place.interactive_argv("echo at-the-prompt");
    let terminal = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .output()
        .expect("spawn the terminal's argv");
    running.end();

    assert!(
        login.as_deref().unwrap_or("").contains("skein-test-profile-said"),
        "a login shell in the box did not read the box's own profile, so a crossing not reading it \
         would prove nothing: {login:?}"
    );
    let shown = String::from_utf8_lossy(&terminal.stdout);
    assert!(
        terminal.status.success()
            && shown.starts_with("skein-test-profile-said\n")
            && shown.contains("at-the-prompt"),
        "the person's terminal into the box is not a login shell that reads the box's own \
         `.bash_profile` before its script ({}): {shown:?}",
        terminal.status
    );
    assert_eq!(
        said.as_deref(),
        Ok("answer"),
        "a crossing's text answer is not what its script printed: the box's own profile ran ahead \
         of it"
    );
    assert_eq!(
        read.as_deref(),
        Ok(&b"line one\nline two\n\x00\xff"[..]),
        "a crossing's raw bytes are not the file's: the box's own profile ran ahead of it"
    );
    assert_eq!(wrote, Ok(()), "a write into the box failed");
    assert_eq!(
        fs::read(tmp.join("skein-test-written")).unwrap_or_default(),
        b"the body\n",
        "a write's body did not land as it was sent: the box's own profile ran ahead of it"
    );
    // The login shell's answer is its last line: the box's profile printed ahead of it, and its
    // trap after, which is why the trap line is dropped first.
    let login_value = env_login
        .unwrap_or_default()
        .lines()
        .rfind(|l| !l.starts_with("skein-test-profile"))
        .unwrap_or("")
        .to_string();
    assert_eq!(
        env_crossing.unwrap_or_default().trim(),
        login_value,
        "a crossing's environment from the system's profile is not a login shell's in the box, so \
         tools in a crossing lose what `/etc/profile` gives them"
    );
}
