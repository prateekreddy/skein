//! The sandbox's substrate: its base packages, installed when missing. No agent CLI is installed
//! here: every box runs a depot entry that was fetched, tested and rolled out, and a fleet with none
//! makes its first before a box starts (`fleet::versions::ensure_claude`, SKEIN-1382).

use super::*;

/// The provisioning script itself, at module scope so it can be asserted on without a sandbox.
///
/// apt's output is kept, not discarded: when this step fails it is the only thing that says whether
/// the mirror was unreachable, sudo refused, or the package simply isn't there — and "missing
/// required tools: tmux" with the reason thrown away is a dead end.
/// It begins with `src/package-install.sh` and `src/npm-install.sh`, the installs every caller runs,
/// and only decides here WHAT to install and what a failure means for a launch.
const SUBSTRATE_SCRIPT: &str = concat!(
    include_str!("../package-install.sh"),
    include_str!("../npm-install.sh"),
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
         command -v bwrap >/dev/null 2>&1 || { echo 'skein: this sandbox image has no bwrap; boxes cannot be isolated in it' >&2; exit 1; };
         log=/tmp/skein-substrate.log;
         # Approved npm packages, asked of npm itself rather than of $PATH: a global package need
         # not put a command on it, so `command -v` would reinstall it on every single launch.
         npm='';
         for p in $SKEIN_APPROVED_NPM; do
           npm ls -g --depth=0 "$p" >/dev/null 2>&1 || npm="$npm $p";
         done;
         apt_want="$need$extra";
         [ -n "$apt_want" ] || [ -n "$npm" ] || exit 0;
         : >"$log";
         began=$(date +%s);
         # What the installer in log $2 said, in one line. apt puts its reason in its last `E:`
         # line; npm in its first error line after the code, with a pointer to a log file last.
         said() {
           case "$1" in
             apt) w=$(grep '^E: ' "$2" | tail -n 1) ;;
             *) w=$(grep -E '^npm (error|ERR!)' "$2" | grep -vE ' code | A complete log' | head -n 1) ;;
           esac;
           [ -n "$w" ] || w=$(grep '[^[:space:]]' "$2" | tail -n 1);
           printf '%s' "$w" | tr '\t' ' ' | cut -c1-300;
         };
         installed() {
           case "$1" in
             apt) dpkg-query -W -f='${Status}' "$2" 2>/dev/null | grep -q 'ok installed' ;;
             *) npm ls -g --depth=0 "$2" >/dev/null 2>&1 ;;
           esac;
         };
         # An approved package that is not there after its install, on stdout for the caller to
         # tell. The packages in `need` are checked as commands at the end instead.
         not_installed() {
           case " $need " in *" $2 "*) return ;; esac;
           installed "$1" "$2" || printf 'skein-not-installed: %s\t%s\t%s\n' "$1" "$2" "$3";
         };
         # install KIND UNTIL PACKAGE...: all at once, and where that fails each on its own, since
         # apt and npm install none of a list that holds one name they cannot. A timeout is not
         # tried again, as in the install itself; and no install begins after UNTIL seconds, which
         # leaves the longest one time to end inside this script's own deadline (900s).
         install() {
           kind=$1; until_s=$2; shift 2;
           late='skein ran out of time before trying it';
           timed_out='the install did not finish in the time skein gives it';
           if [ $(($(date +%s) - began)) -gt "$until_s" ]; then
             for p; do not_installed "$kind" "$p" "$late"; done; return;
           fi;
           : >"$log.one"; "skein_${kind}_install" "$log.one" "$@"; rc=$?;
           cat "$log.one" >>"$log";
           [ "$rc" -ne 0 ] || return 0;
           if [ "$rc" -eq 124 ] || [ $# -eq 1 ]; then
             why=$timed_out; [ "$rc" -eq 124 ] || why=$(said "$kind" "$log.one");
             for p; do not_installed "$kind" "$p" "$why"; done; return;
           fi;
           for p; do
             if [ $(($(date +%s) - began)) -gt "$until_s" ]; then
               not_installed "$kind" "$p" "$late"; continue;
             fi;
             : >"$log.one"; "skein_${kind}_install" "$log.one" "$p"; rc=$?;
             cat "$log.one" >>"$log";
             case "$rc" in
               0) ;;
               124) until_s=-1; not_installed "$kind" "$p" "$timed_out" ;;
               *) not_installed "$kind" "$p" "$(said "$kind" "$log.one")" ;;
             esac;
           done;
         };
         [ -z "$apt_want" ] || echo 'skein-step: installing system packages' >&2;
         [ -z "$apt_want" ] || install apt 240 $apt_want;
         if [ -n "$npm" ]; then
           if command -v npm >/dev/null 2>&1; then
             echo 'skein-step: installing npm packages' >&2;
             install npm 640 $npm;
           else
             for p in $npm; do not_installed npm "$p" 'there is no npm in the sandbox'; done;
           fi;
         fi;
         missing=''; for t in $need; do command -v "$t" >/dev/null 2>&1 || missing="$missing $t"; done;
         [ -z "$missing" ] || {
             echo "skein: the fleet sandbox is missing required tools:$missing";
             echo "skein: apt said (tail of $log inside the sandbox):";
             tail -n 25 "$log" | sed 's/^/  | /';
             exit 1;
         } >&2"#
);

/// Install the tools a box needs in order to exist at all.
///
/// Measured in a real sandbox: the `shell` image ships `bwrap` and `git` but **not `tmux`**, and a
/// box without tmux cannot start — `skein box-start` refuses, because the session *is* the box.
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
/// An approved package that cannot be installed does not fail this, nor keep the others out: it is
/// said on stderr and kept for the health report ([`packages_not_installed`]).
///
/// The script names its installs as it starts them (`skein-step:` lines), and they go to `step`.
pub fn ensure_substrate(sandbox: &str, step: &dyn Fn(&str)) -> Result<(), String> {
    // Read on the host, because the record of what was approved lives there — see
    // `substrate::manifest_path` for why keeping it in the sandbox would defeat the whole point.
    let (apt, npm) = crate::substrate::approved_packages();
    sandbox_itself(sandbox)
        .exec_steps(
            &substrate_script(&apt.join(" "), &npm.join(" ")),
            Duration::from_secs(900),
            step,
        )
        .map(|said| record_not_installed(&not_installed_in(&said)))
        .map_err(String::from)
}

/// An approved package a box start could not install, and what apt or npm said of it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotInstalled {
    /// `apt` or `npm`.
    pub kind: String,
    pub name: String,
    pub why: String,
}

/// The packages [`SUBSTRATE_SCRIPT`]'s stdout says it could not install.
fn not_installed_in(said: &str) -> Vec<NotInstalled> {
    said.lines()
        .filter_map(|l| l.strip_prefix("skein-not-installed: "))
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t').map(|p| p.trim().to_string());
            Some(NotInstalled {
                kind: parts.next()?,
                name: parts.next()?,
                why: parts.next()?,
            })
        })
        .collect()
}

/// Keep what this start found for [`packages_not_installed`], in place of what the last one did.
/// A record that cannot be written is said and is no reason to fail a start.
fn record_not_installed(failed: &[NotInstalled]) {
    for f in failed {
        eprintln!(
            "skein: the approved {} package {} could not be installed: {}",
            f.kind, f.name, f.why
        );
    }
    let at = crate::state::home::substrate_failed(&skein_home());
    let kept = match failed.is_empty() {
        true => match std::fs::remove_file(&at) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        },
        false => serde_json::to_vec_pretty(failed)
            .map_err(|e| e.to_string())
            .and_then(|body| {
                let home = at.parent().unwrap_or(std::path::Path::new("/"));
                crate::util::write_atomic(&at, home, &body)
            }),
    };
    if let Err(e) = kept {
        eprintln!("skein: {} could not be written: {e}", at.display());
    }
}

/// The approved packages the last box start could not install. One whose name has been taken out
/// of the approved list since is not one any more.
pub fn packages_not_installed() -> Vec<NotInstalled> {
    let (apt, npm) = crate::substrate::approved_packages();
    std::fs::read(crate::state::home::substrate_failed(&skein_home()))
        .ok()
        .and_then(|body| serde_json::from_slice::<Vec<NotInstalled>>(&body).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|f| match f.kind.as_str() {
            "npm" => npm.contains(&f.name),
            _ => apt.contains(&f.name),
        })
        .collect()
}

/// `names` of `kind` were installed another way, so what the last box start said of them is over.
pub(crate) fn package_was_installed(kind: &str, names: &[String]) {
    let mut left = packages_not_installed();
    let before = left.len();
    left.retain(|f| f.kind != kind || !names.contains(&f.name));
    if left.len() != before {
        record_not_installed(&left);
    }
}

/// The whole of what [`ensure_substrate`] sends: the approved lists, then [`SUBSTRATE_SCRIPT`].
pub(crate) fn substrate_script(apt: &str, npm: &str) -> String {
    format!(
        "SKEIN_APPROVED_APT={}; SKEIN_APPROVED_NPM={}; {}",
        sh_quote(apt),
        sh_quote(npm),
        crate::substrate::as_this_machine_allows(SUBSTRATE_SCRIPT),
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
    ///
    /// Run: the launch's script with one library and one npm package approved, and stubs for every
    /// tool it could install with. Then once more with both already installed, when it must install
    /// nothing: a launch that always runs apt always waits for the dpkg lock.
    ///
    /// **What makes it fail:** `$extra` left out of what apt is asked for, or checked as a command
    /// (the first launch fails, naming `libnss3`); `src/package-install.sh` not at the head of the
    /// script (its functions are not found, so nothing is asked for); either installed-already
    /// question dropped.
    #[test]
    fn an_approved_package_is_installed_without_being_mistaken_for_a_command() {
        let dir = crate::testutil::tempdir();
        let stubs = dir.join("stubs");
        std::fs::create_dir_all(&stubs).unwrap();
        for tool in ["tmux", "jq", "bwrap", "ps"] {
            stub(&stubs, tool, "exit 0");
        }
        // Nothing holds the dpkg lock, or the install would wait for it.
        stub(
            &stubs,
            "sudo",
            "case \"$*\" in *fuser*) exit 1 ;; esac; echo \"$*\" >>\"$ASKED\"",
        );
        stub(
            &stubs,
            "npm",
            "case \"$1\" in ls) exit \"$NPM_LS\" ;; config) exit 0 ;; esac",
        );
        stub(&stubs, "dpkg-query", "echo \"$DPKG\"");
        let script = script_for_stubs("libnss3", "prettier").replace(
            "/tmp/skein-substrate.log",
            &dir.join("log").to_string_lossy(),
        );
        let launch = |dpkg: &str, npm_ls: &str| {
            let asked = dir.join("asked");
            let _ = std::fs::remove_file(&asked);
            let out = std::process::Command::new("bash")
                .args(["-c", &script])
                .env_clear()
                .env(
                    "PATH",
                    format!("{}:{}", stubs.display(), crate::place::FLEET_PATH),
                )
                .envs([("DPKG", dpkg), ("NPM_LS", npm_ls)])
                .env("ASKED", &asked)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "the launch failed over an approved package: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            std::fs::read_to_string(&asked).unwrap_or_default()
        };
        let asked = launch("", "1");
        assert!(
            asked.contains("apt-get install -y -qq libnss3")
                && asked.contains("npm install -g prettier"),
            "approved packages are never installed: {asked:?}"
        );
        assert_eq!(
            launch("install ok installed", "0"),
            "",
            "already-installed approved packages are installed again on every launch"
        );
    }

    /// **One approved package that cannot be installed keeps no other out and fails no start, and is
    /// named with what the installer said** (SKEIN-2077). apt and npm here do what the real ones do
    /// with a list holding a name they do not know: install none of it.
    ///
    /// The tools a box cannot run without are asked for beside it and are command-checked, so the
    /// first run is a new sandbox with no tmux; the second is one where apt cannot find tmux
    /// either, which fails the start.
    ///
    /// **What makes it fail:** each package not tried on its own after the list was refused (tmux is
    /// missing, and the start fails); the refused package not reported, or without its reason; the
    /// record not reaching the health report's `repairs`, or outliving the start that found it.
    #[test]
    fn one_package_that_cannot_be_installed_keeps_no_other_out() {
        let dir = crate::testutil::tempdir();
        let stubs = dir.join("stubs");
        let have = dir.join("have");
        std::fs::create_dir_all(&stubs).unwrap();
        std::fs::create_dir_all(&have).unwrap();
        for tool in ["jq", "bwrap", "ps", "sleep"] {
            stub(&stubs, tool, "exit 0");
        }
        // apt-get install: every name it knows, or none of them.
        stub(
            &stubs,
            "sudo",
            r#"case "$*" in *fuser*) exit 1 ;; *"apt-get install"*) ;; *) exit 0 ;; esac
shift 5
for p; do case " $UNKNOWN " in *" $p "*) echo "E: Unable to locate package $p"; exit 100 ;; esac; done
for p; do : >"$HAVE/$p"; [ "$p" != tmux ] || { echo '#!/bin/sh' >"$STUBS/tmux"; chmod +x "$STUBS/tmux"; }; done"#,
        );
        stub(
            &stubs,
            "dpkg-query",
            r#"for p; do :; done; [ -e "$HAVE/$p" ] && echo 'install ok installed'"#,
        );
        stub(
            &stubs,
            "npm",
            r#"for p; do :; done
case "$1" in config) exit 0 ;; ls) [ -e "$HAVE/$p" ]; exit ;; esac
shift 2
for p; do case " $UNKNOWN " in *" $p "*) printf 'npm error code E404
npm error 404 Not Found - %s
npm error A complete log of this run can be found in: x
' "$p"; exit 1 ;; esac; done
for p; do : >"$HAVE/$p"; done"#,
        );
        // sudo is what runs npm where npm names no prefix.
        let sudo = std::fs::read_to_string(stubs.join("sudo")).unwrap();
        stub(
            &stubs,
            "sudo",
            &format!(
                "case \"$2\" in npm) shift; exec \"$@\" ;; esac\n{}",
                sudo.trim_start_matches("#!/bin/sh\n")
            ),
        );
        let script = script_for_stubs("libgone libnss3", "nosuch prettier").replace(
            "/tmp/skein-substrate.log",
            &dir.join("log").to_string_lossy(),
        );
        // Where the test's machine has a tmux of its own, the script would find it.
        let bare = dir.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        for tool in [
            "sh", "bash", "cat", "grep", "tail", "head", "cut", "tr", "date", "chmod", "sed",
            "timeout",
        ] {
            let at = ["/usr/bin", "/bin"]
                .iter()
                .map(|d| std::path::Path::new(d).join(tool))
                .find(|p| p.exists())
                .unwrap_or_else(|| panic!("no {tool} on this machine"));
            std::os::unix::fs::symlink(at, bare.join(tool)).unwrap();
        }
        let start = |unknown: &str| {
            std::process::Command::new(bare.join("bash"))
                .args(["-c", &script])
                .env_clear()
                .env("PATH", format!("{}:{}", stubs.display(), bare.display()))
                .env("STUBS", &stubs)
                .env("HAVE", &have)
                .env("UNKNOWN", unknown)
                .output()
                .unwrap()
        };

        let out = start("libgone nosuch tmux");
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("missing required tools: tmux"),
            "a sandbox with no tmux started a box: {out:?}"
        );

        std::fs::remove_dir_all(&have).unwrap();
        std::fs::create_dir_all(&have).unwrap();
        let out = start("libgone nosuch");
        assert!(
            out.status.success(),
            "one unknown package failed the start: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        for there in ["tmux", "libnss3", "prettier"] {
            assert!(
                have.join(there).exists(),
                "{there} was kept out by another package"
            );
        }
        let failed = not_installed_in(&String::from_utf8_lossy(&out.stdout));
        let said: Vec<_> = failed
            .iter()
            .map(|f| format!("{} {}: {}", f.kind, f.name, f.why))
            .collect();
        assert_eq!(
            said,
            [
                "apt libgone: E: Unable to locate package libgone",
                "npm nosuch: npm error 404 Not Found - nosuch"
            ]
        );

        let _env = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        env.set("SKEIN_HOME", &home);
        std::fs::write(
            crate::state::home::substrate(&home),
            r#"{"apt":["libgone","libnss3"],"npm":["nosuch"]}"#,
        )
        .unwrap();
        record_not_installed(&failed);
        let row = crate::health::repairs_health();
        assert!(
            row.is_fault()
                && row
                    .detail
                    .contains("libgone from apt (E: Unable to locate package libgone)")
                && row.detail.contains("nosuch from npm"),
            "{row:?}"
        );
        package_was_installed("apt", &["libgone".into()]);
        assert_eq!(packages_not_installed(), failed[1..]);
        record_not_installed(&[]);
        assert_eq!(packages_not_installed(), []);
    }

    /// **The approved lists reach the script as values, whatever is in them**: they come out of an
    /// ordinary file on the host, and the script runs as root. The assignments are run, and what
    /// they assigned is read back.
    ///
    /// What makes it fail: either list put into [`substrate_script`] without `sh_quote`.
    #[test]
    fn the_approved_packages_cannot_break_out_of_the_assignment() {
        let dir = crate::testutil::tempdir();
        let (apt, npm) = ("libnss3 a'; touch ran; '", "$(touch ran) `touch ran`");
        // What follows the assignments is the same whatever the lists are, and is not run here.
        let whole = script_for_stubs("", "");
        let body = whole
            .strip_prefix("SKEIN_APPROVED_APT=''; SKEIN_APPROVED_NPM=''; ")
            .expect("the script begins with the two lists");
        let hostile = script_for_stubs(apt, npm);
        let assigns = hostile.strip_suffix(body).expect("the same script");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!(
                "{assigns} printf '%s|%s' \"$SKEIN_APPROVED_APT\" \"$SKEIN_APPROVED_NPM\""
            ))
            .current_dir(&dir)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("{apt}|{npm}"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!dir.join("ran").exists(), "a package's name was run");
    }

    /// **A box start is refused, naming what is missing, when the sandbox has no jq or no tmux and
    /// they cannot be installed** (SKEIN-2096). The kit a box runs as it starts only checks for the
    /// two and installs nothing, so this refusal is what a start with neither meets.
    ///
    /// Through [`start_box`], with the script it sends run on a `PATH` without the tool and with its
    /// installs refused ([`crate::substrate::as_this_machine_allows`]). The stand-in is told of no
    /// other command, so one that crosses after the refusal fails the test.
    ///
    /// **What makes it fail:** either tool dropped from the script's `need`, or its last check
    /// dropped; [`ensure_fleet_steps`] or [`start_box`] going on after the script has failed.
    #[test]
    fn a_start_is_refused_when_the_sandbox_has_no_jq_or_no_tmux() {
        let _g = crate::testutil::env_lock();
        let _warden = crate::testutil::no_warden();
        for absent in ["jq", "tmux"] {
            let dir = crate::testutil::tempdir();
            let fleet = crate::testutil::tempdir();
            let mut env = crate::testutil::env_pins();
            env.set("SKEIN_HOME", &dir)
                .set("SKEIN_FLEET_ROOT", &fleet)
                .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
            crate::config::save_config(&crate::config::Config {
                fleet_sandbox: "skein-fleet".into(),
                ..Default::default()
            })
            .unwrap();
            let repo = crate::repos::Repo {
                id: "thing".into(),
                source: dir.join("no-such-remote").to_string_lossy().into(),
                store: dir.join("store/.claude").to_string_lossy().into(),
                ..Default::default()
            };
            crate::repos::save_repos(std::slice::from_ref(&repo)).unwrap();
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            for tool in ["jq", "tmux", "bwrap"] {
                if tool != absent {
                    stub(&bin, tool, "exit 0");
                }
            }
            for tool in ["sh", "cat", "grep", "tail", "tr", "cut", "date", "sed"] {
                let at = ["/usr/bin", "/bin"]
                    .iter()
                    .map(|d| std::path::Path::new(d).join(tool))
                    .find(|p| p.exists())
                    .unwrap_or_else(|| panic!("no {tool} on this machine"));
                std::os::unix::fs::symlink(at, bin.join(tool)).unwrap();
            }
            let path = format!("PATH={}", bin.display());
            let log = dir.join("log").to_string_lossy().into_owned();
            // Made before the stand-in is in place, so its installs are refused.
            let script = substrate_script("", "").replace("/tmp/skein-substrate.log", &log);
            let run = ["/usr/bin/env", "-i", &path, "sh", "-c", &script].map(str::to_string);
            let _crossing = crate::place::seam::install(Box::new(move |argv: &[String]| {
                argv.iter()
                    .any(|a| a.contains("SKEIN_APPROVED_APT="))
                    .then(|| run.to_vec())
            }));
            let refused = start_box(
                &crate::util::Name::new("thing-x").unwrap(),
                &repo,
                "feat/x",
                "exec bash -l",
                crate::place::Purpose::Manual,
            )
            .expect_err("a box started in a sandbox without its tools");
            assert!(
                refused.contains(&format!("missing required tools: {absent}")),
                "the refusal does not name {absent}: {refused}"
            );
        }
    }

    /// [`substrate_script`] whole, for a test that runs it with nothing but stubs to install with.
    /// Declared by the stand-in, since a test's own script refuses to install
    /// ([`crate::place::may_change_this_machine`]).
    fn script_for_stubs(apt: &str, npm: &str) -> String {
        let _env = crate::testutil::env_lock();
        let _stubs = crate::place::seam::install(Box::new(|_: &[String]| None));
        substrate_script(apt, npm)
    }

    /// Write `body` as an executable script at `dir/name`.
    fn stub(dir: &std::path::Path, name: &str, body: &str) {
        let path = dir.join(name);
        crate::testutil::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
    }

    /// **The launch installs no agent CLI, even on a sandbox where no box would find one**
    /// (SKEIN-1382).
    ///
    /// It used to: the launch npm-installed claude-code into the prefix every box runs from
    /// whenever a box's PATH found no `claude`, which was a second way of changing the CLI a box
    /// runs beside the depot's rollout, untested and in place. A fleet with nothing rolled out now
    /// fetches, tests and rolls out its first entry (`versions::ensure_claude`). This runs the script
    /// the launch sends, [`substrate_script`], on `FLEET_PATH` with no `claude` anywhere and stubs
    /// for every tool it could install with, so nothing is installed on whoever runs it.
    ///
    /// **What makes it fail:** the launch asking npm for an agent CLI again, however it decides to.
    #[test]
    fn the_launch_installs_no_agent_cli_where_none_is_found() {
        let dir = crate::testutil::tempdir();
        let stubs = dir.join("stubs");
        let home = dir.join("home");
        std::fs::create_dir_all(&stubs).unwrap();
        std::fs::create_dir_all(&home).unwrap();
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

        let script = script_for_stubs("", "");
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
            "the launch installed an agent CLI into the prefix boxes run from, beside the one the \
             fleet rolled out. It asked:\n{asked}"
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
