//! **A box's own binds, as bwrap's words** (SKEIN-1518, slice 9 step 4 groundwork): its home, the
//! `~/.local` overlay, its state, the npm prefix, its project history, its `/var/tmp`, and the sudo
//! shim, each built by a pure function from what was checked or held before it, in the order the
//! launcher binds them.
//!
//! **Nothing runs these yet.** The launcher still builds the same words itself, after
//! [`super::boxstart`] has held the directories and handed it their descriptors. Step 4 assembles
//! these with [`super::walls::apply`] into one argument list in Rust; until then the tests here
//! lift each block from `box-session.sh`, run it, and hold the two equal word for word.
//!
//! **What the sandbox answers stays an input.** Whether `~/.local` is there, whether bwrap here can
//! put a writable layer over it (a probe that runs bwrap), whether the npm prefix is a directory
//! and where `sudo` resolves to are asked where the box starts. The functions take the answers, so
//! each answer can be tested both ways without a sandbox that gives it.

/// The home directories a box sees through a writable layer of its own: the sandbox's tools stay
/// visible and what a box installs over them is the box's alone. The launcher's `overlay_paths`.
pub const OVERLAY_PATHS: [&str; 1] = [".local"];

/// A directory under the home a box keeps on the host, in its state, rather than in the home it
/// shares: `(where in the home, the directory under the box's state)`. Its conversations, so they
/// outlive the box's home. The launcher's `.claude/projects:claude-projects`.
pub const PROJECT_HISTORY: [(&str, &str); 1] = [(".claude/projects", "claude-projects")];

/// One of [`OVERLAY_PATHS`], as the sandbox answered for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlay<'a> {
    /// Relative to the home.
    pub rel: &'a str,
    /// It is there. One that is not gets no bind.
    pub there: bool,
    /// bwrap here can put a writable layer over it. One that cannot is bound read-only instead:
    /// every tool is still there, and nothing in the box can install into it.
    pub writable: bool,
}

/// The home, held by box-start, at `$HOME`, then each of `overlays` over it.
pub fn home(home: &str, home_fd: i32, overlays: &[Overlay]) -> Vec<String> {
    let mut words = vec![
        "--bind-fd".to_string(),
        home_fd.to_string(),
        home.to_string(),
    ];
    for o in overlays.iter().filter(|o| o.there) {
        let at = format!("{home}/{}", o.rel);
        let how = if o.writable {
            vec!["--overlay-src", &at, "--tmp-overlay", &at]
        } else {
            vec!["--ro-bind", &at, &at]
        };
        words.extend(how.iter().map(|w| w.to_string()));
    }
    words
}

/// Those of `overlays` bound read-only: the box gets a warning for each, and a read-only `.local`
/// needs `~/.local/state` made in the sandbox first, for the box's state to be mounted on.
pub fn read_only<'a>(overlays: &[Overlay<'a>]) -> Vec<&'a str> {
    overlays
        .iter()
        .filter(|o| o.there && !o.writable)
        .map(|o| o.rel)
        .collect()
}

/// The box's own state, held by box-start, at `~/.local/state`, over whatever the overlay put there.
pub fn state(home: &str, state_fd: i32) -> Vec<String> {
    vec![
        "--bind-fd".into(),
        state_fd.to_string(),
        format!("{home}/.local/state"),
    ]
}

/// The npm prefix the agent runs from, read-only at its own path, when the sandbox has one.
pub fn npm_prefix(prefix: Option<&str>) -> Vec<String> {
    prefix
        .map(|p| vec!["--ro-bind".into(), p.to_string(), p.to_string()])
        .unwrap_or_default()
}

/// Each of [`PROJECT_HISTORY`], from under the box's `state` to its place in the home.
pub fn project_history(home: &str, state: &str) -> Vec<String> {
    PROJECT_HISTORY
        .iter()
        .flat_map(|(rel, kept)| {
            [
                "--bind".to_string(),
                format!("{state}/{kept}"),
                format!("{home}/{rel}"),
            ]
        })
        .collect()
}

/// A box whose root is not under `/var/tmp` was started without its own `/var/tmp` held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoVarTmp;

/// The box's own `/var/tmp`, held by box-start, unless its root is under `/var/tmp` already, where
/// a box of a test fleet lives and the sandbox's is the one it gets.
pub fn var_tmp(root: &str, vartmp_fd: Option<i32>) -> Result<Vec<String>, NoVarTmp> {
    if root.starts_with("/var/tmp/") {
        return Ok(Vec::new());
    }
    let fd = vartmp_fd.ok_or(NoVarTmp)?;
    Ok(vec!["--bind-fd".into(), fd.to_string(), "/var/tmp".into()])
}

/// The shim over the sandbox's `sudo`, read-only from the descriptor it was written to, when the
/// sandbox has a `sudo` (resolved through its links to a regular file).
pub fn sudo(shim_fd: i32, sudo: Option<&str>) -> Vec<String> {
    sudo.map(|s| vec!["--ro-bind-fd".into(), shim_fd.to_string(), s.to_string()])
        .unwrap_or_default()
}

/// The shim's text: the box's name and the launcher's path baked in, then `body`, `sudo-shim.sh`.
/// Baked in because the shim runs in whatever shell an agent has, and an attach shell enters the
/// namespace without `$SKEIN_BOX`.
pub fn sudo_shim(box_name: &str, launcher: &str, body: &str) -> String {
    format!(
        "#!/bin/sh\nskein_box={}\nskein_launcher={}\n{body}",
        shell_word(box_name),
        shell_word(launcher)
    )
}

/// `s` as one word a POSIX shell reads back as `s`: as it is when nothing in it is special, quoted
/// otherwise. bash's `%q` quotes differently, with backslashes, and reads back the same.
fn shell_word(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./+@%:,".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The launcher's lines from the first that is `first` to the next that is `last`, inclusive.
    fn lift(first: &str, last: &str) -> String {
        let lines: Vec<&str> = super::super::kit::BOX_SESSION_SH.lines().collect();
        let from = lines
            .iter()
            .position(|l| *l == first)
            .unwrap_or_else(|| panic!("the launcher has no line {first:?}"));
        let to = from
            + lines[from..]
                .iter()
                .position(|l| *l == last)
                .unwrap_or_else(|| panic!("the launcher's block from {first:?} has no {last:?}"));
        lines[from..=to].join("\n")
    }

    /// Run `script` under bash with `env`, and read back the `binds` it prints, NUL-separated.
    fn run(script: &str, env: &[(&str, &str)]) -> Result<Vec<String>, String> {
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!(
                "set -u\nbinds=()\n{script}\nprintf '%s\\0' \"${{binds[@]}}\""
            ))
            .envs(env.iter().copied())
            .output()
            .expect("bash runs the launcher's block");
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        Ok(out
            .stdout
            .split(|b| *b == 0)
            .filter(|w| !w.is_empty())
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect())
    }

    /// **The home, the `~/.local` overlay, the state, the npm prefix, the project history and
    /// `/var/tmp` are the launcher's binds, word for word and in its order** (SKEIN-1518, slice 9
    /// step 4 groundwork).
    ///
    /// The launcher's block, from its home bind to the end of its `/var/tmp` case, is lifted from
    /// `box-session.sh` and run in a fixture home, with the descriptors it was handed named by
    /// number and a stand-in `bwrap` on `PATH` that answers the overlay probe yes or no. The npm
    /// prefix it tests for is pointed at the fixture's, so that answer goes both ways too. Each
    /// case's words are then built by the functions here, from the same answers, and the two must
    /// be equal. A box with no `/var/tmp` held must be refused by both.
    ///
    /// What makes it fail: an overlay bound writable where the probe said no (or the reverse), an
    /// overlay bound when it is not there, the state bound before the overlay it sits on, the npm
    /// prefix bound when it is absent, the project history at the wrong side of the bind, or a
    /// `/var/tmp` bound for a root already under `/var/tmp`.
    #[test]
    fn a_boxs_own_binds_are_the_launchers_word_for_word() {
        let block = lift(r#"binds=(--bind-fd "${home_at##*/}" "$HOME")"#, "esac");
        // The first `esac` closes the read-only `.local` case; the block runs to the `/var/tmp` one.
        let block = {
            let rest = lift(
                r#"binds+=(--bind-fd "${state_at##*/}" "$HOME/.local/state")"#,
                "esac",
            );
            format!("{block}\n{rest}")
        };
        assert!(
            block.contains(r#"binds+=(--bind-fd "${vartmp_at##*/}" /var/tmp)"#),
            "the lifted block does not reach the /var/tmp bind:\n{block}"
        );
        let paths_line = lift(r#"overlay_paths=(".local")"#, r#"overlay_paths=(".local")"#);
        let declared = run(
            &format!("{paths_line}\nbinds=(\"${{overlay_paths[@]}}\")"),
            &[],
        )
        .unwrap();
        assert_eq!(declared, OVERLAY_PATHS, "the launcher overlays other paths");
        assert!(
            block.contains(r#"for pair in ".claude/projects:claude-projects"; do"#),
            "the launcher keeps other project history than {PROJECT_HISTORY:?}"
        );

        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        let stub = base.join("stub");
        std::fs::create_dir_all(&stub).unwrap();
        let path = format!("{}:{}", stub.display(), std::env::var("PATH").unwrap());
        let mut refusals = 0;
        // (`.local` there, the probe says yes, an npm prefix, the root under /var/tmp, /var/tmp held)
        let cases = [
            (true, true, true, false, true),
            (true, false, false, true, false),
            (false, true, true, false, true),
            (true, false, true, false, true),
            (true, true, false, false, false),
        ];
        for (n, &(there, writable, npm, under, held)) in cases.iter().enumerate() {
            let at = |rel: &str| {
                base.join(format!("{n}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (home_dir, state_dir, prefix) = (at("home"), at("state"), at("npm-global"));
            let root = if under {
                format!("/var/tmp/skein-binds-{n}/web-main")
            } else {
                at("boxes/web-main")
            };
            std::fs::create_dir_all(&home_dir).unwrap();
            std::fs::create_dir_all(&state_dir).unwrap();
            if there {
                std::fs::create_dir_all(format!("{home_dir}/.local/share")).unwrap();
            }
            if npm {
                std::fs::create_dir_all(&prefix).unwrap();
            }
            std::fs::write(
                stub.join("bwrap"),
                format!("#!/bin/sh\nexit {}\n", if writable { 0 } else { 1 }),
            )
            .unwrap();
            std::fs::set_permissions(
                stub.join("bwrap"),
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            )
            .unwrap();
            let script = format!(
                "{paths_line}\n{}",
                block.replace("/usr/local/share/npm-global", &prefix)
            );
            let launcher = run(
                &script,
                &[
                    ("PATH", &path),
                    ("HOME", &home_dir),
                    ("box", "web-main"),
                    ("state", &state_dir),
                    ("root", &root),
                    ("home_at", "/proc/self/fd/11"),
                    ("state_at", "/proc/self/fd/12"),
                    ("vartmp_at", if held { "/proc/self/fd/13" } else { "" }),
                ],
            );

            let overlays: Vec<Overlay> = OVERLAY_PATHS
                .iter()
                .map(|rel| Overlay {
                    rel,
                    there: Path::new(&home_dir).join(rel).exists(),
                    writable,
                })
                .collect();
            let built = var_tmp(&root, held.then_some(13)).map(|tmp| {
                [
                    home(&home_dir, 11, &overlays),
                    state(&home_dir, 12),
                    npm_prefix(npm.then_some(prefix.as_str())),
                    project_history(&home_dir, &state_dir),
                    tmp,
                ]
                .concat()
            });
            match (built, launcher) {
                (Ok(built), Ok(launcher)) => assert_eq!(
                    built, launcher,
                    "case {n} {:?}: the binds built are not the launcher's",
                    cases[n]
                ),
                (Err(NoVarTmp), Err(said)) => {
                    assert!(said.contains("/var/tmp was not held"), "case {n}: {said}");
                    refusals += 1;
                }
                (built, launcher) => panic!(
                    "case {n} {:?}: built {built:?}, the launcher {launcher:?}",
                    cases[n]
                ),
            }
            assert_eq!(
                read_only(&overlays).is_empty(),
                !(there && !writable),
                "case {n}"
            );
        }
        assert_eq!(refusals, 1, "the refusal case did not refuse");
    }

    /// **The sudo shim is the launcher's, its bind and its text** (SKEIN-1518, slice 9 step 4
    /// groundwork).
    ///
    /// The launcher's sudo block is lifted and run with a `PATH` that has a stand-in `sudo` (behind a
    /// link, which it must resolve) or none, its write helpers replaced by one that opens a fixture
    /// file on a known descriptor, and `$0` a launcher path with a space and a quote in it. The bind
    /// must be [`sudo`]'s, and what a shell reads back from the shim's first lines must be the box
    /// and the launcher [`sudo_shim`] was given, with `sudo-shim.sh` after them unchanged.
    ///
    /// What makes it fail: the shim bound when there is no `sudo`, bound over the link rather than
    /// what it resolves to, or a name the shell reads back differently.
    #[test]
    fn the_sudo_shim_is_the_launchers_bind_and_text() {
        let block = lift(r#"sudo_real=$(command -v sudo 2>/dev/null || true)"#, "fi");
        assert!(block.contains("open_new \"$bin_at\" sudo"), "{block}");
        let dir = crate::testutil::tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let launcher_dir = base.join("kit");
        std::fs::create_dir_all(&launcher_dir).unwrap();
        std::fs::write(
            launcher_dir.join("sudo-shim.sh"),
            super::super::kit::SUDO_SHIM_SH,
        )
        .unwrap();
        let launcher = base.join("a box's launcher.sh");
        std::fs::write(&launcher, "").unwrap();
        let launcher = launcher.to_string_lossy().into_owned();
        // Found here, because the block runs with a `PATH` of the stand-ins alone.
        let bash = ["/usr/bin/bash", "/bin/bash"]
            .into_iter()
            .find(|p| Path::new(p).exists())
            .expect("bash is installed");

        for has_sudo in [true, false] {
            let bin = base.join(format!("bin-{has_sudo}"));
            let real = base.join(format!("real-{has_sudo}"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&real).unwrap();
            for tool in ["readlink", "cat"] {
                let found = ["/usr/bin", "/bin"]
                    .iter()
                    .map(|d| Path::new(d).join(tool))
                    .find(|p| p.exists())
                    .expect("readlink and cat are installed");
                std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
            }
            let resolved = real.join("sudo");
            if has_sudo {
                std::fs::write(&resolved, "#!/bin/sh\n").unwrap();
                std::os::unix::fs::symlink(&resolved, bin.join("sudo")).unwrap();
            }
            let shim = base.join(format!("shim-{has_sudo}"));
            let script = format!(
                "open_new() {{ new_fd=9; exec 9>{shim}; }}\nland_new() {{ :; }}\ndrop_new() {{ :; }}\n{block}",
                shim = shim.display()
            );
            let out = std::process::Command::new(&bash)
                .arg("-c")
                .arg(format!(
                    "set -u\nbinds=()\n{script}\nprintf '%s\\0' \"${{binds[@]}}\""
                ))
                .arg(&launcher)
                .env("PATH", &bin)
                .env("box", "web-main")
                .env("bin_at", "/proc/self/fd/14")
                .env("launcher_dir", &launcher_dir)
                .output()
                .expect("bash runs the launcher's sudo block");
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let words: Vec<String> = out
                .stdout
                .split(|b| *b == 0)
                .filter(|w| !w.is_empty())
                .map(|w| String::from_utf8_lossy(w).into_owned())
                .collect();
            let real_sudo = resolved.to_string_lossy().into_owned();
            assert_eq!(
                words,
                sudo(9, has_sudo.then_some(real_sudo.as_str())),
                "with a sudo: {has_sudo}"
            );
            if !has_sudo {
                assert!(!shim.exists(), "a shim was written with no sudo to cover");
                continue;
            }

            let written = std::fs::read_to_string(&shim).unwrap();
            let built = sudo_shim("web-main", &launcher, super::super::kit::SUDO_SHIM_SH);
            let read_back = |text: &str| {
                let head: String = text.lines().take(3).collect::<Vec<_>>().join("\n");
                let out = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(format!(
                        "{head}\nprintf '%s\\0%s' \"$skein_box\" \"$skein_launcher\""
                    ))
                    .output()
                    .unwrap();
                assert!(out.status.success());
                String::from_utf8(out.stdout).unwrap()
            };
            assert_eq!(read_back(&built), read_back(&written));
            assert_eq!(read_back(&built), format!("web-main\0{launcher}"));
            let body = |text: &str| text.splitn(4, '\n').nth(3).unwrap().to_string();
            assert_eq!(body(&built), body(&written));
            assert_eq!(body(&built), super::super::kit::SUDO_SHIM_SH);
        }
    }
}
