//! What a crossing carries into a box: the fixed PATHs on either side of the hop, and the
//! environment it keeps — the box's inherited list (`place::INHERITED_ENV`), the names the session
//! decides per box, every name the session block exports for the box's tools, and the shell that
//! takes those two from the session's own environment (SKEIN-1085, SKEIN-1095, SKEIN-1354, SKEIN-1371).

/// The PATH every fleet-scope script resolves against — root-owned directories and nothing else.
///
/// bash's own default for a non-login shell, which is the point: what a fleet-scope script needs
/// (`sudo`, `git`, `jq`, `python3`, `bwrap`, `apt-get`, `npm`, `cc`, `curl`, `nsenter`) lives in
/// `/usr/bin`, and the two directories a profile would put ahead of it are writable by every box.
/// See [`Place::shell`](super::Place::shell) for the whole of why.
pub(crate) const FLEET_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// The two user-writable directories a BOX's own PATH carries in front of [`FLEET_PATH`].
///
/// Not a profile's doing and not a guess — **read out of the environment of the processes a live
/// box is running**. Every process inside a box on this fleet carries, verbatim:
///
/// ```text
/// PATH=/home/agent/.local/bin:/usr/local/share/npm-global/bin:/usr/local/sbin:/usr/local/bin:\
/// /usr/sbin:/usr/bin:/sbin:/bin
/// ```
///
/// which is `$HOME/.local/bin`, then this, then `FLEET_PATH` exactly. This is the one that matters:
/// a box's launcher binds the rolled-out Claude Code from the depot at this prefix
/// (`fleet::versions`), so the `claude` a box runs is the one here unless something sits in front
/// of it in `~/.local/bin`. The header of `src/box-session.sh` says which copy and why.
///
/// **Neither of the two is writable from inside a box any more** (SKEIN-963, SKEIN-968), and the
/// name of this constant is why that had to be done twice. `~/.local` was the first entry of
/// `box-session.sh`'s `share_paths` and is a per-box copy-on-write overlay now; this second entry
/// was never under `$HOME` at all, so making `~/.local` private did not touch it — and it is the
/// one `which -a claude` answers with inside a real box. `box-session.sh` binds it `--ro-bind`.
/// This constant is unchanged: a crossing lands in the box's own mount namespace, so it inherits
/// both of those without having to know about either.
///
/// The PATH stays as it is because the ORDER is what a box depends on — the first `claude` on it
/// is the one the box runs — and the answer to "can a box change what that resolves to" is now a
/// mount rather than a path edit.
const BOX_PATH_HEAD: &str = "/usr/local/share/npm-global/bin";

/// The one profile a crossing into a box sources (SKEIN-1981): the system's, which a box cannot
/// write. A crossing sources none of the box's own, `Place::shell` says why.
pub const SYSTEM_PROFILE: &str = "/etc/profile";

/// The PATH a box runs on, built from the `home` in its placement — `Place::wrap` exports exactly
/// this, and exports it from here so there is only one of it.
///
/// **A second copy of this string is the bug, not the convenience.** Anything that asks what a box
/// resolves on its PATH, written from its own idea of what that PATH is, would be two lists inside
/// one binary — the shape SKEIN-678 caught in the mount
/// check, where the row and the thing it checked were built from different sets, and the row
/// reported healthy on the one fleet it existed to catch.
///
/// The third entry is the `bin` of the repo's tools area, which `box-session.sh` binds at
/// `~/.repo-tools` in every box of the repo (SKEIN-1431). It is after [`BOX_PATH_HEAD`] because the
/// agent CLIs are skein's, not the repo's: a `claude` an agent installs into the area must not
/// shadow the fleet's for every box of the repo. The fourth is the box's `~/.cargo/bin`, where the
/// launcher binds the fleet's shared Rust toolchain read-only (SKEIN-1337). The fifth is
/// `~/.skein-bin`, where it binds skein's own commands read-only for every agent
/// (SKEIN-1436). All spelled from `home` like the first, so this stays a function of the placement
/// record alone.
pub fn box_path(home: &str) -> String {
    format!(
        "{home}/.local/bin:{BOX_PATH_HEAD}:{home}/.repo-tools/tools/bin:{home}/.cargo/bin:\
         {home}/.skein-bin:{FLEET_PATH}"
    )
}

/// The launcher, embedded for what this module reads out of it: its `unset`s, and the session
/// block's exports.
const LAUNCHER: &str = include_str!("../box-session.sh");

/// **What a box inherits from whoever started it** (SKEIN-972): the ONE list of environment
/// variables a box's session receives from the process that ran the launcher, each name with its
/// reason. Everything else is removed before the launcher runs (`fleet::BoxSpec::render`), so no
/// line of it can depend on a variable a box does not get.
///
/// Why a list and not the whole environment. The launcher is run by `skein-server`, which the
/// fleet's doorway execs, and a box used to inherit that whole environment. So every variable the
/// cockpit was started with was part of every box's contract without anybody deciding it was:
/// `SKEIN_HOME` (the cockpit's home, a host path), and `SKEIN_LISTEN_INHERITED_ONLY`, which the
/// doorway sets for the cockpit alone and which `apiauth` gives a meaning (SKEIN-962). A deny-list
/// would name the two that were noticed and pass the next one; this names what a box needs.
///
/// Unaffected by this, on purpose (the owner's decision on SKEIN-972): what skein sets on the
/// launcher itself (`fleet::BoxSpec::identity_env` and the launcher's inputs), what the launcher
/// exports (PATH, `SKEIN_GIT_TOKENS`, `NO_PROXY` and the rest), and whatever the box's own login
/// profile sets inside the namespace.
///
/// Measured, not guessed. The sandbox half is the names in the fleet's own environment on
/// 2026-09-23 — `tmux -S <fleet root>/.skein/private/server.tmux show-environment -g | cut -d= -f1`,
/// the session the cockpit runs in — kept where something in a box uses them. The skein half is
/// every variable the launcher and the scripts a box runs (`src/probe/`, `src/kit/`,
/// `src/git-credential-skein.sh`) read from their environment. Deliberately NOT here, though that
/// environment has them: `SKEIN_HOME`, `SKEIN_LISTEN_INHERITED_ONLY` and `SKEIN_IN_FLEET` (the
/// cockpit's; nothing in a box reads them); `WORKSPACE_DIR` (the sandbox's workspace, which is the
/// cockpit's home; nothing in a box reads it); `WAYLAND_DISPLAY` (its socket is under the `/run`
/// cover, so a box cannot reach it); `PWD`, `OLDPWD`, `SHLVL` and `_` (the shell's own, remade by
/// the shell the box starts); `TMUX` and `TMUX_TMPDIR` (the outer session's, which would point the
/// box's tmux at the wrong server); and `SANDBOX_VM_ID`, whose box value skein sets
/// (`fleet::BoxSpec::identity_env`).
///
/// A CROSSING into a box keeps this same list (SKEIN-1085, [`inherited_env`]), so it is one list
/// rather than two. It lives here, beside the crossing, and the box's spec reads it.
/// `tests/fleet_launch/environment.rs::a_box_session_inherits_only_its_allow_list` starts a real
/// box with a canary in the environment and reads the environment back from inside it.
pub const INHERITED_ENV: &[&str] = &[
    // The sandbox user's home and search path. The launcher needs HOME to know what to bind the
    // box's private home over, and replaces PATH with a fixed one before it runs anything.
    "HOME",
    "PATH",
    // skein -> launcher: set by `render` on the launcher's own command line, in the environment
    // rather than as positionals so an older launcher ignores them. The launcher unsets the ones a
    // box has no use for as it reads them.
    "SKEIN_FLEET_LIMITS",
    "SKEIN_FLEET_GUARANTEES",
    "SKEIN_BOX_REPO",
    "SKEIN_BOX_PRIVILEGED",
    // The box's walls, the spec's mount cover (SKEIN-1518), applied by `skein box-start`, which
    // removes them before bwrap runs ([`BOX_START_REMOVES`]).
    "SKEIN_BOX_WALLS",
    "SKEIN_BOX_STORE",
    "SKEIN_FLEET_NAME",
    // The master copy of a repo that lives only on this machine, for its own boxes (SKEIN-1660).
    "SKEIN_BOX_MASTER",
    "SKEIN_BOX_TELEMETRY",
    "SKEIN_BOX_VERSIONS",
    "SKEIN_BOX_KINDS",
    // The sentence this box says at start when it is not covered (`fleet::BoxSpec::notice`);
    // `skein box-start` prints it into the box's own pane and onto stderr, which a failed start
    // turns into its error.
    "SKEIN_BOX_NOTICE",
    // A visiting box, and its tools area by name (SKEIN-1742, `repos::visiting`).
    "SKEIN_BOX_VISITING",
    "SKEIN_BOX_TOOLS",
    // Where the agent CLIs' npm prefix is, for the fleet tests, which cannot write the real one.
    // Unset in production, where it is /usr/local/share/npm-global (SKEIN-1372).
    "SKEIN_NPM_PREFIX",
    // Where the fleet's own files are. Unset in production (it defaults to /boxes); a test fixture
    // sets it, and then the probes and the request helpers inside its boxes must resolve the
    // fixture's launcher and queues rather than the live fleet's.
    "SKEIN_FLEET_ROOT",
    // The sandbox's egress: every request a box makes goes out through the sandbox proxy, and these
    // are how each toolchain is told where it is. Without them a box has no network. The scoped
    // block of the launcher adds the GitHub hosts to NO_PROXY.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "http_proxy",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    "NODE_USE_ENV_PROXY",
    "JAVA_TOOL_OPTIONS",
    // The CA the proxy signs with, so TLS through it verifies: OpenSSL/curl, Python requests, Node.
    "SSL_CERT_FILE",
    "REQUESTS_CA_BUNDLE",
    "NODE_EXTRA_CA_CERTS",
    "PROXY_CA_CERT_B64",
    // The sandbox's credential proxy: placeholder keys the proxy swaps for the real one, and the
    // mode it runs each provider in. The runtimes a box starts authenticate through these; the
    // launcher drops ANTHROPIC_API_KEY in every box when it holds the placeholder (SKEIN-1813).
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GOOGLE_API_KEY",
    "MISTRAL_API_KEY",
    "NEBIUS_API_KEY",
    "OPENROUTER_API_KEY",
    "XAI_API_KEY",
    "SBX_CRED_ANTHROPIC_MODE",
    "SBX_CRED_OPENAI_MODE",
    "SBX_CRED_GOOGLE_MODE",
    "SBX_CRED_MISTRAL_MODE",
    "SBX_CRED_NEBIUS_MODE",
    "SBX_CRED_OPENROUTER_MODE",
    "SBX_CRED_XAI_MODE",
    // The sandbox's `github` secret. `skein box-start` removes it from every box
    // ([`BOX_START_REMOVES`], SKEIN-1643), and reads its own-repo token from a file on every call
    // instead.
    "GH_TOKEN",
    // The sandbox's MCP gateway, which the runtimes' MCP servers are reached through.
    "MCP_GATEWAY_URL",
    "MCP_SENTINEL_TOKEN_NAME",
    // The forwarded ssh-agent and its gateway. Every box has a file bound over the socket and is not
    // told where it is ([`BOX_START_REMOVES`], SKEIN-1643); the gateway stays reachable from every
    // box by owner decision (SKEIN-929, docs/threat-model.md).
    "SSH_AUTH_SOCK",
    "SSH_AUTH_SOCK_GATEWAY",
    // Which sandbox this is. Not SANDBOX_VM_ID: a box's is its own name (`fleet::BoxSpec::identity_env`).
    "SANDBOX_ID",
    "SANDBOX_NAME",
    // The sandbox's layout: npm's global prefix (where the agent CLI is installed, second on every
    // box's PATH) and the per-user runtime directory the peer network's sockets live in.
    //
    // NOT `BASH_ENV`, and not `ENV`, which were here as "the file every non-interactive bash
    // sources" (SKEIN-1491). In this sandbox that file is `/etc/sandbox-persistent.sh`, owned by
    // the uid every box runs as, so a box that inherited the name ran whatever any other box had
    // written there, in every `bash -c` it started. The file itself is covered by the walls
    // (`fleet::walls::shell_env_file`), because the sandbox's `/etc/profile.d` names it again for
    // every login shell.
    "NPM_CONFIG_PREFIX",
    "XDG_RUNTIME_DIR",
];

/// **What `skein box-start` removes** of [`INHERITED_ENV`] before it runs bwrap, so the box never
/// holds it (SKEIN-1518, slice 9). Six it consumes (`fleet::boxstart`): the box's walls, the depot
/// entries it is given and the fleet tests' npm prefix, which it binds; the box's store, which it
/// records in the checkout and which is a path on the host; and the repo's kinds and the notice,
/// which it puts into the session's words.
///
/// Two are the sandbox's whole account, and removing them is what the box's GitHub boundary rests
/// on (SKEIN-1643, `fleet::boxgithub`). `GH_TOKEN` is whatever the sandbox's `github` secret was set
/// to; it goes whoever set it to what, because a boundary that held only while its owner kept that
/// secret narrow would be a manual step nobody is reminded of. `SSH_AUTH_SOCK` is the forwarded
/// ssh-agent, which signs for every repository the host's key reaches, and which has a file bound
/// over its socket as well (`fleet::binds::ssh_agent`).
///
/// A crossing carries none of them either: they are among the names a crossing takes from the
/// box's session (`place::session_decides`), which does not hold them.
pub const BOX_START_REMOVES: &[&str] = &[
    "SKEIN_BOX_WALLS",
    "SKEIN_BOX_VERSIONS",
    "SKEIN_NPM_PREFIX",
    "SKEIN_BOX_STORE",
    "SKEIN_BOX_KINDS",
    "SKEIN_BOX_NOTICE",
    "GH_TOKEN",
    "SSH_AUTH_SOCK",
];

/// **What a box that goes through the GitHub broker does not inherit** (SKEIN-2002,
/// docs/decisions/github-through-one-interface.md): every other way to GitHub the sandbox hands in.
///
/// `GH_TOKEN` is the sandbox's `github` secret. Every box's start removes it, but a process's
/// starting environment is what `/proc/<pid>/environ` shows for as long as it runs, whatever it
/// unsets later, and the launcher runs as the box's own uid in the box's own domain. So for a
/// brokered box it is removed in front of the launcher, with the rest of what the spec does not
/// hand over, and no process in the box ever started with it.
///
/// `SSH_AUTH_SOCK_GATEWAY` is the address of the sandbox's TCP gateway to the host's ssh-agent.
/// skein reaches git hosts over HTTPS only (docs/decisions/https-only.md), and every box's git
/// config rewrites a GitHub ssh address onto HTTPS, so a brokered box is not told where the gateway
/// is. That removes the pointer and not the route: the gateway still answers on the sandbox's
/// network, which is the substrate's and leaves with it. `SSH_AUTH_SOCK` stays, because
/// `skein box-start` needs the path to bind a file over the forwarded socket.
///
/// A crossing into such a box drops them the same way ([`keep_only_listed`]).
pub const BROKERED_REMOVES: &[&str] = &["GH_TOKEN", "SSH_AUTH_SOCK_GATEWAY"];

/// **What a visiting box does not inherit** of [`INHERITED_ENV`] (SKEIN-1742,
/// docs/designs/jobs-on-another-machine.md).
///
/// A visiting box runs another machine's job: code from another machine, so another repo's code,
/// given nothing of this machine's but its namespace, its cgroup, its own tools area and the
/// sandbox's network (it may fetch crates and packages, as any box can). So none of the credential
/// proxy's placeholder keys or modes, no MCP gateway, no SSH agent or its gateway, and no GitHub
/// secret. The rest of what it is not given (no agent login, no peer network, no Docker socket) is
/// the launcher's, which reads `SKEIN_BOX_VISITING`. `tests/fleet_launch/visiting.rs` starts one
/// and looks for each of these from inside it.
///
/// A crossing into a visiting box carries none of them either: they are among the names a crossing
/// takes from the box's session (`place::session_decides`), which does not hold them.
pub const VISITING_REMOVES: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "GOOGLE_API_KEY",
    "MISTRAL_API_KEY",
    "NEBIUS_API_KEY",
    "OPENROUTER_API_KEY",
    "XAI_API_KEY",
    "GH_TOKEN",
    "SSH_AUTH_SOCK",
    "SSH_AUTH_SOCK_GATEWAY",
    "SBX_CRED_ANTHROPIC_MODE",
    "SBX_CRED_OPENAI_MODE",
    "SBX_CRED_GOOGLE_MODE",
    "SBX_CRED_MISTRAL_MODE",
    "SBX_CRED_NEBIUS_MODE",
    "SBX_CRED_OPENROUTER_MODE",
    "SBX_CRED_XAI_MODE",
    "MCP_GATEWAY_URL",
    "MCP_SENTINEL_TOKEN_NAME",
];

/// **The names a box receives from the environment of whatever reached into it** — the box spec's
/// list, [`INHERITED_ENV`] (SKEIN-1085, SKEIN-1518).
///
/// A box's session starts with every inherited variable not on that list removed in front of the
/// launcher (SKEIN-972, `fleet::BoxSpec::render`). A crossing is the other way in: `Place::enter`
/// spawns `nsenter` from skein-server, which carries the server's whole environment into the box's
/// namespace — so the provisioning script, the attach shell, a model call and every other crossing used to see `SKEIN_HOME`, `SKEIN_LISTEN_INHERITED_ONLY` and
/// everything else the cockpit was started with. The contract is the same for both ways in, so the
/// list is the same list: the owner's decision on SKEIN-972 was one written list, each name with
/// its reason. It used to be read out of the launcher's text; since the spec owns it, both read the
/// one constant.
///
/// The whole list, not a visiting box's shorter one: what a visiting box does not inherit, a
/// crossing takes from its session ([`session_decides`]), which does not hold it.
pub fn inherited_env() -> &'static [&'static str] {
    INHERITED_ENV
}

fn is_identifier(word: &str) -> bool {
    let mut chars = word.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// What a crossing keeps **beyond** the box's list, and why each is not on it.
///
/// `TERM` and `COLORTERM` describe a terminal, and a session start has none: the launcher runs
/// `tmux new-session -d`, and tmux gives every pane its own `TERM`. A crossing can carry one —
/// [`crate::sandbox::agent_attach_argv`] and `shell_argv` end in `tmux attach-session`, a client
/// drawing on the terminal a person is looking at, and tmux refuses to attach with no `TERM` at
/// all. `COLORTERM` is how that client learns the terminal takes 24-bit colour. Neither is a
/// path, a credential or a switch skein reads. (`LANG`/`LC_*` are not needed for the same client:
/// every attach passes `tmux -u`.)
const CROSSING_ALSO: &[&str] = &["TERM", "COLORTERM"];

/// The shell, run in front of the `nsenter` hop, that removes every variable not on
/// [`inherited_env`] or [`CROSSING_ALSO`] — the box's own filter, for a crossing.
///
/// In front of the hop and not in [`Place::wrap`](super::Place::wrap) behind it, because behind it
/// a login shell has already sourced the box's profile, and what a box sets in its own profile is
/// the box's business (the owner's decision on SKEIN-972). Filtering there would strip it.
///
/// Less [`BROKERED_REMOVES`] for a box whose "GitHub through the broker" switch is on (SKEIN-2002,
/// `ghbroker::on_for`): the sandbox's `GH_TOKEN` in skein-server's environment would otherwise be
/// the starting environment of the `nsenter` and the shell the crossing runs in that box.
pub(super) fn keep_only_listed(box_name: &str) -> String {
    keep_only(&crossing_keeps(crate::ghbroker::on_for(
        &crate::config::skein_home(),
        box_name,
    )))
}

/// The names [`keep_only_listed`] keeps, for a box going through the broker or not.
fn crossing_keeps(brokered: bool) -> Vec<&'static str> {
    inherited_env()
        .iter()
        .chain(CROSSING_ALSO.iter())
        .copied()
        .filter(|n| !(brokered && BROKERED_REMOVES.contains(n)))
        .collect()
}

/// The shell that removes every exported variable not named in `keep`, for the `exec` after it.
///
/// Two halves: `unset` for every exported name, and `env -u` on the `exec` for the names bash
/// cannot hold as variables (`BASH_FUNC_<name>%%`, anything with a `-`, such as
/// `CARGO_BIN_EXE_skein-server`), which bash passes through to its children untouched. It leaves
/// them in `skein_odd`, for the caller's `exec env "${skein_odd[@]}" …`. Names only ever reach an
/// argv — never a value: an `env -i NAME=value` would put every kept value, the sandbox's
/// `GH_TOKEN` and API keys among them, in a command line any process in the sandbox can read.
///
/// One function for both ways into a box: a crossing ([`keep_only_listed`]) and a start
/// (`fleet::BoxSpec::render`, with the spec's own list).
pub fn keep_only(keep: &[&str]) -> String {
    let keep = keep.join(" ");
    format!(
        "skein_keep=' {keep} '\n\
         for skein_n in $(compgen -e); do\n\
         \x20 case \"$skein_keep\" in *\" $skein_n \"*) ;; *) unset -v \"$skein_n\" 2>/dev/null ;; esac\n\
         done\n\
         skein_odd=()\n\
         while IFS= read -r -d '' skein_e; do\n\
         \x20 skein_n=\"${{skein_e%%=*}}\"\n\
         \x20 [[ \"$skein_n\" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || skein_odd+=(-u \"$skein_n\")\n\
         done </proc/$$/environ\n"
    )
}

/// **The names the launcher decides per box** — every name on [`inherited_env`] that
/// `src/box-session.sh` goes on to `unset`, read out of the launcher's text (SKEIN-1095), and every
/// name the rest of the start removes.
///
/// The allow-list says which names a box may inherit at all. For these the start then decides, box
/// by box, whether the box keeps the inherited value, gets its own, or gets none.
/// `ANTHROPIC_API_KEY` goes from every box that was handed the sandbox's placeholder (SKEIN-1813).
/// The launcher's others are skein's channels to it (`SKEIN_FLEET_LIMITS` and the like), which it
/// consumes and no box holds. Beside them, what a visiting box does not inherit at all,
/// [`VISITING_REMOVES`], which the box's spec removes in front of the launcher (SKEIN-1742,
/// SKEIN-1518), and [`BOX_START_REMOVES`], which `skein box-start` removes before bwrap runs:
/// `GH_TOKEN` is the one that matters there, since a crossing that kept skein-server's would hand
/// the box the whole account.
///
/// **The launcher's are read out of it rather than listed here**: a list in Rust is a second copy
/// that agrees until somebody adds an `unset` to the launcher. A name the launcher starts removing
/// is a name a crossing starts taking from the session, with nothing else to edit.
/// `the_names_the_session_decides_are_the_launchers_unsets` pins what this reads today.
///
/// `PATH` and `HOME` are refused outright. The launcher REPLACES both rather than unsetting them,
/// so they are never read here. But if an `unset PATH` were ever added, taking the session's value
/// would put the box's own `~/.local/bin` in front of the `nsenter` a crossing resolves at fleet
/// scope, which is ISO-1 (see `Place::enter`). `Place::wrap` gives both their box values past the
/// hop, which is the only place they belong.
pub fn session_decides() -> &'static [String] {
    static LIST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        let mut names = parse_session_decides(LAUNCHER, inherited_env());
        for name in VISITING_REMOVES.iter().chain(BOX_START_REMOVES) {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        names
    })
}

fn parse_session_decides(script: &str, inherited: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in script.lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let code = line.split(" #").next().unwrap_or("");
        let mut words = code.split_whitespace();
        while let Some(word) = words.next() {
            if word != "unset" {
                continue;
            }
            for arg in words.by_ref() {
                let arg = arg.trim_end_matches(';');
                if arg.is_empty() || arg == "&&" || arg == "||" {
                    break;
                }
                if inherited.contains(&arg) && !names.iter().any(|n| n == arg) {
                    names.push(arg.to_string());
                }
            }
        }
    }
    for pinned in ["PATH", "HOME"] {
        assert!(
            !names.iter().any(|n| n == pinned),
            "src/box-session.sh unsets {pinned}, and a crossing must not take the session's \
             {pinned} in front of its hop — see `place::session_decides`"
        );
    }
    names
}

/// **The names the session points at the repo's download cache** — every `NAME=` the launcher's
/// session block exports inside its `if [ -n "$repo_tools" ] && [ -d "$repo_tools" ]` and inside each
/// per-kind `if` that opens the same way (SKEIN-1350, SKEIN-1431, SKEIN-1373), read out of the
/// launcher's text (SKEIN-1354). A box gets a kind's names only when its repo is that kind, and a
/// crossing then has them exactly when the session does.
///
/// A crossing carries these as part of [`session_exports`], which reads every export in the
/// block; this list is the part of it that names the cache, for what is said about the cache. A
/// crossing takes them from the session as it takes [`session_decides`]: the value the box's own
/// session holds, or none. So a crossing into a box whose repo has a managed store gets
/// `CARGO_HOME`, `npm_config_cache` and the rest with the session's own values, and a crossing into
/// a box the launcher gave no cache (a store kept elsewhere by the old `skein add --store`, a cache that is
/// missing or is a link) gets none of them and keeps the box's own `~/.cargo` and `~/.npm`. Whether
/// a box has a cache is decided once, by the launcher, from `$SKEIN_BOX_STORE`; a crossing working
/// it out again from the repo's store would be a second copy of that rule, and the first one to be
/// wrong about a box whose store was moved after it started.
///
/// **Read out of the launcher rather than listed here**: a tool the session block starts pointing
/// at the cache is a name every crossing carries, with nothing else to edit. `the_names_a_crossing_takes_for_the_repo_cache_are_the_session_blocks`
/// pins what this reads today.
///
/// Refused outright: `PATH`, `HOME`, and every name that the `env`, `nsenter` or `bash` a crossing
/// runs in front of its hop would read (`LD_*`, `BASH_ENV`, `ENV`, `IFS`, `SHELLOPTS`,
/// `BASHOPTS`). The value is the box's session's, which a box can influence, so it must never be
/// a name anything at fleet scope acts on. The cache names are read by cargo, npm, pip, uv and
/// pnpm, and none of those runs in front of the hop.
pub fn session_cache_names() -> &'static [String] {
    static LIST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| parse_session_cache_names(LAUNCHER))
}

/// The line that opens the session block's repo-cache exports, as `src/box-session.sh` spells it.
const CACHE_EXPORTS_OPEN: &str = r#"if [ -n "$repo_tools" ] && [ -d "$repo_tools" ]; then"#;

/// How every `if` that exports into the repo's area opens: the first, for every repo, and one per
/// kind of repo after it (`if [ -n "$repo_tools" ] && [ -d "$repo_tools" ] && has_kind rust; then`,
/// SKEIN-1373). Each runs to its own `fi`.
const CACHE_EXPORTS_GUARD: &str = r#"if [ -n "$repo_tools" ] && [ -d "$repo_tools" ]"#;

fn parse_session_cache_names(script: &str) -> Vec<String> {
    assert!(
        script.lines().any(|l| l.trim() == CACHE_EXPORTS_OPEN),
        "src/box-session.sh has no `{CACHE_EXPORTS_OPEN}` line, so a crossing cannot tell which \
         names point a box at its repo's download cache"
    );
    let mut names: Vec<String> = Vec::new();
    let mut open = false;
    let mut blocks = 0;
    for line in script.lines() {
        let code = line.trim();
        if !open {
            if code.starts_with(CACHE_EXPORTS_GUARD) && code.ends_with("then") {
                open = true;
                blocks += 1;
            }
            continue;
        }
        if code == "fi" {
            open = false;
            continue;
        }
        if code.starts_with('#') {
            continue;
        }
        for word in code.split_whitespace() {
            let Some((name, _)) = word.split_once('=') else {
                continue;
            };
            if is_identifier(name) && !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
    }
    assert!(
        !open && blocks > 0 && !names.is_empty(),
        "the launcher's repo-cache exports have no `fi`, or export nothing"
    );
    for name in &names {
        assert!(
            !matches!(
                name.as_str(),
                "PATH" | "HOME" | "BASH_ENV" | "ENV" | "IFS" | "SHELLOPTS" | "BASHOPTS"
            ) && !name.starts_with("LD_"),
            "src/box-session.sh points {name} at the repo cache, and a crossing must not take \
             the session's {name} in front of its hop — see `place::session_cache_names`"
        );
    }
    names
}

/// **Every name the session block exports for the box's tools** — the toolchain (`RUSTUP_HOME`,
/// `CARGO_HOME`, `CARGO_INSTALL_ROOT`), the browsers (`PLAYWRIGHT_*`), the agent's auto-update
/// switches (`DISABLE_*`) and the repo cache's names of [`session_cache_names`] among them, read out
/// of the launcher's `bash -lc` block (SKEIN-1371).
///
/// The owner's decision on SKEIN-1371: a crossing carries **every** tool variable the launcher
/// exports to the session, not named blocks of them. So this reads every `export` in the block and
/// not only the ones inside some `if`, and an export the block gains, inside the repo-cache `if` or
/// anywhere else, is one every crossing carries with nothing else to edit. The value is the
/// session's, taken from the anchor by [`as_the_session_holds`], so an export the block makes only
/// on a condition (the toolchain, the cache) reaches a crossing exactly when the session has it.
///
/// **A name the launcher sets outside the block is carried only if the block exports it again.**
/// `SKEIN_GIT_TOKENS`, `NO_PROXY` and `no_proxy` are set by `fleet::boxgithub::route`, and the
/// session block re-exports them by name for this parse (SKEIN-1644): without that, git in a
/// crossing into a scoped box had no token and went through the sandbox proxy.
/// `SKEIN_STATE` and `CLAUDE_CODE_TMPDIR` are set beside `SKEIN_BOX` and re-exported the same way
/// (SKEIN-1663): without them `skein-job`, the hooks and the mailbox in a crossing had no state
/// directory to read, and an agent run through one kept its scratch at the `/tmp` path the launcher
/// moved the session off. The comment at that export in the launcher lists every other name the
/// launcher exports outside the block (`SKEIN_BOX`, `SKEIN_IN_BOX`, `GH_TOKEN`, `PATH`) and says
/// why the block does not name it.
///
/// **`PATH` is read and not carried.** The block exports `PATH="$box_path"`, and `Place::wrap`
/// already gives a crossing `box_path(home)` past the hop, the same string the launcher builds
/// (`tests/fleet_launch/sessionpath.rs` measures the two agree in a started box). Taking the
/// session's would put the box's own `~/.local/bin` in front of the `env` and `nsenter` a crossing
/// resolves at fleet scope, which is ISO-1. So the parse accepts PATH only with exactly that value,
/// and panics on any other: a session PATH computed some other way is one `Place::wrap` no longer
/// reproduces.
///
/// Refused outright, as [`session_cache_names`] refuses them: `HOME` and every name the `env`,
/// `nsenter` or `bash` in front of the hop would read (`LD_*`, `BASH_ENV`, `ENV`, `IFS`,
/// `SHELLOPTS`, `BASHOPTS`). The value is the box's session's, which a box can influence.
///
/// Parsed strictly: the block from the line `bash --noprofile --norc -c '` to the line that opens `' bash `, with
/// `\` continuations joined, comments dropped, and every word after an `export` a shell
/// identifier, alone or with `=`. `the_names_a_crossing_takes_from_the_session_are_every_export`
/// pins what this reads today.
pub fn session_exports() -> &'static [String] {
    static LIST: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| parse_session_exports(LAUNCHER))
}

/// The line that opens the session block, as `src/box-session.sh` spells it, and the start of the
/// line that closes it.
const SESSION_OPEN: &str = "bash --noprofile --norc -c '";
const SESSION_CLOSE: &str = "' bash ";

/// The one value of `PATH` the session block may export: the launcher's `box_path`, which
/// `Place::wrap` reproduces as [`box_path`].
const SESSION_PATH: &str = "\"$box_path\"";

fn parse_session_exports(script: &str) -> Vec<String> {
    let mut lines = script.lines().skip_while(|l| l.trim() != SESSION_OPEN);
    assert!(
        lines.next().is_some(),
        "src/box-session.sh has no `{SESSION_OPEN}` line, so a crossing cannot tell which names \
         the session exports for the box's tools"
    );
    let mut logical: Vec<String> = Vec::new();
    let mut pending = String::new();
    let mut closed = false;
    for line in lines {
        if line.trim_start().starts_with(SESSION_CLOSE) {
            closed = true;
            break;
        }
        if pending.is_empty() && line.trim_start().starts_with('#') {
            continue;
        }
        match line.strip_suffix('\\') {
            Some(head) => {
                pending.push_str(head);
                pending.push(' ');
            }
            None => {
                pending.push_str(line);
                logical.push(std::mem::take(&mut pending));
            }
        }
    }
    assert!(
        closed,
        "the launcher's session block has no line opening `{SESSION_CLOSE}`"
    );
    let mut names: Vec<String> = Vec::new();
    let mut path_seen = false;
    for line in &logical {
        for statement in shell_statements(line) {
            let mut words = statement.iter();
            if !words.by_ref().any(|w| w == "export") {
                continue;
            }
            for word in words {
                let (name, value) = match word.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (word.as_str(), None),
                };
                assert!(
                    is_identifier(name),
                    "{word:?} after an `export` in the launcher's session block is not a variable \
                     name, so a crossing cannot tell what the session exports"
                );
                assert!(
                    !matches!(
                        name,
                        "HOME" | "BASH_ENV" | "ENV" | "IFS" | "SHELLOPTS" | "BASHOPTS"
                    ) && !name.starts_with("LD_"),
                    "src/box-session.sh exports {name} to the session, and a crossing must not \
                     take the session's {name} in front of its hop — see `place::session_exports`"
                );
                if name == "PATH" {
                    assert_eq!(
                        value,
                        Some(SESSION_PATH),
                        "src/box-session.sh exports a session PATH other than {SESSION_PATH}, which \
                         `Place::wrap` no longer reproduces — see `place::session_exports`"
                    );
                    path_seen = true;
                    continue;
                }
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
        }
    }
    assert!(
        path_seen && !names.is_empty(),
        "the launcher's session block exports no PATH, or nothing else, so this parse is reading \
         something other than the block"
    );
    names
}

/// One logical shell line split into statements of words: whitespace outside double quotes
/// separates words, an unquoted `;`, `&&` or `||` ends a statement, and an unquoted `#` at the
/// start of a word ends the line. The session block is one single-quoted argument, so it holds no
/// single quotes, and nothing in it is escaped inside a double-quoted word.
fn shell_statements(line: &str) -> Vec<Vec<String>> {
    let mut statements = vec![Vec::new()];
    let mut word = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    let end_word = |word: &mut String, statements: &mut Vec<Vec<String>>| {
        if !word.is_empty() {
            statements.last_mut().unwrap().push(std::mem::take(word));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.push(c);
            }
            _ if quoted => word.push(c),
            '#' if word.is_empty() => break,
            ';' => {
                end_word(&mut word, &mut statements);
                statements.push(Vec::new());
            }
            '&' | '|' if chars.peek() == Some(&c) => {
                chars.next();
                end_word(&mut word, &mut statements);
                statements.push(Vec::new());
            }
            c if c.is_whitespace() => end_word(&mut word, &mut statements),
            _ => word.push(c),
        }
    }
    end_word(&mut word, &mut statements);
    statements.retain(|s| !s.is_empty());
    statements
}

/// The shell, run after [`keep_only_listed`] and in front of the hop, that gives a crossing **the
/// session's value of every name in [`session_decides`] and [`session_exports`], or none**
/// (SKEIN-1095, SKEIN-1354, SKEIN-1371).
///
/// # Why a crossing reads the answer rather than working it out again
///
/// The launcher's decision rests on things a crossing does not have. `SKEIN_BOX_REPO` rides only on
/// the launcher's own command line (`fleet::session_script`). The own-repo token is read from
/// `$state/git-tokens` at that moment. The login that drops an API key is a file in the box's
/// PRIVATE home, which the namespace binds over `$HOME`. Working all that out again here would be a
/// second copy of the rule, and one that disagrees with the session the first time something it
/// rests on changes under a running box: the launcher decides at the box's start, and a running box
/// keeps what it was given.
///
/// The answer is already written down, in the one process a crossing already trusts: the anchor.
/// `ns_pid` is the box's tmux server, started by the launcher's last line with the launcher's final
/// environment, so `/proc/<ns_pid>/environ` is what the launcher decided for THIS box — scoped or
/// not, own token or none, login or not. [`Place::guard`](super::Place::guard) has proved `ns_pid`
/// is that server one line earlier in the same shell, and `nsenter` is about to open files under
/// the same `/proc/<ns_pid>/`, so reading one more costs no new trust.
///
/// # What it does
///
/// Each decided name is unset, then exported again from the anchor's environment if and only if
/// the anchor has it. So a box's crossing carries no `GH_TOKEN` at all, never the fleet's, because
/// its session holds none. An environment that cannot be read leaves every decided name unset,
/// which is the safe direction, and the `nsenter` that follows would fail on the same permission
/// anyway.
///
/// The cache names go the same way: a session the launcher gave a repo cache holds them, so its
/// crossings get the same paths into that cache; a session it gave none holds none, so its
/// crossings get none either and whatever skein-server had for `CARGO_HOME` stays out of the box,
/// as [`keep_only_listed`] already made it. Never a path the box cannot see: the value is the one
/// the box's own session runs on, and the crossing runs in that box's namespace. The rest of the
/// block's exports go the same way: a session that found the fleet's toolchain holds its
/// `RUSTUP_HOME`, so a crossing's `cargo` reaches the same toolchain, and one that found none holds
/// none.
///
/// **A box can influence what is read here, and gains nothing by it.** The anchor is the box's own
/// process, so a box could arrange a different value. What that buys is a crossing that runs inside
/// that same box with a value the box chose. The only programs that run with it in front of the hop
/// are `env` and `nsenter`, which read none of these names, and the value is handed to `export` as
/// one word: never evaluated, never on an argv.
pub(super) fn as_the_session_holds(ns_pid: u32) -> String {
    let mut names: Vec<&String> = Vec::new();
    for name in session_decides().iter().chain(session_exports()) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let patterns = names
        .iter()
        .map(|n| format!("{n}=*"))
        .collect::<Vec<_>>()
        .join("|");
    format!(
        "unset -v {unset}\n\
         {{ while IFS= read -r -d '' skein_e; do\n\
         \x20 case \"$skein_e\" in {patterns}) export \"$skein_e\" ;; esac\n\
         done; }} 2>/dev/null </proc/{ns_pid}/environ\n\
         unset skein_e\n",
        unset = names
            .iter()
            .map(|n| n.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A crossing into a fleet with the GitHub broker started carries no `GH_TOKEN` and no ssh-agent
    /// gateway, and keeps the rest** (SKEIN-2002). Fails if [`crossing_keeps`] ignores the broker, which hands the
    /// sandbox's GitHub secret to the first processes of every crossing.
    #[test]
    fn a_crossing_with_the_broker_started_carries_no_github_secret() {
        assert!(crossing_keeps(false).contains(&"GH_TOKEN"));
        let brokered = crossing_keeps(true);
        assert!(!brokered.contains(&"GH_TOKEN"), "{brokered:?}");
        assert!(!brokered.contains(&"SSH_AUTH_SOCK_GATEWAY"), "{brokered:?}");
        assert!(brokered.contains(&"HTTPS_PROXY") && brokered.contains(&"TERM"));
    }

    /// **A crossing keeps the box's list, and the cockpit's own names are on neither**
    /// (SKEIN-1085, SKEIN-972).
    ///
    /// What would make it fail: a crossing given a list of its own again, or the cockpit's own
    /// variables put on the box's list or on [`CROSSING_ALSO`].
    #[test]
    fn the_crossing_list_is_the_boxs_list() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        // `keep_only_listed` reads whether the box goes through the broker from the home.
        pins.set("SKEIN_HOME", &home).set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        assert_eq!(inherited_env(), INHERITED_ENV);
        let shell = keep_only_listed("web-main");
        for name in INHERITED_ENV.iter().chain(CROSSING_ALSO) {
            assert!(
                shell.contains(&format!(" {name} ")),
                "a crossing does not keep {name}"
            );
        }
        for cockpit in [
            "SKEIN_HOME",
            "SKEIN_LISTEN_INHERITED_ONLY",
            "SKEIN_IN_FLEET",
        ] {
            assert!(
                !inherited_env().contains(&cockpit) && !CROSSING_ALSO.contains(&cockpit),
                "{cockpit} is the cockpit's and must not cross into a box"
            );
        }
    }

    /// **What a crossing takes from the box's session for the repo cache is what the session
    /// block points at it** (SKEIN-1354).
    ///
    /// Pinned by name, for the reason the test below is. What would make it fail: the session
    /// block gaining or losing a tool without this list being read again; a parse that stops at
    /// the first line's `\\` or reads the `if` line's `$repo_tools`; the launcher moving the
    /// exports out of their `if`, which panics here rather than in a crossing. And a name that a
    /// crossing's `env`, `nsenter` or `bash` reads in front of the hop, which the parse refuses.
    #[test]
    fn the_names_a_crossing_takes_for_the_repo_cache_are_the_session_blocks() {
        let mut got: Vec<&str> = session_cache_names().iter().map(String::as_str).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            [
                "CARGO_HOME",
                "CARGO_INSTALL_ROOT",
                "FNM_DIR",
                "GOBIN",
                "GOPATH",
                "MISE_DATA_DIR",
                "NPM_CONFIG_PREFIX",
                "NVM_DIR",
                "PIPX_BIN_DIR",
                "PIPX_HOME",
                "PIP_CACHE_DIR",
                "PNPM_HOME",
                "PYENV_ROOT",
                "SKEIN_REPO_TOOLS",
                "UV_CACHE_DIR",
                "UV_LINK_MODE",
                "UV_PYTHON_INSTALL_DIR",
                "UV_TOOL_BIN_DIR",
                "UV_TOOL_DIR",
                "VOLTA_HOME",
                "npm_config_cache",
                "npm_config_store_dir",
                "pnpm_config_global_bin_dir",
                "pnpm_config_store_dir",
            ],
            "the names a crossing takes from the box's session for the repo cache are not the \
             names src/box-session.sh exports inside its repo-cache `if`"
        );
        for bad in ["PATH", "LD_PRELOAD", "BASH_ENV"] {
            let script =
                format!("  {CACHE_EXPORTS_OPEN}\n    export {bad}=\"$repo_tools/x\"\n  fi\n");
            assert!(
                std::panic::catch_unwind(|| parse_session_cache_names(&script)).is_err(),
                "a session block that points {bad} at the cache would have a crossing take the \
                 box's {bad} in front of its hop, and the parse let it through"
            );
        }
    }

    /// **What a crossing takes from the box's session for its tools is every name the session
    /// block exports** (SKEIN-1371).
    ///
    /// Pinned by name, so that a launcher edit which changes the set is seen and read. What would
    /// make it fail: a parse that reads only the repo-cache `if` (it then misses `RUSTUP_HOME` and
    /// the rest, which is SKEIN-1371); one that drops the second line of a `\\` continuation
    /// (`CARGO_INSTALL_ROOT`, `RUSTUP_AUTO_INSTALL`); one that reads a comment. And the session's
    /// `PATH` carried rather than reproduced, or a name read in front of the hop let through, which
    /// the parse refuses.
    #[test]
    fn the_names_a_crossing_takes_from_the_session_are_every_export() {
        let mut got: Vec<&str> = session_exports().iter().map(String::as_str).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            [
                "CARGO_HOME",
                "CARGO_INSTALL_ROOT",
                "CLAUDE_CODE_TMPDIR",
                "CURL_CA_BUNDLE",
                "DISABLE_AUTOUPDATER",
                "DISABLE_UPDATES",
                "FNM_DIR",
                "GIT_SSL_CAINFO",
                "GOBIN",
                "GOPATH",
                "HTTPS_PROXY",
                "MISE_DATA_DIR",
                "NODE_EXTRA_CA_CERTS",
                "NODE_USE_ENV_PROXY",
                "NO_PROXY",
                "NPM_CONFIG_PREFIX",
                "NVM_DIR",
                "PIPX_BIN_DIR",
                "PIPX_HOME",
                "PIP_CACHE_DIR",
                "PLAYWRIGHT_BROWSERS_PATH",
                "PLAYWRIGHT_SKIP_BROWSER_GC",
                "PNPM_HOME",
                "PYENV_ROOT",
                "REQUESTS_CA_BUNDLE",
                "RUSTUP_AUTO_INSTALL",
                "RUSTUP_HOME",
                "SKEIN_GIT_TOKENS",
                "SKEIN_REPO_TOOLS",
                "SKEIN_STATE",
                "SSL_CERT_FILE",
                "UV_CACHE_DIR",
                "UV_LINK_MODE",
                "UV_PYTHON_INSTALL_DIR",
                "UV_TOOL_BIN_DIR",
                "UV_TOOL_DIR",
                "VOLTA_HOME",
                "https_proxy",
                "no_proxy",
                "npm_config_cache",
                "npm_config_store_dir",
                "pnpm_config_global_bin_dir",
                "pnpm_config_store_dir",
            ],
            "the names a crossing takes from the box's session are not the names \
             src/box-session.sh's session block exports"
        );
        for name in session_cache_names() {
            assert!(
                session_exports().contains(name),
                "{name} points the session at the repo cache and a crossing does not carry it"
            );
        }
        let block = |body: &str| {
            format!(
                "  bash --noprofile --norc -c '\n    export PATH=\"$box_path\"\n{body}  ' bash x\n"
            )
        };
        assert_eq!(
            parse_session_exports(&block(
                "    # export SKEIN_TEST_COMMENT=1\n\
                 \x20   if [ -d x ]; then export A=\"$HOME/a b\" \\\n\
                 \x20     B=1; fi; export C # D=1\n"
            )),
            ["A", "B", "C"],
            "the parse reads a comment, splits a quoted value, or drops a continuation line"
        );
        for bad in [
            "export PATH=\"$box_path:/x\"\n",
            "export HOME=/x\n",
            "export LD_PRELOAD=/x\n",
            "export BASH_ENV=/x\n",
        ] {
            assert!(
                std::panic::catch_unwind(|| parse_session_exports(&block(bad))).is_err(),
                "a session block with `{}` would have a crossing take or lose a name it must \
                 not, and the parse let it through",
                bad.trim()
            );
        }
    }

    /// **What a crossing takes from the box's session is what the launcher unsets, and what a
    /// visiting box's spec does not let it inherit** (SKEIN-1095, SKEIN-1742).
    ///
    /// Pinned by name, so that a launcher edit which changes the set is seen here and read, rather
    /// than silently changing what every crossing carries. What would make it fail: the parse
    /// missing the `[ … ] && unset ANTHROPIC_API_KEY` form, or an indented `unset`; a parse that
    /// reads the filter's own `unset -v "$name"` as a name; `GH_TOKEN` leaving `BOX_START_REMOVES`,
    /// which is the whole of the box's GitHub boundary.
    #[test]
    fn the_names_the_session_decides_are_the_launchers_unsets() {
        let mut got: Vec<&str> = session_decides().iter().map(String::as_str).collect();
        got.sort_unstable();
        assert_eq!(
            got,
            [
                "ANTHROPIC_API_KEY",
                "GH_TOKEN",
                // SKEIN-1742: a visiting box holds none of the credential proxy's keys and modes,
                // no MCP gateway and no SSH agent, so a crossing into one carries none either.
                "GOOGLE_API_KEY",
                "MCP_GATEWAY_URL",
                "MCP_SENTINEL_TOKEN_NAME",
                "MISTRAL_API_KEY",
                "NEBIUS_API_KEY",
                "OPENAI_API_KEY",
                "OPENROUTER_API_KEY",
                "SBX_CRED_ANTHROPIC_MODE",
                "SBX_CRED_GOOGLE_MODE",
                "SBX_CRED_MISTRAL_MODE",
                "SBX_CRED_NEBIUS_MODE",
                "SBX_CRED_OPENAI_MODE",
                "SBX_CRED_OPENROUTER_MODE",
                "SBX_CRED_XAI_MODE",
                // SKEIN-1373: the repo's kinds, consumed by `skein box-start` and held by no box.
                "SKEIN_BOX_KINDS",
                // SKEIN-1518: the start-up notice the box's spec decided, consumed by
                // `skein box-start`.
                "SKEIN_BOX_NOTICE",
                "SKEIN_BOX_STORE",
                // SKEIN-1225: the telemetry switch, consumed by the launcher and held by no box.
                "SKEIN_BOX_TELEMETRY",
                // SKEIN-1742: a visiting box's tools area and its switch, consumed by the launcher.
                "SKEIN_BOX_TOOLS",
                // SKEIN-1372: the versions to bind, and below the tests' npm prefix, both consumed by
                // `skein box-start` (`BOX_START_REMOVES`) and held by no box.
                "SKEIN_BOX_VERSIONS",
                "SKEIN_BOX_VISITING",
                // SKEIN-1518, slice 9: the box's walls, which `skein box-start` applies and
                // removes before bwrap runs (`BOX_START_REMOVES`).
                "SKEIN_BOX_WALLS",
                // SKEIN-1518: the floors, handed to `skein box-cgroup` and held by no box
                // (`boxcgroup::DIFFERENCES`, 5).
                "SKEIN_FLEET_GUARANTEES",
                "SKEIN_FLEET_LIMITS",
                "SKEIN_NPM_PREFIX",
                "SSH_AUTH_SOCK",
                "SSH_AUTH_SOCK_GATEWAY",
                "XAI_API_KEY",
            ],
            "the names a crossing takes from the box's session are not the inherited names \
             src/box-session.sh unsets"
        );
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let inherited = ["GH_TOKEN", "OPENAI_API_KEY", "PATH", "HOME", "SANDBOX_NAME"];
        assert_eq!(
            parse_session_decides(
                "# unset SANDBOX_NAME in a comment\n\
                 [ -s x ] && unset OPENAI_API_KEY\n\
                 \x20 unset gh_direct GH_TOKEN; unset -v \"$name\"\n",
                &inherited
            ),
            list(&["OPENAI_API_KEY", "GH_TOKEN"]),
            "the parse reads a comment, misses a guarded or indented unset, or reads a local"
        );
        let refused =
            std::panic::catch_unwind(|| parse_session_decides("unset PATH\n", &inherited));
        assert!(
            refused.is_err(),
            "a launcher that unsets PATH would have the crossing take the box's PATH in front of \
             its hop, and the parse let it through"
        );
    }
}
