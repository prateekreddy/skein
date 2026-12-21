//! The mechanism `.skein/private/` replaced leaves nothing behind in a started box (ISO-2).

use super::*;
use realbox::{said_for, RealFleet};

/// **A started box has no per-file token cover, and cannot read `.skein/private/`.**
///
/// The old cover was an empty file at `<box root>/no-fleet-token`, bound over the one credential
/// somebody remembered. A launcher that still made it would leave a file whose only meaning is a
/// mechanism that no longer exists, and the shape that made the review credential reachable: a
/// cover spelled as a file name. Its replacement is one tmpfs over one directory, one of the walls
/// skein decides (SKEIN-1518, slice 8), so a privileged box skips it exactly as it skips every
/// other wall.
///
/// So a box is started with a secret in `.skein/private/`, and from inside it the secret is not
/// there while a file the fixture wrote beside the box roots is (the control: the box can read
/// this fleet's files at all). From outside, the box root has no `no-fleet-token`.
///
/// **What would make this fail**: putting back the `: >"$root/no-fleet-token"` line, or dropping
/// the private wall.
#[test]
fn a_started_box_has_no_per_file_token_cover_and_cannot_read_skein_private() {
    let _env = env_lock();
    let _real = skein::place::seam::real_crossings();
    if !bwrap_works() || !have("tmux") {
        skip(
            "this machine cannot make a bwrap namespace, or lacks tmux, so the private wall was \
             NOT checked in a started box",
        );
        return;
    }
    let f = RealFleet::realbox("tokencover");
    let secret = f.fleet_root().join(".skein/private/skein-test-token");
    fs::create_dir_all(secret.parent().unwrap()).unwrap();
    fs::write(&secret, "secret").unwrap();
    let beside = f.root.join("skein-test-beside");
    fs::write(&beside, "beside").unwrap();
    let q = |p: &Path| skein::util::sh_quote(p.to_string_lossy().as_ref());
    let said = f.run(
        "web-main",
        None,
        &[],
        &format!(
            "printf 'secret %s\\n' \"$(cat {} 2>/dev/null || echo none)\"\n\
             printf 'beside %s\\n' \"$(cat {} 2>/dev/null || echo none)\"\n",
            q(&secret),
            q(&beside)
        ),
    );
    assert_eq!(
        said_for(&said, "beside"),
        "beside",
        "the box cannot read a file beside the box roots, so its not reading the secret below \
         would prove nothing:\n{said}"
    );
    assert_eq!(
        said_for(&said, "secret"),
        "none",
        "a started box read a secret in `.skein/private/`:\n{said}"
    );
    assert!(
        !f.box_root("web-main").join("no-fleet-token").exists(),
        "the launcher still makes the per-file token cover, so `.skein` is being protected by an \
         enumeration again"
    );
    let walls = skein::fleet::cover(&skein::fleet::CoverOf {
        name: "web-main",
        fleet_root: "/boxes",
        root: "/boxes/web-main",
        state: "/s/boxes/web-main",
        ..Default::default()
    });
    assert!(
        walls
            .iter()
            .any(|w| w.mount == skein::fleet::Mount::Tmpfs("/boxes/.skein/private".into())),
        "nothing covers `.skein/private/`, so every secret in it is readable from every box"
    );
}
