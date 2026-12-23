//! What a crossing carries into a box: the fixed PATHs on either side of the hop, and the
//! environment it keeps — the box's inherited list (`place::INHERITED_ENV`), the names the session
//! decides per box, every name the session exports for the box's tools, and the shell that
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
/// of it in `~/.local/bin`. `fleet::versions` says which copy and why.
///
/// **Neither of the two is writable from inside a box any more** (SKEIN-963, SKEIN-968), and the
/// name of this constant is why that had to be done twice. `~/.local` was the first entry of
/// the overlay paths (`fleet::binds`) and is a per-box copy-on-write overlay now; this second entry
/// was never under `$HOME` at all, so making `~/.local` private did not touch it — and it is the
/// one `which -a claude` answers with inside a real box. `fleet::binds` binds it read-only.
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
/// The third entry is the `bin` of the repo's tools area, which the start binds at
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

use super::session_exports;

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
    // What a box runs behind its docker shim, for the tests, which must not reach the machine's
    // daemon (`fleet::boxstart::CommandsOf::docker`). Unset in production, where it is the
    // sandbox's docker.
    "SKEIN_BOX_DOCKER",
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
/// holds it (SKEIN-1518, slice 9). Seven it consumes (`fleet::boxstart`): the box's walls, the depot
/// entries it is given and the tests' npm prefix and docker, which it binds; the box's store, which it
/// records in the checkout and which is a path on the host; and the repo's kinds and the notice,
/// which it puts into the session's words. Five are switches of the start alone: the telemetry
/// setting, the repo's tools area, whether the box is a visiting one, and the fleet's ceilings and
/// floors, which `skein box-cgroup` writes (the launcher has already unset the floors).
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
    "SKEIN_BOX_DOCKER",
    "SKEIN_BOX_STORE",
    "SKEIN_BOX_KINDS",
    "SKEIN_BOX_NOTICE",
    "SKEIN_BOX_TELEMETRY",
    "SKEIN_BOX_TOOLS",
    "SKEIN_BOX_VISITING",
    "SKEIN_FLEET_LIMITS",
    "SKEIN_FLEET_GUARANTEES",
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

/// **The names the start decides per box** (SKEIN-1095): of [`inherited_env`], every one a box may be
/// started without, so a crossing takes the session's value of it, or none, and never the value
/// skein-server holds.
///
/// `ANTHROPIC_API_KEY` goes from every box that was handed the sandbox's placeholder
/// ([`PLACEHOLDER_KEY`], SKEIN-1813). What a visiting box does not inherit at all,
/// [`VISITING_REMOVES`], its spec removes in front of the start (SKEIN-1742). And
/// [`BOX_START_REMOVES`] is what `skein box-start` removes before bwrap runs: `GH_TOKEN` is the one
/// that matters there, since a crossing that kept skein-server's would hand the box the whole
/// account. The rest are skein's channels to the start, which no box holds.
///
/// `PATH` and `HOME` can never be on it: taking the session's value would put the box's own
/// `~/.local/bin` in front of the `nsenter` a crossing resolves at fleet scope, which is ISO-1 (see
/// `Place::enter`). `Place::wrap` gives both their box values past the hop, the only place they
/// belong.
pub fn session_decides() -> &'static [&'static str] {
    static LIST: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        let mut names = vec!["ANTHROPIC_API_KEY"];
        for name in VISITING_REMOVES.iter().chain(BOX_START_REMOVES) {
            if !names.contains(name) {
                names.push(name);
            }
        }
        names
    })
}

/// The `ANTHROPIC_API_KEY` sbx puts in every non-agent image's environment, for its credential proxy
/// to swap a real key into. With no such key given to the proxy it is simply an invalid one, and the
/// runtimes prefer an API key over a stored login, so no box is handed it (SKEIN-1813), login or no
/// login: the box's tmux server keeps what the start decides for its whole life, and a login can land
/// later (SKEIN-543). A key with any other value is somebody's own and stays. The accepted cost, in
/// `docs/operating.md`: a fleet that runs only on the proxy's real key loses it in its boxes.
pub const PLACEHOLDER_KEY: &str = "proxy-managed";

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
    let mut names: Vec<&str> = Vec::new();
    for name in session_decides().iter().copied().chain(session_exports()) {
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
        unset = names.join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::super::session_cache_names;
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

    /// **What a crossing takes from the box's session for its tools, and which of those are the
    /// repo's area**, by name (SKEIN-1354, SKEIN-1371), so that an edit of
    /// [`SESSION_NAMES`](super::super::SESSION_NAMES) that changes the set is seen and read, and the
    /// shell a crossing runs takes every one of them.
    ///
    /// What would make it fail: a name added to or dropped from the list, or moved out of the
    /// area's; [`as_the_session_holds`] leaving out what the session sets.
    #[test]
    fn the_names_a_crossing_takes_from_the_session_are_every_one_it_sets() {
        let mut got: Vec<&str> = session_cache_names().collect();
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
            ]
        );
        let mut got: Vec<&str> = session_exports().collect();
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
            ]
        );
        let shell = as_the_session_holds(1);
        for name in session_exports().chain(session_decides().iter().copied()) {
            assert!(
                shell.contains(&format!("{name}=*")) && shell.contains(&format!(" {name}")),
                "a crossing does not take {name} from the session"
            );
        }
    }

    /// **What a crossing takes from the box's session is what the start removes, and what a
    /// visiting box's spec does not let it inherit** (SKEIN-1095, SKEIN-1742).
    ///
    /// Pinned by name, so that an edit which changes the set is seen here and read, rather than
    /// silently changing what every crossing carries. What would make it fail: `GH_TOKEN` leaving
    /// `BOX_START_REMOVES`, which is the whole of the box's GitHub boundary; a name of the start's
    /// left for a box to hold; `PATH` or `HOME` among them.
    #[test]
    fn the_names_the_session_decides_are_the_starts_removals() {
        let mut got: Vec<&str> = session_decides().to_vec();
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
                // The tests' docker, consumed by `skein box-start` and held by no box.
                "SKEIN_BOX_DOCKER",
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
            "the names a crossing takes from the box's session are not the ones a start removes"
        );
        assert!(
            got.iter().all(|n| inherited_env().contains(n)),
            "a name no box may inherit needs no removing"
        );
    }
}
