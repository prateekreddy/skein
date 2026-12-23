//! **What a box's session has set for its tools, and so what a crossing into the box takes from
//! it**: one list, [`SESSION_NAMES`]. `skein box-start --session` (`fleet::boxsession`) sets each
//! name before the box's tmux server starts, and [`as_the_session_holds`](super::crossing) reads
//! the same names back from that server's environment for every crossing, so a tool found one way
//! is found the other (SKEIN-1354, SKEIN-1371, SKEIN-1518).
//!
//! A crossing takes the session's value, or none, so a name the session has only on a condition
//! (the toolchain, the repo's area, a kind of repo) reaches a crossing exactly when the session
//! holds it.
//!
//! **Never on this list**: `PATH`, `HOME`, and every name the `env`, `nsenter` or `bash` a crossing
//! runs at fleet scope in front of its hop would read (`LD_*`, `BASH_ENV`, `ENV`, `IFS`,
//! `SHELLOPTS`, `BASHOPTS`). The value is the box's session's, which a box can influence.
//! [`session_list_is_safe`] stops the build if one is added. The session's `PATH` is
//! [`super::box_path`], which `Place::wrap` builds again past the hop.
//!
//! **And not these, which the start sets on the box outside this list**: `SKEIN_BOX` and
//! `SANDBOX_VM_ID` (which box this is has to be what skein recorded, not what a process in the box
//! holds, or a crossing would file its signals under a name the box chose: `Place::wrap` sets both
//! from the placement), and `SKEIN_IN_BOX` (`Place::enter` sets it on the exec, so it holds when the
//! session's environment cannot be read; `apiauth` reads it).

/// What a session's values are worked out from, as the box sees its paths.
pub struct SessionOf<'a> {
    /// The box's `$HOME`.
    pub home: &'a str,
    /// The box's checkout.
    pub tree: &'a str,
    pub fleet_root: &'a str,
    /// The repo's tools area in the box (`~/.repo-tools`), empty for a box given none.
    pub tools: &'a str,
    /// Whether [`Self::tools`] is a directory there.
    pub area: bool,
    /// The repo's kinds, whole words with a space between (`fleet::boxstart::repo_kinds`).
    pub kinds: &'a str,
    /// The rustup home the start's mounts gave the box, or empty.
    pub rustup_home: &'a str,
    /// Whether the fleet has a shared toolchain at [`Self::fleet_toolchain`].
    pub toolchain: bool,
}

impl SessionOf<'_> {
    /// The rustup home of the fleet's shared toolchain, which bootstrap fills.
    pub fn fleet_toolchain(&self) -> String {
        format!("{}/.skein/toolchain/rustup", self.fleet_root)
    }

    /// `path` in the area, for a box that has one.
    fn area(&self, path: &str) -> Option<String> {
        self.area.then(|| format!("{}/{path}", self.tools))
    }

    /// [`Self::area`], for a repo of this kind only.
    fn of_kind(&self, kind: &str, path: &str) -> Option<String> {
        self.is_kind(kind).then(|| self.area(path)).flatten()
    }

    fn is_kind(&self, kind: &str) -> bool {
        self.area && self.kinds.split(' ').any(|k| k == kind)
    }

    /// Whether the rustup home is the area's own, which its boxes write.
    fn rustup_in_area(&self) -> bool {
        self.rustup_home == format!("{}/rustup", self.tools)
    }

    /// The pnpm store: this box's own, in its root beside the checkout.
    fn pnpm_store(&self) -> Option<String> {
        let root = self.tree.rsplit_once('/').map_or(self.tree, |(r, _)| r);
        self.is_kind("node").then(|| format!("{root}/pnpm-store"))
    }

    fn cargo_home(&self) -> Option<String> {
        let own = match self.rustup_home.is_empty() {
            true => self.toolchain,
            false => !self.rustup_in_area(),
        };
        self.of_kind("rust", "cache/cargo")
            .or_else(|| own.then(|| format!("{}/.cargo", self.home)))
    }

    fn cargo_install_root(&self) -> Option<String> {
        let own = self.rustup_home.is_empty() || !self.rustup_in_area();
        self.area("tools")
            .or_else(|| own.then(|| format!("{}/.local", self.home)))
    }

    fn rustup(&self) -> Option<String> {
        match self.rustup_home.is_empty() {
            false => Some(self.rustup_home.to_string()),
            true => self.toolchain.then(|| self.fleet_toolchain()),
        }
    }
}

/// One name of [`SESSION_NAMES`].
pub struct SessionName {
    pub name: &'static str,
    /// Whether it points a tool at the repo's area, its caches or what it installs there.
    pub cache: bool,
    /// The value the session is given, or `None` to leave what the box was started with: nothing,
    /// for all but the names [`held`] lists and `NPM_CONFIG_PREFIX`, which a box may inherit.
    pub value: fn(&SessionOf) -> Option<String>,
}

/// A name the start already set on the box, or left as it was inherited, listed for crossings.
const fn held(name: &'static str) -> SessionName {
    SessionName {
        name,
        cache: false,
        value: |_| None,
    }
}

const fn set(name: &'static str, value: fn(&SessionOf) -> Option<String>) -> SessionName {
    SessionName {
        name,
        cache: false,
        value,
    }
}

const fn cache(name: &'static str, value: fn(&SessionOf) -> Option<String>) -> SessionName {
    SessionName {
        name,
        cache: true,
        value,
    }
}

/// **Every name the session has for the box's tools** (SKEIN-1371). See the module's own words for
/// what may not be on it.
pub const SESSION_NAMES: &[SessionName] = &[
    // The agent CLI does not update itself in a box; skein updates it for every box at once. The
    // npm prefix is read-only in a box (SKEIN-968), so a background update could only fail, and
    // Claude Code shows those failures. The first stops the unasked-for write; the second turns a
    // hand-typed `claude update` into one clear refusal. Neither hides that a version is behind.
    set("DISABLE_AUTOUPDATER", |_| Some("1".into())),
    set("DISABLE_UPDATES", |_| Some("1".into())),
    // How the box reaches GitHub (SKEIN-1644), set by `fleet::boxgithub::route`. Without them git
    // in a crossing had no token and went through the sandbox's proxy, which never sees the box's.
    held("SKEIN_GIT_TOKENS"),
    held("NO_PROXY"),
    held("no_proxy"),
    // The GitHub broker's (SKEIN-2002), set only for a box that goes through it: a crossing is
    // known by the same key and trusts the same CA bundle.
    held("HTTPS_PROXY"),
    held("https_proxy"),
    held("GIT_SSL_CAINFO"),
    held("SSL_CERT_FILE"),
    held("CURL_CA_BUNDLE"),
    held("REQUESTS_CA_BUNDLE"),
    held("NODE_EXTRA_CA_CERTS"),
    held("NODE_USE_ENV_PROXY"),
    // Where the host writes for this box, and where its agent keeps model scratch (SKEIN-1663):
    // without the first, `skein-job`, the hooks and the mailbox in a crossing had no state to read;
    // without the second an agent run through one put its scratch at the CLI's `/tmp` path. A box
    // whose spec had no home to put scratch under has no `CLAUDE_CODE_TMPDIR`, and neither have its
    // crossings.
    held("SKEIN_STATE"),
    held("CLAUDE_CODE_TMPDIR"),
    // The Rust toolchain: the read-only home the start put together (SKEIN-1372), the area's own
    // (SKEIN-1431, "which home wins" in `fleet::binds`), or the fleet's shared one (SKEIN-1337).
    // Auto-install is off for the first two, so a toolchain that is missing is said to be, where an
    // install would fail on a read-only root or run without the repo's lock.
    set("RUSTUP_HOME", |s| s.rustup()),
    set("RUSTUP_AUTO_INSTALL", |s| {
        (!s.rustup_home.is_empty()).then(|| "0".into())
    }),
    // cargo shares its whole home in a rust repo and not only registry and git, because its
    // download lock is a file of `CARGO_HOME`: with the lock per box, two boxes fetching one git
    // dependency at once failed (SKEIN-1350). The toolchain's commands stay on the PATH from
    // `~/.cargo/bin`.
    cache("CARGO_HOME", |s| s.cargo_home()),
    // `cargo install` writes into `CARGO_HOME/bin` by default, which can be the read-only
    // toolchain's (SKEIN-1349, SKEIN-1897), so it is the area's, or `~/.local`, first on the PATH.
    cache("CARGO_INSTALL_ROOT", |s| s.cargo_install_root()),
    // Where the tool managers install, for every repo that has an area (SKEIN-1431): what an agent
    // installs lasts across restarts and reaches the repo's other boxes. The area's `tools/bin` is
    // on `place::box_path`.
    cache("SKEIN_REPO_TOOLS", |s| s.area.then(|| s.tools.to_string())),
    cache("NPM_CONFIG_PREFIX", |s| s.area("tools")),
    cache("PNPM_HOME", |s| s.area("pnpm")),
    cache("pnpm_config_global_bin_dir", |s| s.area("tools/bin")),
    cache("NVM_DIR", |s| s.area("nvm")),
    cache("FNM_DIR", |s| s.area("fnm")),
    cache("VOLTA_HOME", |s| s.area("volta")),
    cache("UV_PYTHON_INSTALL_DIR", |s| s.area("uv/python")),
    cache("UV_TOOL_DIR", |s| s.area("uv/tools")),
    cache("UV_TOOL_BIN_DIR", |s| s.area("tools/bin")),
    cache("PIPX_HOME", |s| s.area("pipx")),
    cache("PIPX_BIN_DIR", |s| s.area("tools/bin")),
    cache("PYENV_ROOT", |s| s.area("pyenv")),
    cache("GOBIN", |s| s.area("tools/bin")),
    cache("MISE_DATA_DIR", |s| s.area("mise")),
    // The download caches, by the repo's kinds (SKEIN-1373). A kind the repo lacks has its names
    // left unset, so a tool that runs anyway uses the box's own default, counted against that box.
    //
    // pnpm's store is the box's own, because pnpm builds `node_modules` by hard links and one cannot
    // cross from the area's mount to the checkout's (SKEIN-1429). uv copies from its cache for the
    // same reason, and is told to, or it warns at every install.
    cache("npm_config_cache", |s| s.of_kind("node", "cache/npm")),
    cache("npm_config_store_dir", |s| s.pnpm_store()),
    cache("pnpm_config_store_dir", |s| s.pnpm_store()),
    cache("PIP_CACHE_DIR", |s| s.of_kind("python", "cache/pip")),
    cache("UV_CACHE_DIR", |s| s.of_kind("python", "cache/uv")),
    cache("UV_LINK_MODE", |s| {
        s.is_kind("python").then(|| "copy".into())
    }),
    cache("GOPATH", |s| s.of_kind("go", "go")),
    // No compiler cache, and no `RUSTC_WRAPPER`, for any box (SKEIN-1373): sccache compiles in a
    // server that outlives the job that started it (SKEIN-1479), and keys each entry by the target
    // directory's path, so one box got no hits from another (SKEIN-1481).
    //
    // The box's own browsers directory, where the kit links the fleet's (SKEIN-1341). With GC on,
    // Playwright removes the links to browsers the projects here do not use.
    set("PLAYWRIGHT_BROWSERS_PATH", |s| {
        Some(format!("{}/.cache/ms-playwright", s.home))
    }),
    set("PLAYWRIGHT_SKIP_BROWSER_GC", |_| Some("1".into())),
];

/// Whether a crossing may take `name` from a box: not one its own programs act on at fleet scope.
const fn safe_to_take(name: &str) -> bool {
    const REFUSED: [&str; 7] = [
        "PATH",
        "HOME",
        "BASH_ENV",
        "ENV",
        "IFS",
        "SHELLOPTS",
        "BASHOPTS",
    ];
    let mut i = 0;
    while i < REFUSED.len() {
        if starts_with(name, REFUSED[i]) && name.len() == REFUSED[i].len() {
            return false;
        }
        i += 1;
    }
    !starts_with(name, "LD_")
}

const fn starts_with(name: &str, prefix: &str) -> bool {
    let (n, p) = (name.as_bytes(), prefix.as_bytes());
    if n.len() < p.len() {
        return false;
    }
    let mut i = 0;
    while i < p.len() {
        if n[i] != p[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether every name on [`SESSION_NAMES`] is [`safe_to_take`].
const fn session_list_is_safe() -> bool {
    let mut i = 0;
    while i < SESSION_NAMES.len() {
        if !safe_to_take(SESSION_NAMES[i].name) {
            return false;
        }
        i += 1;
    }
    true
}

const _: () = assert!(
    session_list_is_safe(),
    "SESSION_NAMES holds a name a crossing's own programs would act on at fleet scope"
);

/// What the session sets, name and value: the names of [`SESSION_NAMES`] that have one here.
pub fn session_env(of: &SessionOf) -> Vec<(&'static str, String)> {
    SESSION_NAMES
        .iter()
        .filter_map(|n| Some((n.name, (n.value)(of)?)))
        .collect()
}

/// Every name a crossing takes from the box's session for its tools.
pub fn session_exports() -> impl Iterator<Item = &'static str> {
    SESSION_NAMES.iter().map(|n| n.name)
}

/// The names of [`session_exports`] that point a tool at the repo's area.
pub fn session_cache_names() -> impl Iterator<Item = &'static str> {
    SESSION_NAMES.iter().filter(|n| n.cache).map(|n| n.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **What the session sets, for each shape of box, word for word.** The rows are the values the
    /// launcher's shell gave for the same inputs before it became this list (SKEIN-1518).
    ///
    /// What makes it fail: a tool pointed at another path; a kind's caches given to a repo that is
    /// not that kind; an area named that is not there; the toolchain's three homes taken in another
    /// order, or auto-install left on for a read-only one.
    #[test]
    fn a_session_is_given_its_tools_for_each_shape_of_box() {
        let bare = SessionOf {
            home: "/h",
            tree: "/b/web/tree",
            fleet_root: "/b",
            tools: "",
            area: false,
            kinds: "rust node python go",
            rustup_home: "",
            toolchain: false,
        };
        let always = [
            "DISABLE_AUTOUPDATER=1",
            "DISABLE_UPDATES=1",
            "PLAYWRIGHT_BROWSERS_PATH=/h/.cache/ms-playwright",
            "PLAYWRIGHT_SKIP_BROWSER_GC=1",
        ];
        let area = [
            "FNM_DIR=/t/fnm",
            "GOBIN=/t/tools/bin",
            "MISE_DATA_DIR=/t/mise",
            "NPM_CONFIG_PREFIX=/t/tools",
            "NVM_DIR=/t/nvm",
            "PIPX_BIN_DIR=/t/tools/bin",
            "PIPX_HOME=/t/pipx",
            "PNPM_HOME=/t/pnpm",
            "PYENV_ROOT=/t/pyenv",
            "SKEIN_REPO_TOOLS=/t",
            "UV_PYTHON_INSTALL_DIR=/t/uv/python",
            "UV_TOOL_BIN_DIR=/t/tools/bin",
            "UV_TOOL_DIR=/t/uv/tools",
            "VOLTA_HOME=/t/volta",
            "pnpm_config_global_bin_dir=/t/tools/bin",
            "CARGO_INSTALL_ROOT=/t/tools",
        ];
        let check = |what: &str, of: SessionOf, groups: &[&[&str]]| {
            let mut got: Vec<String> = session_env(&of)
                .iter()
                .map(|(n, v)| format!("{n}={v}"))
                .collect();
            let mut want: Vec<String> = groups.concat().iter().map(|s| s.to_string()).collect();
            got.sort();
            want.sort();
            assert_eq!(got, want, "{what}");
        };
        check(
            "no area and no toolchain",
            SessionOf { ..bare },
            &[&always, &["CARGO_INSTALL_ROOT=/h/.local"]],
        );
        check(
            "the fleet's shared toolchain",
            SessionOf {
                toolchain: true,
                ..bare
            },
            &[
                &always,
                &[
                    "RUSTUP_HOME=/b/.skein/toolchain/rustup",
                    "CARGO_HOME=/h/.cargo",
                    "CARGO_INSTALL_ROOT=/h/.local",
                ],
            ],
        );
        check(
            "the home the start put together, over the fleet's",
            SessionOf {
                toolchain: true,
                rustup_home: "/h/.rustup",
                ..bare
            },
            &[
                &always,
                &[
                    "RUSTUP_HOME=/h/.rustup",
                    "RUSTUP_AUTO_INSTALL=0",
                    "CARGO_HOME=/h/.cargo",
                    "CARGO_INSTALL_ROOT=/h/.local",
                ],
            ],
        );
        check(
            "an area of every kind, with its own rustup home",
            SessionOf {
                tools: "/t",
                area: true,
                rustup_home: "/t/rustup",
                ..bare
            },
            &[
                &always,
                &area,
                &[
                    "RUSTUP_HOME=/t/rustup",
                    "RUSTUP_AUTO_INSTALL=0",
                    "CARGO_HOME=/t/cache/cargo",
                    "npm_config_cache=/t/cache/npm",
                    "npm_config_store_dir=/b/web/pnpm-store",
                    "pnpm_config_store_dir=/b/web/pnpm-store",
                    "PIP_CACHE_DIR=/t/cache/pip",
                    "UV_CACHE_DIR=/t/cache/uv",
                    "UV_LINK_MODE=copy",
                    "GOPATH=/t/go",
                ],
            ],
        );
        check(
            "an area of a node repo, whose cargo stays the box's own",
            SessionOf {
                tools: "/t",
                area: true,
                kinds: "node",
                rustup_home: "/t/rustup",
                ..bare
            },
            &[
                &always,
                &area,
                &[
                    "RUSTUP_HOME=/t/rustup",
                    "RUSTUP_AUTO_INSTALL=0",
                    "npm_config_cache=/t/cache/npm",
                    "npm_config_store_dir=/b/web/pnpm-store",
                    "pnpm_config_store_dir=/b/web/pnpm-store",
                ],
            ],
        );
        check(
            "an area that is not there",
            SessionOf {
                tools: "/t",
                area: false,
                rustup_home: "/t/rustup",
                ..bare
            },
            &[&always, &["RUSTUP_HOME=/t/rustup", "RUSTUP_AUTO_INSTALL=0"]],
        );
    }

    /// **The names a crossing may never take from a box are refused, and nothing near them is.**
    ///
    /// What makes it fail: a name dropped from the refused list, a prefix matched as a whole name,
    /// or one name listed twice, which would let a second row overwrite the first's value.
    #[test]
    fn a_name_a_crossings_own_programs_act_on_cannot_be_listed() {
        for bad in [
            "PATH",
            "HOME",
            "BASH_ENV",
            "ENV",
            "IFS",
            "SHELLOPTS",
            "BASHOPTS",
            "LD_PRELOAD",
            "LD_LIBRARY_PATH",
        ] {
            assert!(!safe_to_take(bad), "{bad} may be taken from a box");
        }
        for good in ["PATHX", "CARGO_HOME", "NODE_USE_ENV_PROXY", "LDX"] {
            assert!(safe_to_take(good), "{good} is refused");
        }
        let names: Vec<&str> = session_exports().collect();
        for (at, name) in names.iter().enumerate() {
            assert!(!names[..at].contains(name), "{name} is listed twice");
        }
    }
}
