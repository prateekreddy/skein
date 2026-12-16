//! A bwrap with no overlay falls back to a read-only `~/.local` (SKEIN-963, SKEIN-1216).
//!
//! What one box's home can do to another's is read from started boxes, in
//! `tests/fleet_launch/homes.rs`. This one still lifts the launcher's home binds, because what it
//! needs is a bwrap that cannot overlay, on a machine whose bwrap can: the launcher asks bwrap
//! itself and runs whichever bwrap its own fixed PATH finds, so a started box cannot be handed one.

use super::*;

// --- The home binds: what one box can decide about another box's PATH (SKEIN-963, SKEIN-968) -----

/// The launcher's `$HOME`-relative path list the binds are built from, lifted as written. The seed
/// list is skein's own now (`fleet::boxstart::SEED_PATHS`), and no bind reads it.
///
/// `overlay_paths` — exactly one assignment at column 0,
/// and it **refuses to run** rather than returning a short list: a landmark that moved and a
/// launcher that stopped classifying a path are indistinguishable by a missing line alone.
fn path_lists_block() -> String {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let want = "overlay_paths=(";
    let found: Vec<&str> = lines
        .iter()
        .filter(|l| l.starts_with(want))
        .copied()
        .collect();
    assert_eq!(
        found.len(),
        1,
        "box-session.sh has {} assignments beginning `{want}` at column 0 and this harness \
         needs exactly one: none means the launcher no longer classifies those paths here, \
         and two would make the second silently win. Found: {found:?}",
        found.len()
    );
    found[0].to_string()
}

/// The launcher's `$HOME` bind construction, lifted out of the script it lives in.
///
/// From `binds=(--bind-fd "${home_at##*/}" "$HOME")` — the first thing in the box's mount list — down to the
/// read-only bind of the npm prefix, which is the last of the binds decided from the path lists
/// above. Everything after it needs `$state` and `$root`, which belong to other tests.
///
/// Read rather than copied, so a change to the launcher is a change to what these tests run: the
/// whole point of this file is that skein's own idea of its argv is not the authority on what
/// those mounts mean.
fn home_binds_block() -> String {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let from = lines
        .iter()
        .position(|l| *l == r#"binds=(--bind-fd "${home_at##*/}" "$HOME")"#)
        .expect("the launcher's `$HOME` bind construction moved");
    let to = lines[from..]
        .iter()
        .position(|l| l.contains("--ro-bind /usr/local/share/npm-global"))
        .map(|i| from + i)
        .expect(
            "box-session.sh no longer read-only-binds /usr/local/share/npm-global, which is the \
             npm prefix `box_path` puts second on every box's PATH (SKEIN-968)",
        );
    let block = lines[from..=to].join("\n");
    for landmark in [
        r#"for rel in "${overlay_paths[@]}"; do"#,
        "--tmp-overlay",
        r#"binds+=(--bind-fd "${state_at##*/}" "$HOME/.local/state")"#,
    ] {
        assert!(
            block.contains(landmark),
            "the lifted bind block no longer holds `{landmark}`, so this harness is running \
             something other than the thing that decides what a box shares"
        );
    }
    // **A range lift can only see what is inside the range**, and the launcher goes on adding to
    // `binds` for another eight hundred lines. A second `binds+=` naming either of these two paths,
    // anywhere after this block, would win over what is in it — bwrap applies mounts in order —
    // and every assertion built on this lift would go on passing while a box got the path back
    // read-write. Caught, not assumed: this was written because a rehearsal that added
    // `binds+=(--bind /usr/local/share/npm-global …)` one line below the block left all three of
    // these tests green.
    //
    // So the harness refuses rather than testing a mount list the launcher does not have. It is a
    // check on the LIFT, not on the subject: what the mounts mean is still decided by running them.
    for path in ["/usr/local/share/npm-global", "$HOME/.local"] {
        let outside: Vec<&str> = lines
            .iter()
            .enumerate()
            .filter(|(i, l)| (*i < from || *i > to) && l.contains("binds+=(") && l.contains(path))
            .map(|(_, l)| l.trim())
            .collect();
        assert!(
            outside.is_empty(),
            "box-session.sh binds {path} into a box from outside the block this harness lifts, so \
             what it runs is not the mount list a box gets — bwrap applies these in order and a \
             later bind wins. Move it inside the block or widen the lift. Found: {outside:?}"
        );
    }
    block
}

/// A sandbox home with a shared toolchain in it, and a box that gets its own home over it.
struct Homes {
    dir: Scratch,
    /// The SANDBOX's `$HOME` — the lower layer every box reads `~/.local` from, and the directory
    /// an install made outside any box lands in.
    shared: PathBuf,
}

/// Named `skein-test-` so it cannot collide with anything real and says what it is in a listing.
const SHARED_BIN: &str = "skein-test-shared-agent";

impl Homes {
    fn make(tag: &str) -> Homes {
        // `Scratch::boxes`, not `Scratch::temp`, for the reason `Started::make` gives: a fixture
        // under `/tmp` is unreadable from outside a box that binds its own over it.
        let dir = Scratch::boxes(tag);
        let shared = dir.join("sandbox-home");
        for p in [
            &shared.join(".local/bin"),
            &shared.join(".local/lib/skein-test-pkg"),
            &shared.join(".local/state/skein"),
            &dir.join("box-a"),
            &dir.join("box-b"),
        ] {
            fs::create_dir_all(p).unwrap();
        }
        let f = shared.join(".local/bin").join(SHARED_BIN);
        crate::common::write_executable(&f, "#!/bin/sh\nprintf %s shared\n");
        // A library rather than a binary, because "the tools are not lost" is about the whole 1.1 GB
        // under `~/.local` and not only about what is on PATH.
        fs::write(shared.join(".local/lib/skein-test-pkg/VERSION"), "1.0\n").unwrap();
        Homes { dir, shared }
    }

    /// Start one box over this sandbox home and run `probe` inside it, with `$HOME` bound to
    /// `box`'s own private home exactly as the launcher does it. `rewrite` is applied to the
    /// lifted bind block before it runs: the seam that forces the fallback, and nothing else.
    fn inside(&self, box_name: &str, probe: &str, rewrite: &dyn Fn(String) -> String) -> String {
        // `box=` because the launcher names the box in the sentence it prints when this bwrap
        // cannot make an overlay, and `set -u` is on in the lifted block exactly as it is in
        // production. A harness that left it undefined would fail every box start on that path and
        // report the subject as broken.
        let runner = format!(
            "set -uo pipefail\n\
             export HOME={home}\n\
             home={boxhome}\n\
             box={boxname}\n\
             root=\"$home\"\n\
             {helpers}\n\
             mkdir -p \"$home/.local/state\"\n\
             pin_dir home_at \"$home\"\n\
             pin_dir state_at \"$home/.local/state\"\n\
             {lists}\n\
             {block}\n\
             exec bwrap --dev-bind / / \"${{binds[@]}}\" -- /bin/sh -c {probe} skein-probe\n",
            home = skein::util::sh_quote(self.shared.to_string_lossy().as_ref()),
            boxhome = skein::util::sh_quote(self.dir.join(box_name).to_string_lossy().as_ref()),
            boxname = skein::util::sh_quote(box_name),
            helpers = launcher_helpers(),
            lists = path_lists_block(),
            block = rewrite(home_binds_block()),
            probe = skein::util::sh_quote(probe),
        );
        let out = box_runner("bash")
            .arg("-c")
            .arg(&runner)
            .output()
            .expect("bash");
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(
            out.status.success(),
            "the box did not start: {stderr}\n--- script ---\n{runner}"
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }
}

/// **A bwrap too old for an overlay leaves a box with its tools and without the hole** — it does
/// not leave the fleet unable to start (SKEIN-963).
///
/// `--overlay-src` and `--tmp-overlay` arrived in bubblewrap 0.10: the 0.9.0 that `ubuntu-24.04`
/// ships answers `bwrap: Unknown option --overlay-src`, measured on the CI runner (SKEIN-1216). An
/// unconditional overlay on a sandbox image carrying an older one is that error at every box
/// start, on a fleet whose only way in is a
/// box — which is the one failure `box-session.sh` must never have, and the reason it probes the
/// capability by running it instead of assuming it. This asserts what the fallback is worth: the
/// shared toolchain is still all there, and it is still not something a box can change.
///
/// # The change that would make this fail, named before it was written
///
/// Making the fallback a `--tmpfs` (an empty `~/.local`, so the box is stranded without its tools)
/// or a plain `--bind` (the SKEIN-963 hole back, on exactly the substrates least able to notice).
/// The two assertions below are one for each. And taking out the launcher's `mkdir` of the
/// `~/.local/state` mount point in the fallback branch: the box does not start at all, because the
/// sandbox here has no `~/.local/state` — as a fresh fleet's need not — and bwrap cannot make the
/// destination of the private state bind inside a read-only bind. That was SKEIN-1216, every box on
/// a stock `ubuntu-24.04` host failing with `Can't mkdir …/.local/state: Read-only file system`
/// right after the sentence promising a read-only `~/.local`; this test missed it for as long as
/// its fixture made that directory for it.
///
/// The forced-fallback rewrite is derived: it replaces the probe's own command with `false`. Delete
/// the probe and the substitution finds nothing, the real overlay runs, and it is the READ-ONLY
/// assertion that fires rather than a harness complaining about a shape it expected.
#[test]
fn a_bwrap_with_no_overlay_falls_back_to_read_only_rather_than_to_empty_or_to_shared() {
    if !bwrap_works() {
        skip("bwrap cannot make a user namespace here, so the no-overlay fallback is unchecked");
        return;
    }
    let f = Homes::make("skein-fallback963");
    // The sandbox as a fresh fleet has it and `fleet_launch` builds it: a `~/.local` with no
    // `state` in it, which is the case the fallback could not start (SKEIN-1216).
    fs::remove_dir_all(f.shared.join(".local/state")).unwrap();
    let no_overlay = |b: String| {
        b.replace(
            r#"if bwrap --dev-bind / / --overlay-src "$HOME/$rel" --tmp-overlay "$HOME/$rel" -- /bin/true >/dev/null 2>&1; then"#,
            "if false; then",
        )
    };
    let probe = format!(
        "printf 'ran %s\\n' \"$(\"$HOME/.local/bin/{SHARED_BIN}\" 2>/dev/null || echo none)\"\n\
         printf 'wrote %s\\n' \"$(echo x > \"$HOME/.local/bin/{SHARED_BIN}\" 2>/dev/null \
           && echo yes || echo no)\"\n\
         printf 'state %s\\n' \"$(echo mine > \"$HOME/.local/state/skein-test-stamp\" 2>/dev/null \
           && echo wrote || echo no)\"\n"
    );
    let seen = f.inside("box-a", &probe, &no_overlay);
    assert_eq!(
        answer(&seen, "ran"),
        "shared",
        "the fallback left the box without the shared toolchain, so a fleet on an older bwrap \
         comes up with no agent CLI at all — which is worse than the defect being fixed:\n{seen}"
    );
    assert_eq!(
        answer(&seen, "wrote"),
        "no",
        "the fallback is a read-WRITE bind, so on exactly the substrates that cannot have the \
         overlay, one box still decides the binary every other box runs — SKEIN-963, unfixed and \
         now invisible:\n{seen}"
    );
    assert_eq!(
        fs::read_to_string(f.shared.join(".local/bin").join(SHARED_BIN)).unwrap(),
        "#!/bin/sh\nprintf %s shared\n",
        "the sandbox's own copy changed under the fallback, so the read-only verdict above is \
         about something other than the file every box runs"
    );
    // The stamp still has to land, because the private bind is what carries it and it is applied
    // after the fallback rather than after the overlay. A fallback that also took `~/.local/state`
    // away would make sync-install.sh rewrite a box's own memory at every start.
    assert_eq!(
        answer(&seen, "state"),
        "wrote",
        "under the fallback a box cannot write `~/.local/state`, so its work-tracker stamp never \
         lands and sync-install.sh re-asserts over its CLAUDE.md and memory every start:\n{seen}"
    );
}
