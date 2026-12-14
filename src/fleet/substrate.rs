//! The sandbox's substrate: its base packages and the runtimes on it, installed when missing.
//! A newer agent CLI is not installed here: it is fetched into the depot and rolled out
//! (`fleet::versions`).

use super::*;

/// The provisioning script itself, at module scope so it can be asserted on without a sandbox.
///
/// apt's output is kept, not discarded: when this step fails it is the only thing that says whether
/// the mirror was unreachable, sudo refused, or the package simply isn't there — and "missing
/// required tools: tmux" with the reason thrown away is a dead end.
/// It begins with `src/package-install.sh`, the one package install every caller runs, and only
/// decides here WHAT to install and what a failure means for a launch.
const SUBSTRATE_SCRIPT: &str = concat!(
    include_str!("../package-install.sh"),
    r#"need='';
         command -v tmux >/dev/null 2>&1 || need="$need tmux";
         command -v jq   >/dev/null 2>&1 || need="$need jq";
         # What this fleet's owner has approved, replayed. A sandbox is rebuilt from an image that
         # knows nothing about it, so without this a rebuild silently comes back missing packages
         # someone already said yes to — and every box starts asking for them again.
         #
         # Kept apart from `need` deliberately: `need` is command-checked at the end, and an
         # approved package need not be a command at all. `libnss3` installs perfectly and would
         # still read as missing, failing a launch over a package that is actually there.
         extra='';
         for p in $SKEIN_APPROVED_APT; do
           dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q 'ok installed' || extra="$extra $p";
         done;
         # The agent runtimes are substrate too. The `shell` image has neither, and an agent image
         # would only ever carry one of them — so they are installed once, into the sandbox, and
         # every box in it shares them. Measured on a real sandbox: 6s and 3s. What stays per box is
         # the state, which box-session.sh keeps private; only the binaries are shared.
         npm="$SKEIN_RUNTIME_PACKAGES";
         command -v bwrap >/dev/null 2>&1 || { echo 'skein: this sandbox image has no bwrap; boxes cannot be isolated in it' >&2; exit 1; };
         log=/tmp/skein-substrate.log;
         # Asked on the PATH a box gets, not on this script's (SKEIN-1413). This runs on
         # `FLEET_PATH`, which has no npm-global `bin`, and that is where the runtimes are: so a bare
         # `command -v claude` answered "missing" at every launch, every box start reinstalled both
         # runtimes into the prefix every box runs from, and boxes starting beside it found no
         # `claude`. `skein_runtime_at` is `runtime_lookup`, which `substrate_script` puts in front.
         want=""; for p in $npm; do
           case "$p" in
             *claude-code) [ -n "$(skein_runtime_at claude)" ] || want="$want $p" ;;
             *)            want="$want $p" ;;
           esac;
         done;
         # Approved npm packages, asked of npm itself rather than of $PATH: a global package need
         # not put a command on it, so `command -v` would reinstall it on every single launch.
         for p in $SKEIN_APPROVED_NPM; do
           npm ls -g --depth=0 "$p" >/dev/null 2>&1 || want="$want $p";
         done;
         npm="$want";
         apt_want="$need$extra";
         [ -n "$apt_want" ] || [ -n "$npm" ] || exit 0;
         : >"$log";
         [ -z "$apt_want" ] || echo 'skein-step: installing system packages' >&2;
         [ -z "$apt_want" ] || skein_apt_install "$log" $apt_want;
         # npm's failure does not fail the launch: a runtime or an approved package that did not
         # arrive is named by what later needs it, and a box that needs neither still starts.
         if [ -n "$npm" ] && command -v npm >/dev/null 2>&1; then
           echo 'skein-step: installing npm packages' >&2;
           skein_npm_install "$log" $npm || true;
         fi;
         missing=''; for t in $need; do command -v "$t" >/dev/null 2>&1 || missing="$missing $t"; done;
         [ -z "$missing" ] || {
             echo "skein: the fleet sandbox is missing required tools:$missing";
             echo "skein: apt said (tail of $log inside the sandbox):";
             tail -n 25 "$log" | sed 's/^/  | /';
             exit 1;
         } >&2"#
);

/// **Where a box would find `claude`, as shell** — what the launch's [`SUBSTRATE_SCRIPT`] asks
/// before it installs a runtime (SKEIN-1224, SKEIN-1413).
///
/// The script runs as a crossing into the sandbox itself, on the fixed `FLEET_PATH`, and a bare
/// `command -v claude` there finds the root-owned `/usr/local/bin/claude` or nothing. No box runs
/// that copy: a box's PATH leads with `$HOME/.local/bin` and the npm-global prefix
/// ([`crate::place::box_path`]). So the lookup runs on the PATH a box gets, built by the same
/// function `Place::wrap` exports to a box, with `$HOME` left for the sandbox's shell to fill in — a
/// box's home is the sandbox's own path (the box-agent check in `src/bin/skein.rs` says why). That
/// PATH ends in `FLEET_PATH`, so a plain image with nothing but a root `/usr/local` prefix still
/// finds its one copy.
///
/// `skein_runtime_at R` prints the path of the `R` a box runs, or nothing. In a subshell, so the
/// caller's PATH stays `FLEET_PATH` for everything else the script runs.
fn runtime_lookup() -> String {
    format!(
        r#"skein_box_path="{}";
skein_runtime_at() {{ ( PATH="$skein_box_path"; command -v "$1" 2>/dev/null ); }};
"#,
        crate::place::box_path("$HOME")
    )
}

/// Install the tools a box needs in order to exist at all.
///
/// Measured in a real sandbox: the `shell` image ships `bwrap` and `git` but **not `tmux`**, and a
/// box without tmux cannot start — `box-session.sh` refuses, because the session *is* the box.
///
/// skein's kit installs jq and tmux for ordinary boxes, but it cannot serve this one: its startup
/// hook returns early in non-clone mode ("already has an in-repo .claude"), and a fleet sandbox is
/// neither a clone nor a mounted repo. So it provisions its own substrate rather than bending a hook
/// written for a different shape. jq comes along because the store probes that run inside boxes need it.
///
/// bwrap is checked but never installed: without it there is no isolation to be had, and quietly
/// continuing would give every box the sandbox's own `/tmp` and `$HOME` — the exact collision this
/// design exists to prevent.
///
/// The script names its installs as it starts them (`skein-step:` lines), and they go to `step`.
pub fn ensure_substrate(sandbox: &str, step: &dyn Fn(&str)) -> Result<(), String> {
    // The packages are named by the caller, not by the script, so a harness can ask for none.
    // Without that seam the integration test — whose `sbx exec` runs on the developer's own machine
    // — npm-installs an agent runtime onto it, which is both a 50s test and software nobody asked
    // for. $SKEIN_RUNTIME_PACKAGES set to empty means "install no runtimes".
    let packages = std::env::var("SKEIN_RUNTIME_PACKAGES")
        .unwrap_or_else(|_| "@anthropic-ai/claude-code".to_string());
    // Read on the host, because the record of what was approved lives there — see
    // `substrate::manifest_path` for why keeping it in the sandbox would defeat the whole point.
    let (apt, npm) = crate::substrate::approved_packages();
    own_sandbox(sandbox)
        .exec_steps(
            &substrate_script(&packages, &apt.join(" "), &npm.join(" ")),
            Duration::from_secs(900),
            step,
        )
        .map(|_| ())
}

/// The whole of what [`ensure_substrate`] sends: the packages, the approved lists,
/// [`runtime_lookup`], then [`SUBSTRATE_SCRIPT`] — so the launch asks whether a runtime is there
/// where a box would find it (SKEIN-1413).
fn substrate_script(packages: &str, apt: &str, npm: &str) -> String {
    format!(
        "SKEIN_RUNTIME_PACKAGES={}; SKEIN_APPROVED_APT={}; SKEIN_APPROVED_NPM={}; {}{SUBSTRATE_SCRIPT}",
        sh_quote(packages.trim()),
        sh_quote(apt),
        sh_quote(npm),
        runtime_lookup(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An approved package is installed but never command-checked, and the distinction is the
    /// difference between a fleet that starts and one that does not.
    ///
    /// The provisioning script ends by proving its work: for every name it asked apt for, it checks
    /// `command -v` and fails the launch if the name is not on `$PATH`. That is exactly right for
    /// tmux and jq, which are commands. It is exactly wrong for the packages this gate exists to
    /// install — `libnss3` is the reason chromium cannot start in a box, it installs perfectly, and
    /// it puts no command anywhere. Folding approved packages into `$need` would therefore have
    /// taken down every fleet launch after the first approval, reporting a package as missing while
    /// it sat installed. So they go in `$extra`, and only `$need` is ever verified by command.
    #[test]
    fn an_approved_package_is_installed_without_being_mistaken_for_a_command() {
        let s = SUBSTRATE_SCRIPT;
        assert!(
            s.contains("skein_apt_install \"$log\" $apt_want"),
            "approved packages are never installed: {s}"
        );
        assert!(
            s.contains(r#"missing=''; for t in $need;"#),
            "the command check must iterate $need alone"
        );
        assert!(
            !s.contains("for t in $apt_want") && !s.contains("for t in $extra"),
            "a library package would be reported missing and fail the launch"
        );
        // And it must not reinstall on every launch: a fleet start that always runs apt is a fleet
        // start that always waits for the dpkg lock.
        assert!(
            s.contains("dpkg-query -W") && s.contains("npm ls -g"),
            "already-installed approved packages are re-installed on every launch: {s}"
        );
    }

    /// The approved list reaches the script as one quoted value, whatever is in it.
    #[test]
    fn the_approved_packages_cannot_break_out_of_the_assignment() {
        // `sh_quote` is what stands between the manifest — an ordinary file on the host — and a
        // root command line, so this asserts the join is quoted rather than interpolated bare.
        let quoted = sh_quote("libnss3 libatk1.0-0");
        assert!(
            quoted.starts_with('\'') && quoted.ends_with('\''),
            "{quoted}"
        );
        assert_eq!(sh_quote("a'; rm -rf /; '"), r#"'a'\''; rm -rf /; '\'''"#);
    }

    /// **Every package install skein runs is one set of bytes** (SKEIN-1198).
    ///
    /// There were five, and they had drifted: two ways of waiting out the dpkg lock, install
    /// timeouts of 120, 240 and 600 seconds, a retry in one, output kept, deleted or thrown away,
    /// and npm run as root — into a prefix no box runs from (SKEIN-968) — in all but one. So an
    /// approved package could fail on its request and succeed at the next launch, or the reverse.
    ///
    /// Three claims, each broken by a different edit:
    /// - a Rust caller that stops starting with the shared file — re-typing its own apt line —
    ///   fails the first loop;
    /// - an edit to `src/package-install.sh` not pasted into `bootstrap.sh` or the kit, or an edit
    ///   made inside one of those copies, fails the second;
    /// - a sixth copy written anywhere else under `src/` or in `bootstrap.sh` fails the third,
    ///   which is how the five came about.
    #[test]
    fn every_package_install_runs_the_same_bytes() {
        let shared = crate::substrate::PACKAGE_INSTALL_SH;
        let rust: [(&str, String); 3] = [
            (
                "the fleet's substrate at each launch",
                SUBSTRATE_SCRIPT.to_string(),
            ),
            (
                "an approved apt request",
                crate::substrate::install_script("apt", &["jq".into()]),
            ),
            (
                "an approved npm request",
                crate::substrate::install_script("npm", &["prettier".into()]),
            ),
        ];
        for (who, script) in &rust {
            assert!(
                script.starts_with(shared),
                "{who} does not run src/package-install.sh, so it installs by rules of its own"
            );
        }

        const BEGIN: &str = "# >>> package-install.sh";
        const END: &str = "# <<< package-install.sh\n";
        let bootstrap = include_str!("../../bootstrap.sh");
        for (file, text) in [
            ("bootstrap.sh", bootstrap),
            ("src/kit/skein-startup.sh", crate::kit::KIT_STARTUP_SH),
        ] {
            assert_eq!(
                text.matches(BEGIN).count(),
                1,
                "{file} must carry exactly one copy of src/package-install.sh"
            );
            let begin = text.find(BEGIN).unwrap();
            let body = begin + text[begin..].find('\n').unwrap() + 1;
            let end = text[body..]
                .find(END)
                .map(|e| body + e)
                .unwrap_or_else(|| panic!("{file} opens its copy and never closes it"));
            assert!(
                text[body..end] == *shared,
                "{file}'s copy of src/package-install.sh differs from the file. Edit \
                 src/package-install.sh and paste it between the markers, whole."
            );
        }

        // Anything else under src/ (and bootstrap.sh) that runs an install is a sixth copy.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("bootstrap.sh")];
        let mut dirs = vec![root.join("src")];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs" || x == "sh") {
                    files.push(p);
                }
            }
        }
        assert!(files.len() > 100, "the walk found {} files", files.len());
        let runs_an_install = |line: &str| {
            let l = line.trim_start();
            // A comment, or advice printed to a person, runs nothing.
            if ["#", "//", "say ", "echo "]
                .iter()
                .any(|c| l.starts_with(c))
            {
                return false;
            }
            ["sudo ", "sudo -n ", "timeout ", "_skein_bounded "]
                .iter()
                .any(|lead| {
                    l.match_indices(lead).any(|(i, _)| {
                        let after =
                            l[i + lead.len()..].trim_start_matches(|c: char| c.is_ascii_digit());
                        let after = after
                            .trim_start()
                            .trim_start_matches("sudo -n ")
                            .trim_start_matches("sudo ");
                        after.starts_with("apt-get install -y")
                            || (after.starts_with("npm install -g ")
                                && !after["npm install -g ".len()..].starts_with('<'))
                    })
                })
        };
        let mut copies = Vec::new();
        for f in &files {
            let rel = f.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            if rel == "src/package-install.sh" {
                continue;
            }
            let text = std::fs::read_to_string(f).unwrap();
            // The marked copy is checked above; everything outside it counts.
            let outside = match (text.find(BEGIN), text.find(END)) {
                (Some(b), Some(e)) => format!("{}{}", &text[..b], &text[e..]),
                _ => text,
            };
            for line in outside.lines() {
                if runs_an_install(line) {
                    copies.push(format!("{rel}: {}", line.trim()));
                }
            }
        }
        assert!(
            // Spelled in two pieces so this line is not itself a line the scan finds.
            runs_an_install(&format!(
                "  timeout 600 sudo -n apt-get {} -y -qq tmux",
                "install"
            )),
            "the scan cannot see the line it is looking for"
        );
        assert!(
            copies.is_empty(),
            "a package install outside src/package-install.sh — call skein_apt_install or \
             skein_npm_install instead:\n{}",
            copies.join("\n")
        );
    }

    /// Write `body` as an executable script at `dir/name`.
    fn stub(dir: &std::path::Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// **A launch does not reinstall a runtime a box already has** (SKEIN-1413).
    ///
    /// On 2026-10-31 a restart of skein rewrote the sandbox's claude-code at the version it already
    /// had, while boxes were starting, and the boxes found no `claude`. The cause: the launch's
    /// script runs on `FLEET_PATH`, which has no npm-global `bin`, and asked `command -v claude`
    /// there. So every launch read "missing" and reinstalled. This runs the script the launch sends,
    /// [`substrate_script`], on that PATH, with the runtimes only where a box finds them (its
    /// `~/.local/bin`, which `place::box_path` puts first), and with stubs for every tool it could
    /// install with, so nothing is installed on whoever runs it.
    ///
    /// **What makes it fail:** asking `command -v claude` on the script's own PATH again, as it
    /// did before this — the stub npm is then asked to install both runtimes.
    #[test]
    fn a_launch_does_not_reinstall_a_runtime_a_box_already_runs() {
        let dir = crate::testutil::tempdir();
        let stubs = dir.join("stubs");
        let home = dir.join("home");
        let local_bin = home.join(".local/bin");
        std::fs::create_dir_all(&stubs).unwrap();
        std::fs::create_dir_all(&local_bin).unwrap();
        let asked = dir.join("asked");
        for tool in ["npm", "sudo", "apt-get", "dpkg-query"] {
            stub(
                &stubs,
                tool,
                &format!("echo \"{tool} $*\" >>'{}'", asked.display()),
            );
        }
        for tool in ["tmux", "jq", "bwrap"] {
            stub(&stubs, tool, "exit 0");
        }
        stub(&local_bin, "claude", "echo '2.1.316 (Claude Code)'");

        let script = substrate_script("@anthropic-ai/claude-code", "", "");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(&script)
            .env_clear()
            .env(
                "PATH",
                format!("{}:{}", stubs.display(), crate::place::FLEET_PATH),
            )
            .env("HOME", &home)
            .output()
            .unwrap();
        let asked = std::fs::read_to_string(&asked).unwrap_or_default();
        assert!(
            out.status.success(),
            "the launch's script failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !asked.contains("install"),
            "the launch reinstalled a runtime every box already has, into the prefix those boxes \
             run from — so a box starting beside it finds no CLI. It asked:\n{asked}"
        );
    }

    /// **A box never sees an agent CLI half-installed** (SKEIN-1413, SKEIN-1439).
    ///
    /// `npm install -g` into the live prefix removes the package and writes it back, and a box
    /// starting in that window finds no `claude`. The stub npm here does what npm does, slowly:
    /// it removes the package and its command, waits two seconds, and writes the new one. While
    /// [`skein_npm_install`](crate::substrate::PACKAGE_INSTALL_SH) runs it, the live command is
    /// read every 10 ms, the way a box's `command -v claude` would read it.
    ///
    /// Two installs in a row: the first finds the real directory npm made and converts it, the
    /// second replaces a link. And each pair twice: once with an `mv` that refuses `--exchange`,
    /// as coreutils before 9.5 does (CI's Ubuntu 24.04 ships 9.4), and once with this machine's
    /// own. The first is the case CI run 41211205164 failed on, "missing for 1 of 201 reads", and
    /// it is forced here so a machine whose mv has `--exchange` still runs it.
    ///
    /// **What makes it fail:** installing into the live prefix again (`npm install -g "$@"` with
    /// no prefix of its own): missing for the whole two seconds. Or the first cut's fallback, a
    /// remove and then a rename of the package with the command still going through it: missing
    /// for the length of the remove, which the `rm` below holds open long enough to be read. Or
    /// the packages converted before the commands are moved: the package's path is missing
    /// between two renames while the old command still goes through it, a window the `mv` below
    /// holds open.
    #[test]
    fn a_box_never_sees_the_agent_cli_missing_while_it_is_installed() {
        for exchange in [false, true] {
            installs_never_leave_the_cli_missing(exchange);
        }
    }

    fn installs_never_leave_the_cli_missing(exchange: bool) {
        let dir = crate::testutil::tempdir();
        let stubs = dir.join("stubs");
        let live = dir.join("npm-global");
        std::fs::create_dir_all(&stubs).unwrap();
        let pkg = "lib/node_modules/@anthropic-ai/claude-code";
        let npm = format!(
            r#"case "$1 $2" in "config get") echo '{live}'; exit 0 ;; esac
prefix='{live}'
while [ $# -gt 0 ]; do case "$1" in --prefix) prefix=$2; shift ;; --globalconfig) shift ;; esac; shift; done
rm -rf "$prefix/{pkg}" "$prefix/bin/claude"
sleep 2
mkdir -p "$prefix/{pkg}/bin" "$prefix/bin"
printf '#!/bin/sh\necho %s\n' "$FAKE_VERSION" >"$prefix/{pkg}/bin/claude.exe"
chmod +x "$prefix/{pkg}/bin/claude.exe"
ln -s ../{pkg}/bin/claude.exe "$prefix/bin/claude""#,
            live = live.display()
        );
        stub(&stubs, "npm", &npm);
        // An `rm` that returns late, so a window it opens stays open long enough to be read.
        stub(
            &stubs,
            "rm",
            "PATH=/usr/bin:/bin rm \"$@\"\nrc=$?\nsleep 0.3\nexit $rc",
        );
        // An `mv` that returns late after every rename it makes, so a window between two steps
        // stays open long enough to be read, as the `rm` does for a remove. Without --exchange
        // it also refuses that option, as coreutils before 9.5 does.
        let refused = dir.join("refused");
        let refuse = if exchange {
            String::new()
        } else {
            format!(
                "for a; do [ \"$a\" = --exchange ] && {{ echo \"$*\" >>'{}'; \
                 echo \"mv: unrecognized option '--exchange'\" >&2; exit 1; }}; done\n",
                refused.display()
            )
        };
        stub(
            &stubs,
            "mv",
            &format!("{refuse}PATH=/usr/bin:/bin mv \"$@\" || exit\nsleep 0.3"),
        );
        let run = |version: &str| {
            std::process::Command::new("bash")
                .arg("-c")
                .arg(format!(
                    "{}\nskein_npm_install \"$TMPDIR/log\" @anthropic-ai/claude-code",
                    crate::substrate::PACKAGE_INSTALL_SH
                ))
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", stubs.display()))
                .env("TMPDIR", &*dir)
                .env("FAKE_VERSION", version)
                .spawn()
                .unwrap()
        };
        // What was there before: the stub's own install, straight into the live prefix, which
        // leaves the real directory npm makes.
        assert!(run_to_end(
            std::process::Command::new(stubs.join("npm"))
                .args(["install", "-g", "@anthropic-ai/claude-code"])
                .env("PATH", format!("{}:/usr/bin:/bin", stubs.display()))
                .env("FAKE_VERSION", "old")
        ));
        let command = live.join("bin/claude");
        let runs = |p: &std::path::Path| {
            std::process::Command::new(p)
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default()
        };
        assert_eq!(runs(&command), "old", "the starting install is not there");
        let mode = if exchange {
            "with this machine's mv"
        } else {
            "with an mv that has no --exchange"
        };

        for version in ["new", "newer"] {
            let mut child = run(version);
            let (mut reads, mut missing) = (0, 0);
            while child.try_wait().unwrap().is_none() {
                reads += 1;
                if !std::fs::metadata(&command).is_ok_and(|m| m.is_file()) {
                    missing += 1;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                child.wait().unwrap().success(),
                "skein_npm_install failed installing {version} {mode}: {}",
                std::fs::read_to_string(dir.join("log")).unwrap_or_default()
            );
            assert!(
                reads > 100,
                "the install of {version} was read {reads} times, too few to have seen its window"
            );
            assert_eq!(
                missing, 0,
                "a box starting during the install of {version} {mode} would have found no \
                 claude: it was missing for {missing} of {reads} reads"
            );
            assert_eq!(
                runs(&command),
                version,
                "the install did not put {version} in place"
            );
            assert_eq!(
                runs(&live.join(pkg).join("bin/claude.exe")),
                version,
                "the package's own path does not lead to {version}, so `npm ls -g` and anything \
                 written through it see another version, or none"
            );
            let lib: Vec<_> = std::fs::read_dir(live.join("lib"))
                .unwrap()
                .chain(std::fs::read_dir(live.join("lib/node_modules/@anthropic-ai")).unwrap())
                .chain(std::fs::read_dir(live.join("bin")).unwrap())
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            let prefixes = lib.iter().filter(|n| n.starts_with(".skein-v.")).count();
            assert_eq!(
                prefixes, 1,
                "after installing {version}, an old version's prefix is still there: {lib:?}"
            );
            assert!(
                !lib.iter().any(|n| n.contains(".skein-new")),
                "a link made to be renamed was left behind: {lib:?}"
            );
        }
        if !exchange {
            let refusals = std::fs::read_to_string(&refused).unwrap_or_default();
            assert_eq!(
                refusals.lines().count(),
                1,
                "the conversion of npm's own directory should have asked for --exchange once and \
                 been refused, so the fallback ran; it asked: {refusals:?}"
            );
        }
    }

    fn run_to_end(cmd: &mut std::process::Command) -> bool {
        cmd.status().is_ok_and(|s| s.success())
    }
}
