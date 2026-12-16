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
    shim_text(
        "#!/bin/sh",
        &[&[("skein_box", box_name)], &[("skein_launcher", launcher)]],
        body,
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

/// A shim's text: `shebang`, then one line of `name=value` assignments per entry of `lines`, the
/// values written as shell words, then `body`, the shim's static script.
fn shim_text(shebang: &str, lines: &[&[(&str, &str)]], body: &str) -> String {
    let mut text = format!("{shebang}\n");
    for line in lines {
        let words: Vec<String> = line
            .iter()
            .map(|(name, value)| format!("{name}={}", shell_word(value)))
            .collect();
        text += &words.join(" ");
        text.push('\n');
    }
    text + body
}

/// The repo's tools area, held by box-start, at `~/.repo-tools`, when there is one.
pub fn tools_area(home: &str, tools_fd: Option<i32>) -> Vec<String> {
    tools_fd
        .map(|fd| {
            vec![
                "--bind-fd".into(),
                fd.to_string(),
                format!("{home}/.repo-tools"),
            ]
        })
        .unwrap_or_default()
}

/// skein's own commands for a box, held by box-start, read-only at `~/.skein-bin`.
pub fn skein_bin(home: &str, skeinbin_fd: Option<i32>) -> Vec<String> {
    skeinbin_fd
        .map(|fd| {
            vec![
                "--ro-bind-fd".into(),
                fd.to_string(),
                format!("{home}/.skein-bin"),
            ]
        })
        .unwrap_or_default()
}

/// A fleet directory every box reads at its own path — the depot, the browsers — when it is there
/// or could be made.
pub fn shared_dir(dir: Option<&str>) -> Vec<String> {
    dir.map(|d| vec!["--ro-bind".into(), d.to_string(), d.to_string()])
        .unwrap_or_default()
}

/// A value of `$SKEIN_BOX_VERSIONS`, `key=value` words, as the launcher's `box_version` reads it:
/// the first word whose part before `=` is `key`, and what follows the `=` (the whole word when it
/// has none).
pub fn version<'a>(versions: &'a str, key: &str) -> Option<&'a str> {
    versions.split_whitespace().find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, kv));
        (k == key).then_some(v)
    })
}

/// The agent CLIs the depot can give a box: `(the version key, the npm package, the command)`.
/// The launcher's `skein_clis`.
pub const AGENT_CLIS: [(&str, &str, &str); 1] = [("claude", "@anthropic-ai/claude-code", "claude")];

/// One agent CLI a box runs from the depot: the depot entry its version names, and where the
/// entry's command links to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliRow {
    pub entry: String,
    pub pkg: String,
    pub cmd: String,
    pub link: String,
}

/// The agent CLIs of [`AGENT_CLIS`] this box has a version for, whose depot entry has the command,
/// `read_link` answering for a path what it links to.
pub fn cli_rows(
    versions: &str,
    depot: &str,
    read_link: impl Fn(&str) -> Option<String>,
) -> Vec<CliRow> {
    AGENT_CLIS
        .iter()
        .filter_map(|(key, pkg, cmd)| {
            let entry = version(versions, key)?;
            let link = read_link(&format!("{depot}/agent-cli/{entry}/bin/{cmd}"))?;
            Some(CliRow {
                entry: entry.into(),
                pkg: (*pkg).into(),
                cmd: (*cmd).into(),
                link,
            })
        })
        .collect()
}

/// The npm prefix with the box's agent CLIs from the depot in place of the sandbox's: an empty
/// prefix, everything else of the sandbox's linked into it from beside it, the CLIs bound in, the
/// whole made read-only. With no CLI from the depot, a prefix not bound already is bound as it is.
///
/// `ls` lists a directory's names in the launcher's glob order: `*` sorted, then `.[!.]*`.
/// `bound_already` is the prefix being the one [`npm_prefix`] bound.
pub fn agent_cli(
    prefix: &str,
    prefix_is_dir: bool,
    bound_already: bool,
    depot: &str,
    rows: &[CliRow],
    ls: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    let w = |s: &str| s.to_string();
    if !prefix_is_dir {
        return Vec::new();
    }
    if rows.is_empty() {
        return if bound_already {
            Vec::new()
        } else {
            vec![w("--ro-bind"), w(prefix), w(prefix)]
        };
    }
    let managed_pkg = |p: &str| rows.iter().any(|r| r.pkg == p);
    let managed_cmd = |c: &str| rows.iter().any(|r| r.cmd == c);
    let live = format!("{prefix}/.skein-sandbox");
    let mut words = vec![
        w("--tmpfs"),
        w(prefix),
        w("--dir"),
        format!("{prefix}/bin"),
        w("--dir"),
        format!("{prefix}/lib/node_modules"),
        w("--ro-bind"),
        w(prefix),
        live.clone(),
    ];
    let mut share = |path: &str| {
        words.extend([
            w("--symlink"),
            format!("{live}{}", &path[prefix.len()..]),
            w(path),
        ]);
    };
    for item in ls(prefix) {
        let path = format!("{prefix}/{item}");
        match item.as_str() {
            ".skein-sandbox" => {}
            "bin" => {
                for one in ls(&path).into_iter().filter(|c| !managed_cmd(c)) {
                    share(&format!("{path}/{one}"));
                }
            }
            "lib" => {
                for one in ls(&path) {
                    let at = format!("{path}/{one}");
                    if one != "node_modules" {
                        share(&at);
                        continue;
                    }
                    for module in ls(&at) {
                        let mat = format!("{at}/{module}");
                        if module.starts_with('@') {
                            for scoped in ls(&mat).into_iter().filter(|s| !s.starts_with('.')) {
                                if !managed_pkg(&format!("{module}/{scoped}")) {
                                    share(&format!("{mat}/{scoped}"));
                                }
                            }
                        } else if !managed_pkg(&module) {
                            share(&mat);
                        }
                    }
                }
            }
            _ => share(&path),
        }
    }
    for r in rows {
        words.extend([
            w("--ro-bind"),
            format!("{depot}/agent-cli/{}/lib/node_modules/{}", r.entry, r.pkg),
            format!("{prefix}/lib/node_modules/{}", r.pkg),
            w("--symlink"),
            r.link.clone(),
            format!("{prefix}/bin/{}", r.cmd),
        ]);
    }
    words.extend([w("--remount-ro"), w(prefix)]);
    words
}

/// What the Rust toolchain section is built from: the paths, the box's versions, and what the
/// sandbox answered.
#[derive(Debug, Clone)]
pub struct RustIn<'a> {
    pub home: &'a str,
    /// The fleet's shared toolchain, `<fleet>/.skein/toolchain`.
    pub toolchain: &'a str,
    pub depot: &'a str,
    /// The tools area at `~/.repo-tools`, when it is bound ([`tools_area`]).
    pub repo_tools: Option<&'a str>,
    pub versions: &'a str,
    pub tree: &'a str,
    /// The toolchain's `cargo/bin` is a directory and the home's `.cargo/bin` could be made.
    pub cargo_bin: bool,
    /// The toolchain's `cargo/bin/rustup` is a file.
    pub rustup: bool,
    /// The real directories (not links) under the toolchain's `rustup/toolchains`, in glob order.
    pub toolchains: &'a [String],
    /// The home's `.rustup` is, or was made, a real directory, and its settings file was opened.
    pub rustup_home: bool,
    pub rustup_fd: i32,
    pub settings_fd: i32,
}

/// The Rust toolchain section's words, and the two files it writes and binds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RustOut {
    pub words: Vec<String>,
    /// The `rustup` shim's text, bound at `~/.cargo/bin/rustup` from `rustup_fd`.
    pub rustup_shim: Option<String>,
    /// `~/.rustup/settings.toml`, bound from `settings_fd`.
    pub settings: Option<String>,
}

/// A toolchain name without its `+…` or `@…` suffix, as the launcher's `${x%%[+@]*}`.
fn toolchain_at(name: &str) -> &str {
    name.split(['+', '@']).next().unwrap_or("")
}

/// The shared toolchain's binaries at `~/.cargo/bin` with a `rustup` shim over them, and a
/// `~/.rustup` holding exactly the toolchains this box's versions name, from the depot.
pub fn rust(i: &RustIn, rustup_body: &str) -> RustOut {
    let w = |s: &str| s.to_string();
    let default = version(i.versions, "rust").unwrap_or("");
    let pinned = version(i.versions, "rust-repo").unwrap_or("");
    let stable = i.toolchains.iter().find(|t| t.starts_with("stable-"));
    let area_tc = match i.repo_tools {
        Some(_) if pinned.is_empty() && !default.is_empty() => {
            format!("{}/rust-toolchain/{default}", i.depot)
        }
        Some(_) if pinned.is_empty() => stable
            .map(|s| format!("{}/rustup/toolchains/{s}", i.toolchain))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let missing = version(i.versions, "rust-repo-missing").unwrap_or("");
    let channel = if missing.is_empty() {
        String::new()
    } else {
        let c = toolchain_at(missing);
        if c.starts_with("nightly-") {
            c.chars().take(18).collect()
        } else if c.starts_with("beta-") {
            c.chars().take(15).collect()
        } else {
            c.split('-').next().unwrap_or("").to_string()
        }
    };
    let mut out = RustOut::default();
    if !i.cargo_bin {
        return out;
    }
    out.words = vec![
        w("--ro-bind"),
        w(i.toolchain),
        w(i.toolchain),
        w("--ro-bind"),
        format!("{}/cargo/bin", i.toolchain),
        format!("{}/.cargo/bin", i.home),
    ];
    if i.rustup {
        let rustup = format!("{}/cargo/bin/rustup", i.toolchain);
        out.rustup_shim = Some(shim_text(
            "#!/bin/bash",
            &[
                &[("skein_rustup", &rustup)],
                &[
                    ("skein_missing", missing),
                    ("skein_missing_at", toolchain_at(missing)),
                    ("skein_channel", &channel),
                    ("skein_tree", i.tree),
                ],
                &[("skein_area_tc", &area_tc)],
            ],
            rustup_body,
        ));
        out.words.extend([
            w("--ro-bind-fd"),
            i.rustup_fd.to_string(),
            format!("{}/.cargo/bin/rustup", i.home),
        ]);
    }
    let repo = if pinned == default { "" } else { pinned };
    let repo_at = toolchain_at(repo);
    let mut default_at = toolchain_at(default).to_string();
    if default.is_empty() && !repo.is_empty() {
        default_at = stable.cloned().unwrap_or_else(|| repo_at.to_string());
    }
    if !area_tc.is_empty() || (default.is_empty() && repo.is_empty()) || !i.rustup_home {
        return out;
    }
    out.settings = Some(format!(
        "version = \"12\"\ndefault_toolchain = \"{default_at}\"\nprofile = \"minimal\"\n\n[overrides]\n"
    ));
    let rh = format!("{}/.rustup", i.home);
    let tcs = format!("{rh}/toolchains");
    out.words.extend([
        w("--tmpfs"),
        rh.clone(),
        w("--dir"),
        format!("{rh}/update-hashes"),
        w("--dir"),
        tcs.clone(),
    ]);
    let from_depot = |name: &str| format!("{}/rust-toolchain/{name}", i.depot);
    if !default.is_empty() {
        if default_at != repo_at {
            out.words.extend([
                w("--ro-bind"),
                from_depot(default),
                format!("{tcs}/{default_at}"),
            ]);
        }
        if default_at.starts_with("1.") {
            let triple = default_at
                .split_once('-')
                .map_or(default_at.as_str(), |(_, t)| t);
            out.words.extend([
                w("--ro-bind"),
                from_depot(default),
                format!("{tcs}/stable-{triple}"),
            ]);
        }
    } else {
        let fit = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        for tc in i.toolchains {
            if tc == repo_at || tc.starts_with('.') || !tc.chars().all(fit) {
                continue;
            }
            out.words.extend([
                w("--ro-bind"),
                format!("{}/rustup/toolchains/{tc}", i.toolchain),
                format!("{tcs}/{tc}"),
            ]);
        }
    }
    if !repo.is_empty() {
        out.words
            .extend([w("--ro-bind"), from_depot(repo), format!("{tcs}/{repo_at}")]);
    }
    out.words.extend([
        w("--ro-bind-fd"),
        i.settings_fd.to_string(),
        format!("{rh}/settings.toml"),
        w("--remount-ro"),
        rh,
    ]);
    out
}

/// What a wrapped command's shim is put over: `real`, where the sandbox's command resolves, and
/// `runs`, what the shim runs in its place, kept at `<root>/bin/<name>.real`. Both bound: the
/// shim from `shim_fd` over `real`.
pub fn wrapped(root: &str, name: &str, real: Option<(&str, &str)>, shim_fd: i32) -> Vec<String> {
    real.map(|(real, runs)| {
        vec![
            "--ro-bind".into(),
            runs.to_string(),
            format!("{root}/bin/{name}.real"),
            "--ro-bind-fd".into(),
            shim_fd.to_string(),
            real.to_string(),
        ]
    })
    .unwrap_or_default()
}

/// What `gh` runs behind its shim: the sandbox's, or, when that is already a skein shim (a box
/// started inside a box), the command its `skein_gh=` line names, if that is a file. `head` is
/// the first two lines of `real`.
pub fn gh_runs(real: &str, head: &str, is_file: impl Fn(&str) -> bool) -> String {
    let inner: Vec<String> = head
        .lines()
        .take(2)
        .filter_map(|l| {
            l.replace('\0', "")
                .strip_prefix("skein_gh=")
                .map(str::to_string)
        })
        .collect();
    let inner = inner.join("\n");
    if !inner.is_empty() && is_file(&inner) {
        inner
    } else {
        real.to_string()
    }
}

/// The `gh` shim's text.
pub fn gh_shim(root: &str, fleet_root: &str, own_repo: &str, body: &str) -> String {
    shim_text(
        "#!/bin/sh",
        &[
            &[("skein_gh", &format!("{root}/bin/gh.real"))],
            &[(
                "skein_gh_helper",
                &format!("{fleet_root}/.skein/git-credential-skein"),
            )],
            &[("skein_gh_own", own_repo)],
        ],
        body,
    )
}

/// The `git` shim's text.
pub fn git_shim(
    box_name: &str,
    launcher: &str,
    root: &str,
    fleet_name: &str,
    body: &str,
) -> String {
    shim_text(
        "#!/bin/sh",
        &[
            &[("skein_box", box_name)],
            &[("skein_launcher", launcher)],
            &[("skein_git", &format!("{root}/bin/git.real"))],
            &[("skein_fleet", fleet_name)],
        ],
        body,
    )
}

/// The `docker` shim's text.
pub fn docker_shim(box_name: &str, root: &str, fleet_root: &str, body: &str) -> String {
    shim_text(
        "#!/bin/sh",
        &[
            &[("skein_box", box_name)],
            &[("skein_docker", &format!("{root}/bin/docker.real"))],
            &[("skein_fleet", fleet_root)],
        ],
        body,
    )
}

/// The ssh-agent cover: an empty file of the box's own, from `fd`, over the sandbox's agent socket,
/// when there is one (`sock` set and a socket), so a box has no agent to ask.
pub fn ssh_agent(sock: Option<&str>, fd: i32) -> Vec<String> {
    sock.map(|s| vec!["--ro-bind-fd".into(), fd.to_string(), s.to_string()])
        .unwrap_or_default()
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
            .position(|l| l.trim() == first.trim())
            .unwrap_or_else(|| panic!("the launcher has no line {first:?}"));
        let to = from
            + lines[from..]
                .iter()
                .position(|l| l.trim() == last.trim())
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
            let out = std::process::Command::new(bash)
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

    /// The launcher's `open_new`, `land_new` and `drop_new` replaced: each file a block writes
    /// opened at `$OUT/<name>` on a descriptor fixed by its name, so its words can be compared.
    const STUB_WRITES: &str = r#"open_new() {
  case "$2" in
    rustup) new_fd=20 ;; rustup-settings.toml) new_fd=21 ;; gh) new_fd=22 ;; git) new_fd=23 ;;
    docker) new_fd=24 ;; no-ssh-agent) new_fd=25 ;; *) new_fd=26 ;;
  esac
  eval "exec $new_fd>\"\$OUT/\$2\""
}
land_new() { :; }
drop_new() { :; }"#;

    /// A directory's names in the launcher's glob order under `LC_ALL=C`: `*` sorted, then
    /// `.[!.]*` sorted.
    fn glob_ls(dir: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        let (dot, plain): (Vec<String>, Vec<String>) =
            names.into_iter().partition(|n| n.starts_with('.'));
        let dot = dot
            .into_iter()
            .filter(|n| n.len() >= 2 && !n[1..].starts_with('.'));
        plain.into_iter().chain(dot).collect()
    }

    /// What `bash` reads back for `names` from a shim's first `lines` lines.
    fn read_back(text: &str, lines: usize, names: &[&str]) -> Vec<String> {
        let head: Vec<&str> = text.lines().take(lines).collect();
        let print: Vec<String> = names.iter().map(|n| format!("\"${n}\"")).collect();
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!(
                "{}\nprintf '%s\\0' {}",
                head.join("\n"),
                print.join(" ")
            ))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
            .split(|b| *b == 0)
            .take(names.len())
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect()
    }

    /// A shim's text after its first `lines` lines.
    fn body_of(text: &str, lines: usize) -> String {
        text.splitn(lines + 1, '\n')
            .nth(lines)
            .unwrap_or("")
            .to_string()
    }

    fn symlink(to: impl AsRef<Path>, at: impl AsRef<Path>) {
        std::fs::create_dir_all(at.as_ref().parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, at).unwrap();
    }

    fn touch(at: impl AsRef<Path>) {
        std::fs::create_dir_all(at.as_ref().parent().unwrap()).unwrap();
        std::fs::write(at, "").unwrap();
    }

    /// **The tools area, `~/.skein-bin`, the depot and the agent CLI's npm prefix are the
    /// launcher's binds, word for word** (SKEIN-1518, slice 9 step 4 groundwork).
    ///
    /// The launcher's block from `repo_tools=""` to `unset SKEIN_NPM_PREFIX` is run over a fixture
    /// npm prefix that has every kind of entry the block sorts — the managed command and package,
    /// others beside them, a scoped package, dot files, a `..` name the glob skips, a dangling
    /// link — and a depot whose CLI entry links its command, under `LC_ALL=C` so its globs sort as
    /// [`glob_ls`] does. Four cases: everything held and a CLI from the depot; nothing held, no
    /// depot, no CLI; a version with no depot entry for it, on the prefix bound already; a prefix
    /// that is not there.
    ///
    /// What makes it fail: a managed command or package shared from the sandbox as well as bound
    /// from the depot, a dot file or a scoped package missed, the prefix not made read-only, or a
    /// prefix bound twice.
    #[test]
    fn the_tools_depot_and_agent_cli_binds_are_the_launchers_word_for_word() {
        let block = lift(r#"repo_tools="""#, "unset SKEIN_NPM_PREFIX");
        assert!(block.contains(r#"skein_clis=("claude @anthropic-ai/claude-code claude")"#));
        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        let entry = "2.1.0-abc";
        for n in 0..4 {
            let at = |rel: &str| {
                base.join(format!("{n}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (home, root, prefix) = (at("home"), at("boxes/web-main"), at("npm-global"));
            std::fs::create_dir_all(&root).unwrap();
            let fleet = if n == 1 {
                touch(at("fleet-is-a-file"));
                at("fleet-is-a-file")
            } else {
                at("fleet")
            };
            let depot = format!("{fleet}/.skein/depot");
            if n != 3 {
                for rel in [
                    "bin/claude",
                    "bin/npm",
                    "bin/.hidden",
                    "bin/..odd",
                    "lib/node_modules/@anthropic-ai/claude-code/cli.js",
                    "lib/node_modules/@anthropic-ai/sdk/index.js",
                    "lib/node_modules/@anthropic-ai/.dot",
                    "lib/node_modules/npm/index.js",
                    "lib/node_modules/.package-lock.json",
                    "lib/libfoo.so",
                    "etc/npmrc",
                    ".npmrc",
                    ".skein-sandbox/x",
                ] {
                    touch(format!("{prefix}/{rel}"));
                }
                symlink("nowhere", format!("{prefix}/dangling"));
            }
            if n == 0 {
                symlink(
                    "../lib/node_modules/@anthropic-ai/claude-code/cli.js",
                    format!("{depot}/agent-cli/{entry}/bin/claude"),
                );
            }
            let versions = if n == 1 {
                String::new()
            } else {
                format!("rust=1.85.0 claude={entry}")
            };
            let default = if n == 2 {
                prefix.clone()
            } else {
                at("not-the-prefix")
            };
            let script = format!(
                "{}\n{}",
                lift("box_version() {", "}"),
                block.replace("/usr/local/share/npm-global", &default)
            );
            let launcher = run(
                &script,
                &[
                    ("LC_ALL", "C"),
                    ("HOME", &home),
                    ("root", &root),
                    ("tools_at", if n == 0 { "/proc/self/fd/15" } else { "" }),
                    ("skeinbin_at", if n == 0 { "/proc/self/fd/16" } else { "" }),
                    ("SKEIN_FLEET_ROOT", &fleet),
                    ("SKEIN_NPM_PREFIX", &prefix),
                    ("SKEIN_BOX_VERSIONS", &versions),
                ],
            )
            .unwrap();

            let made = Path::new(&depot).is_dir().then_some(depot.as_str());
            let rows = cli_rows(&versions, &depot, |p| {
                std::fs::read_link(p)
                    .ok()
                    .map(|l| l.to_string_lossy().into_owned())
            });
            assert_eq!(rows.is_empty(), n != 0, "case {n}: {rows:?}");
            let built = [
                tools_area(&home, (n == 0).then_some(15)),
                skein_bin(&home, (n == 0).then_some(16)),
                shared_dir(made),
                agent_cli(
                    &prefix,
                    Path::new(&prefix).is_dir(),
                    prefix == default,
                    &depot,
                    &rows,
                    glob_ls,
                ),
            ]
            .concat();
            assert_eq!(
                built, launcher,
                "case {n}: the binds built are not the launcher's"
            );
            if n == 0 {
                assert!(
                    launcher.len() > 40,
                    "case 0 shared too little to prove much: {launcher:?}"
                );
            }
        }
    }

    /// **The Rust toolchain section and the browsers are the launcher's, its binds and the two
    /// files it writes** (SKEIN-1518, slice 9 step 4 groundwork).
    ///
    /// The launcher's block from `toolchain=` to `unset browsers` (with its `box_version`) is run
    /// over a fixture fleet toolchain — a `stable-` and a `1.` toolchain, a nightly, a name the
    /// launcher will not bind, a link it must not follow — for six cases of a box's versions: a
    /// default alone; a default, a pinned repo toolchain and a missing one; a pinned one alone; a
    /// tools area with a default and with none; no toolchain at all. The words must be equal with
    /// the descriptors fixed by name, the `rustup` shim must read back the same values and carry
    /// `rustup-shim.sh` unchanged, and `settings.toml` must be the same bytes.
    ///
    /// What makes it fail: a toolchain bound twice or under the wrong name, the `stable-` alias of
    /// a `1.` default missed, a link followed, the missing channel cut at the wrong length, or a
    /// `.rustup` built where the tools area holds the toolchain.
    #[test]
    fn the_rust_toolchain_and_browser_binds_are_the_launchers() {
        let block = lift(
            r#"toolchain="${SKEIN_FLEET_ROOT:-/boxes}/.skein/toolchain""#,
            "unset browsers",
        );
        let funcs = format!("{STUB_WRITES}\n{}", lift("box_version() {", "}"));
        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        let kit = base.join("kit");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(
            kit.join("rustup-shim.sh"),
            super::super::kit::RUSTUP_SHIM_SH,
        )
        .unwrap();
        let triple = "x86_64-unknown-linux-gnu";
        let cases = [
            (format!("rust=1.85.0-{triple}"), false, true),
            (
                format!(
                    "rust=1.85.0-{triple} rust-repo=nightly-2026-01-01-{triple} \
                     rust-repo-missing=nightly-2026-02-03-{triple}+abc"
                ),
                false,
                true,
            ),
            (
                format!("rust-repo=1.80.0-{triple}@x rust-repo-missing=beta-2026-01-02-{triple}"),
                false,
                true,
            ),
            (
                format!("rust=1.85.0-{triple} rust-repo-missing=1.70.0-{triple}"),
                true,
                true,
            ),
            (String::new(), true, true),
            (format!("rust=1.85.0-{triple}"), false, false),
        ];
        for (n, (versions, tools, toolchain_there)) in cases.iter().enumerate() {
            let at = |rel: &str| {
                base.join(format!("{n}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (home, home_at, out, fleet) = (at("home"), at("home-held"), at("out"), at("fleet"));
            for d in [&home_at, &out] {
                std::fs::create_dir_all(d).unwrap();
            }
            let toolchain = format!("{fleet}/.skein/toolchain");
            let tcs = format!("{toolchain}/rustup/toolchains");
            if *toolchain_there {
                touch(format!("{toolchain}/cargo/bin/cargo"));
                touch(format!("{toolchain}/cargo/bin/rustup"));
                for tc in [
                    format!("1.80.0-{triple}"),
                    format!("nightly-2026-01-01-{triple}"),
                    format!("stable-{triple}"),
                    "we ird".into(),
                    ".hidden".into(),
                ] {
                    std::fs::create_dir_all(format!("{tcs}/{tc}")).unwrap();
                }
                symlink(format!("{tcs}/stable-{triple}"), format!("{tcs}/linked"));
            }
            let repo_tools = if *tools {
                format!("{home}/.repo-tools")
            } else {
                String::new()
            };
            let tree = at("boxes/web-main/tree");
            let launcher = run(
                &format!("{funcs}\n{block}"),
                &[
                    ("LC_ALL", "C"),
                    ("HOME", &home),
                    ("home_at", &home_at),
                    ("repo_tools", &repo_tools),
                    ("depot", &format!("{fleet}/.skein/depot")),
                    ("tree", &tree),
                    ("bin_at", &at("bin")),
                    ("launcher_dir", &kit.to_string_lossy()),
                    ("OUT", &out),
                    ("SKEIN_FLEET_ROOT", &fleet),
                    ("SKEIN_BOX_VERSIONS", versions),
                ],
            )
            .unwrap();

            let mut toolchains: Vec<String> = glob_ls(&tcs)
                .into_iter()
                .filter(|t| !t.starts_with('.'))
                .filter(|t| {
                    std::fs::symlink_metadata(format!("{tcs}/{t}")).is_ok_and(|m| m.is_dir())
                })
                .collect();
            toolchains.sort();
            let input = RustIn {
                home: &home,
                toolchain: &toolchain,
                depot: &format!("{fleet}/.skein/depot"),
                repo_tools: tools.then_some(repo_tools.as_str()),
                versions,
                tree: &tree,
                cargo_bin: Path::new(&format!("{toolchain}/cargo/bin")).is_dir(),
                rustup: Path::new(&format!("{toolchain}/cargo/bin/rustup")).is_file(),
                toolchains: &toolchains,
                rustup_home: std::fs::symlink_metadata(format!("{home_at}/.rustup"))
                    .is_ok_and(|m| m.is_dir()),
                rustup_fd: 20,
                settings_fd: 21,
            };
            let built = rust(&input, super::super::kit::RUSTUP_SHIM_SH);
            let browsers = format!("{fleet}/.skein/browsers");
            let words = [built.words.clone(), shared_dir(Some(&browsers))].concat();
            assert_eq!(
                words, launcher,
                "case {n} {versions:?}: the binds built are not the launcher's"
            );

            let written = |name: &str| std::fs::read_to_string(format!("{out}/{name}")).ok();
            assert_eq!(built.settings, written("rustup-settings.toml"), "case {n}");
            match (&built.rustup_shim, written("rustup")) {
                (Some(ours), Some(theirs)) => {
                    let names = [
                        "skein_rustup",
                        "skein_missing",
                        "skein_missing_at",
                        "skein_channel",
                        "skein_tree",
                        "skein_area_tc",
                    ];
                    assert_eq!(
                        read_back(ours, 4, &names),
                        read_back(&theirs, 4, &names),
                        "case {n}"
                    );
                    assert_eq!(body_of(ours, 4), body_of(&theirs, 4));
                    assert_eq!(body_of(ours, 4), super::super::kit::RUSTUP_SHIM_SH);
                }
                (None, None) => {}
                (ours, theirs) => panic!("case {n}: built {ours:?}, the launcher wrote {theirs:?}"),
            }
        }
    }

    /// **The `gh`, `git` and `docker` shims and the ssh-agent cover are the launcher's, their binds
    /// and their text** (SKEIN-1518, slice 9 step 4 groundwork).
    ///
    /// The four blocks are lifted from the launcher and run with a `PATH` of stand-ins: each
    /// command behind a link it must resolve, `gh` itself a skein shim whose `skein_gh=` names the
    /// command to run, an agent socket that is there, and `$0` a launcher path with a space and a
    /// quote. Then again with none of them. The words must be equal with the descriptors fixed by
    /// name, and each shim must read back the same values and carry its static script unchanged.
    ///
    /// What makes it fail: a shim bound over the link rather than what it resolves to, `gh` kept
    /// at the shim rather than what it runs, the agent socket bound when there is none, or a value
    /// the shell reads back differently.
    #[test]
    fn the_command_shims_and_the_agent_cover_are_the_launchers() {
        let block = [
            lift(
                r#"gh_real=$(command -v gh 2>/dev/null || true)"#,
                "unset gh_real gh_exec",
            ),
            lift(
                r#"if open_new "$root" no-ssh-agent && land_new =rw keep 2>/dev/null; then"#,
                "unset SSH_AUTH_SOCK",
            ),
            lift(r#"if [ -z "${skein_launcher-}" ]; then"#, "unset git_real"),
            lift(
                r#"docker_real=$(command -v docker 2>/dev/null || true)"#,
                "unset docker_real",
            ),
        ]
        .join("\n");
        let dir = crate::testutil::tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let kit = base.join("kit");
        std::fs::create_dir_all(&kit).unwrap();
        for (name, body) in [
            ("gh-shim.sh", super::super::kit::GH_SHIM_SH),
            ("git-shim.sh", super::super::kit::GIT_SHIM_SH),
            ("docker-shim.sh", super::super::kit::DOCKER_SHIM_SH),
        ] {
            std::fs::write(kit.join(name), body).unwrap();
        }
        let launcher = base.join("a box's launcher.sh");
        touch(&launcher);
        let launcher = launcher.to_string_lossy().into_owned();
        let bash = ["/usr/bin/bash", "/bin/bash"]
            .into_iter()
            .find(|p| Path::new(p).exists())
            .expect("bash is installed");
        let mut _listener = None;

        for there in [true, false] {
            let at = |rel: &str| {
                base.join(format!("{there}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (bin, real, out, root) = (at("path"), at("real"), at("out"), at("boxes/web-main"));
            std::fs::create_dir_all(&out).unwrap();
            std::fs::create_dir_all(&bin).unwrap();
            for tool in ["readlink", "head", "tr", "sed", "cat"] {
                let found = ["/usr/bin", "/bin"]
                    .iter()
                    .map(|d| Path::new(d).join(tool))
                    .find(|p| p.exists())
                    .expect("the coreutils are installed");
                symlink(found, format!("{bin}/{tool}"));
            }
            let mut env: Vec<(&str, String)> = vec![
                ("PATH", bin.clone()),
                ("OUT", out.clone()),
                ("box", "web-main".into()),
                ("root", root.clone()),
                ("bin_at", at("held-bin")),
                ("launcher_dir", kit.to_string_lossy().into_owned()),
                ("SKEIN_FLEET_ROOT", at("fleet")),
                ("SKEIN_BOX_REPO", "acme/web app".into()),
                ("SKEIN_FLEET_NAME", "o'fleet".into()),
            ];
            let sock = at("agent.sock");
            if there {
                std::fs::write(format!("{real}-inner-gh"), "#!/bin/sh\n").ok();
                touch(format!("{real}/gh-inner"));
                std::fs::write(
                    format!("{real}/gh"),
                    format!("#!/bin/sh\nskein_gh={real}/gh-inner\n"),
                )
                .unwrap();
                touch(format!("{real}/git"));
                touch(format!("{real}/docker"));
                for tool in ["gh", "git", "docker"] {
                    symlink(format!("{real}/{tool}"), format!("{bin}/{tool}"));
                }
                _listener = Some(std::os::unix::net::UnixListener::bind(&sock).unwrap());
                env.push(("SSH_AUTH_SOCK", sock.clone()));
            }
            let script = format!(
                "set -u\nbinds=()\n{STUB_WRITES}\n{block}\nprintf '%s\\0' \"${{binds[@]}}\""
            );
            let ran = std::process::Command::new(bash)
                .arg("-c")
                .arg(&script)
                .arg(&launcher)
                .env_clear()
                .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
                .output()
                .unwrap();
            assert!(
                ran.status.success(),
                "{}",
                String::from_utf8_lossy(&ran.stderr)
            );
            let words: Vec<String> = ran
                .stdout
                .split(|b| *b == 0)
                .filter(|w| !w.is_empty())
                .map(|w| String::from_utf8_lossy(w).into_owned())
                .collect();

            let resolved = |tool: &str| there.then(|| format!("{real}/{tool}"));
            let gh_real = resolved("gh");
            let gh = gh_real.as_deref().map(|r| {
                let head = std::fs::read_to_string(r).unwrap();
                (r, gh_runs(r, &head, |p| Path::new(p).is_file()))
            });
            let (git_real, docker_real) = (resolved("git"), resolved("docker"));
            let built = [
                wrapped(
                    &root,
                    "gh",
                    gh.as_ref().map(|(r, runs)| (*r, runs.as_str())),
                    22,
                ),
                ssh_agent(there.then_some(sock.as_str()), 25),
                wrapped(&root, "git", git_real.as_deref().map(|r| (r, r)), 23),
                wrapped(&root, "docker", docker_real.as_deref().map(|r| (r, r)), 24),
            ]
            .concat();
            assert_eq!(built, words, "with the commands there: {there}");
            if there {
                assert_eq!(gh.as_ref().unwrap().1, format!("{real}/gh-inner"));
            }

            let written = |name: &str| std::fs::read_to_string(format!("{out}/{name}")).ok();
            let fleet = at("fleet");
            let shims = [
                (
                    "gh",
                    gh_shim(&root, &fleet, "acme/web app", super::super::kit::GH_SHIM_SH),
                    vec!["skein_gh", "skein_gh_helper", "skein_gh_own"],
                    super::super::kit::GH_SHIM_SH,
                ),
                (
                    "git",
                    git_shim(
                        "web-main",
                        &launcher,
                        &root,
                        "o'fleet",
                        super::super::kit::GIT_SHIM_SH,
                    ),
                    vec!["skein_box", "skein_launcher", "skein_git", "skein_fleet"],
                    super::super::kit::GIT_SHIM_SH,
                ),
                (
                    "docker",
                    docker_shim("web-main", &root, &fleet, super::super::kit::DOCKER_SHIM_SH),
                    vec!["skein_box", "skein_docker", "skein_fleet"],
                    super::super::kit::DOCKER_SHIM_SH,
                ),
            ];
            for (name, ours, names, body) in shims {
                let Some(theirs) = written(name) else {
                    assert!(!there, "the launcher wrote no {name} shim");
                    continue;
                };
                let lines = names.len() + 1;
                assert_eq!(
                    read_back(&ours, lines, &names),
                    read_back(&theirs, lines, &names),
                    "{name}"
                );
                assert_eq!(body_of(&ours, lines), body_of(&theirs, lines), "{name}");
                assert_eq!(body_of(&ours, lines), body, "{name}");
            }
        }
    }
}
