//! A bwrap with no overlay falls back to a read-only `~/.local` (SKEIN-963, SKEIN-1216).
//!
//! What one box's home can do to another's is read from started boxes, in
//! `tests/fleet_launch/homes.rs`. This one runs the start of the mount list on its own, because
//! what it needs is a bwrap that cannot overlay, on a machine whose bwrap can: `skein box-start`
//! asks bwrap itself (`skein::fleet::binds::overlay_probe`), so a started box cannot be told no.
//! Here `own_binds` is handed a probe that answers no.

use super::*;

// --- The home binds: what one box can decide about another box's PATH (SKEIN-963, SKEIN-968) -----

/// The start of a box's mount list, as `skein box-start --bwrap` builds it
/// (`skein::fleet::binds::own_binds`, SKEIN-1518 slice 9 step 4): the home and the `~/.local`
/// overlay, the state, the npm prefix, the project history and `/var/tmp`. The production function,
/// not a copy, so a change to it is a change to what these tests run: the whole point of this file
/// is that skein's own idea of its argv is not the authority on what those mounts mean.
///
/// **And nothing after it binds either path again.** The launcher goes on adding to the list for
/// another eight hundred lines, and bwrap applies mounts in order, so a later `binds+=` naming the
/// npm prefix or `$HOME/.local` would win over this one while every assertion built on it went on
/// passing. Caught, not assumed: this was written because a rehearsal that added
/// `binds+=(--bind /usr/local/share/npm-global …)` to the launcher left all three of these tests
/// green. So the harness refuses rather than testing a mount list a box does not get.
fn own_binds(
    own: &skein::fleet::binds::Own,
    can_overlay: &dyn Fn(&str) -> bool,
) -> (Vec<String>, String) {
    let src = fs::read_to_string(script("box-session.sh")).unwrap();
    for path in [skein::fleet::binds::NPM_PREFIX, "$HOME/.local"] {
        let later: Vec<&str> = src
            .lines()
            .filter(|l| l.contains("binds+=(") && l.contains(path))
            .map(str::trim)
            .collect();
        assert!(
            later.is_empty(),
            "box-session.sh binds {path} into a box after the start of the list built in Rust, so \
             what this runs is not the mount list a box gets: bwrap applies these in order and a \
             later bind wins. Found: {later:?}"
        );
    }
    let mut said = String::new();
    let words = skein::fleet::binds::own_binds(own, can_overlay, &mut |line| {
        said.push_str(line);
        said.push('\n');
    })
    .unwrap_or_else(|why| panic!("the box did not start: {why}"));
    (words, said)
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
    /// `box`'s own private home exactly as `skein box-start` binds it, the overlay probe answering
    /// `can_overlay`, and return what the probe printed. `rewrite` is applied to the start of the
    /// mount list before it runs.
    fn start_probed(
        &self,
        box_name: &str,
        probe: &str,
        rewrite: &dyn Fn(Vec<String>) -> Vec<String>,
        can_overlay: &dyn Fn(&str) -> bool,
    ) -> String {
        let box_home = self.dir.join(box_name);
        fs::create_dir_all(box_home.join(".local/state")).unwrap();
        let state = self.dir.join(format!("{box_name}-state"));
        let (home, root, state_s) = (
            self.shared.to_string_lossy().into_owned(),
            self.dir.to_string_lossy().into_owned(),
            state.to_string_lossy().into_owned(),
        );
        // The descriptors are the runner's own, opened before bwrap, as `skein box-start` holds
        // them; the root is under `/var/tmp`, so the box keeps the sandbox's.
        let own = skein::fleet::binds::Own {
            box_name,
            home: &home,
            root: &root,
            state: &state_s,
            home_fd: 7,
            state_fd: 8,
            vartmp_fd: None,
        };
        let (words, said) = own_binds(&own, can_overlay);
        let words: Vec<String> = rewrite(words)
            .iter()
            .map(|w| skein::util::sh_quote(w))
            .collect();
        let runner = format!(
            "set -uo pipefail\n\
             export HOME={home}\n\
             exec 7<{boxhome} 8<{boxstate}\n\
             exec bwrap --dev-bind / / {words} -- /bin/sh -c {probe} skein-probe\n",
            home = skein::util::sh_quote(&home),
            boxhome = skein::util::sh_quote(box_home.to_string_lossy().as_ref()),
            boxstate =
                skein::util::sh_quote(box_home.join(".local/state").to_string_lossy().as_ref()),
            words = words.join(" "),
            probe = skein::util::sh_quote(probe),
        );
        let out = box_runner("bash")
            .arg("-c")
            .arg(&runner)
            .output()
            .expect("bash");
        let stderr = format!("{said}{}", String::from_utf8_lossy(&out.stderr));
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
/// The fallback is forced by giving `own_binds` a probe that answers no, which is the one input
/// the sandbox decides. Ignore the probe and the real overlay runs, and it is the READ-ONLY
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

    let probe = format!(
        "printf 'ran %s\\n' \"$(\"$HOME/.local/bin/{SHARED_BIN}\" 2>/dev/null || echo none)\"\n\
         printf 'wrote %s\\n' \"$(echo x > \"$HOME/.local/bin/{SHARED_BIN}\" 2>/dev/null \
           && echo yes || echo no)\"\n\
         printf 'state %s\\n' \"$(echo mine > \"$HOME/.local/state/skein-test-stamp\" 2>/dev/null \
           && echo wrote || echo no)\"\n"
    );
    let seen = f.start_probed("box-a", &probe, &|w| w, &|_| false);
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
