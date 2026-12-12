//! The per-runtime seam: one adapter table describing how each agent CLI is started, resumed and
//! named, plus the argv construction that follows from it.
//!
//! Every provider difference lives in `RUNTIME_ADAPTERS`. Adding a runtime is a row there, not a
//! branch in a caller — which is why the cockpit and CLI discover the choices from here instead of
//! hardcoding their own lists.

use crate::repos::agent_for_box;
use crate::util::*;
use serde::Serialize;

pub(crate) fn default_agent() -> String {
    "claude".into()
}

/// The runtime a box runs when nobody picked one for it: the fleet's **Default agent** setting.
///
/// **One fleet default plus a per-box pick** (the owner, 2026-09-27). A repo used to carry its own
/// runtime, copied from this setting when the repo was added and never editable afterwards, and it
/// outranked the setting — so changing the default changed nothing for any repo already added. A
/// value this build does not know falls back to [`default_agent`] rather than launching nothing.
pub(crate) fn fleet_default_runtime() -> String {
    let chosen = crate::config::load_config().default_agent;
    match valid_runtime(&chosen) {
        true => chosen,
        false => default_agent(),
    }
}

/// Public runtime metadata consumed by the CLI and cockpit. Runtime choices are deliberately
/// discovered from the core instead of duplicated in every client; adding another adapter therefore
/// makes it appear everywhere without another round of provider-specific UI conditionals.
#[derive(Debug, Clone, Serialize)]
pub struct RuntimeInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub executable: &'static str,
    pub supports_resume: bool,
}

/// Everything Skein needs to start or resume a native agent process. Lifecycle hook translation is
/// kept beside this registry below, while launch, attach, validation, health, and UI all
/// consume these definitions. Provider quirks belong here, not at their call sites.
pub(crate) struct RuntimeAdapter {
    pub(crate) info: RuntimeInfo,
    /// Runtime-native durable instruction file, relative to HOME. Skein adds one managed block.
    pub(crate) instruction_file: &'static str,
    /// Optional higher-precedence instruction file used only when the user already created it.
    pub(crate) instruction_override: &'static str,
    /// Shell command used to create this runtime's first persistent tmux process.
    pub(crate) interactive_start: &'static str,
    /// Shell command used when creating a provider-specific persistent tmux session.
    pub(crate) interactive_resume: &'static str,
    /// Headless command run inside an existing box; `{prompt}` is replaced with a shell-quoted value.
    pub(crate) headless_resume: &'static str,
    /// The first interactive start of a new box given a first task (SKEIN-1675): a fresh
    /// conversation that opens on that task. `{prompt}` is replaced with a shell-quoted value.
    pub(crate) interactive_first_task: &'static str,
}

pub(crate) static RUNTIME_ADAPTERS: &[RuntimeAdapter] = &[
    RuntimeAdapter {
        info: RuntimeInfo {
            id: "claude",
            label: "Claude",
            executable: "claude",
            supports_resume: true,
        },
        instruction_file: ".claude/CLAUDE.md",
        instruction_override: "",
        // Named after the box, because the name is the address. With the session registry shared
        // (see the peer network block in box-session.sh) every box's agent is reachable via `SendMessage`,
        // and an unnamed session shows up in another box's `ListAgents` as a pid — which is not
        // something anyone can address, and not something the fleet has any other name for.
        //
        // `--plugin-dir {plugin}` on every `claude` here, both halves of each `||`: skein's own
        // plugin, loaded from the read-only build for this session only (box-plugin §2.1, SKEIN-1056).
        // Passed by the launcher's argv rather than installed into settings, so a box cannot unload
        // it and no box can remove it from another. `{plugin}` is resolved by [`for_box`].
        interactive_start: "claude --name '{box}' --plugin-dir {plugin}",
        // `|| claude` is not belt-and-braces: a box can legitimately have nothing to continue — a
        // box whose transcript was cleared, a session killed before its first turn. There `claude --continue` exits with
        // "No conversation found", the tmux session dies with it, and every reconnect replayed that
        // same failure. Fall back to a fresh conversation.
        interactive_resume: "claude --name '{box}' --plugin-dir {plugin} --continue || claude --name '{box}' --plugin-dir {plugin}",
        // `CLAUDE_CODE_ENABLE_FUNCTION_HOOKS=1` on both halves, so a headless run loads skein's
        // hooks module where the build asks for the switch (SKEIN-1359). Measured on a throwaway
        // home with no network: 2.1.272 left the module out under `--print` unless it was set,
        // its flag "off, from the default"; 2.1.314 loads it either way. Here rather than in the
        // launcher's exports, because this runs through a crossing that does not inherit them.
        headless_resume: "CLAUDE_CODE_ENABLE_FUNCTION_HOOKS=1 claude --plugin-dir {plugin} --continue --print {prompt} || CLAUDE_CODE_ENABLE_FUNCTION_HOOKS=1 claude --plugin-dir {plugin} --print {prompt}",
        // Claude Code's one positional argument is the prompt its interactive session opens on.
        // After `--`, so a task that begins with `-` is the prompt and not an option: measured on
        // 2.1.332, `claude --bogus` is refused as an unknown option and `claude -- --bogus` is not.
        // No `--continue`: a box given a first task is new, so there is nothing to continue, and a
        // `|| claude` fallback would have to carry the task twice.
        interactive_first_task: "claude --name '{box}' --plugin-dir {plugin} -- {prompt}",
    },
];

/// Make tmux a persistence layer rather than visible UI. These are server-global because the box has
/// one Skein-owned tmux server; applying after detached session creation works on both first launch
/// and reconnect, and remains compatible with older boxes whose server already exists.
pub(crate) const TMUX_CONFIGURE: &str = "tmux set-option -g status off; tmux set-option -g mouse on; tmux set-option -g history-limit 100000; tmux set-option -g focus-events on; tmux set-option -g set-clipboard on; ";

pub(crate) const TMUX_AGENT_CONTRACT: &str = "inline-scrollback-v1";

pub(crate) fn runtime_adapter(id: &str) -> Option<&'static RuntimeAdapter> {
    RUNTIME_ADAPTERS
        .iter()
        .find(|runtime| runtime.info.id == id)
}

pub fn supported_runtimes() -> Vec<RuntimeInfo> {
    RUNTIME_ADAPTERS
        .iter()
        .map(|runtime| runtime.info.clone())
        .collect()
}

/// The refusal of a runtime skein has no adapter for, naming the ones it has (SKEIN-752). Every
/// place a runtime is named says this, so none withholds the list another prints.
pub fn runtime_refusal(id: &str) -> String {
    let available = supported_runtimes()
        .iter()
        .map(|runtime| runtime.id)
        .collect::<Vec<_>>()
        .join(", ");
    format!("unsupported runtime {id:?}; available: {available}")
}

pub fn valid_runtime(id: &str) -> bool {
    runtime_adapter(id).is_some()
}

pub(crate) fn resolve_runtime(id: &str) -> &'static RuntimeAdapter {
    runtime_adapter(id).unwrap_or(&RUNTIME_ADAPTERS[0])
}

/// Shell that starts the level observer (box-pane.sh) beside the agent's tmux session.
///
/// Detached with `setsid` so it outlives this attach — a browser tab closing must not stop the box
/// reporting what its screen says — and `nice -n 19` so it can never compete with the agent or the
/// human's editor for CPU. Idempotent: the script takes a box-local lock and a second copy exits
/// immediately, so every reconnect can run this blindly. Fail-soft throughout: a box whose store
/// predates the script simply has no observer, and turn-state falls back to hook edges alone.
/// `sock` is the box's tmux socket under the shared model, empty when the sandbox is the box. It is
/// exported rather than passed as an argument so that a store whose `box-pane.sh` predates this
/// still starts and simply ignores it — the observer is fail-soft by design, and a box that loses
/// its observer loses turn-state detail, not its session.
pub(crate) fn pane_observer_start(tmux_name: &str, sock: &str) -> String {
    let socket_env = if sock.is_empty() {
        String::new()
    } else {
        format!("SKEIN_TMUX_SOCK={} ", sh_quote(sock))
    };
    format!(
        "obs=\"${{SKEIN_FLEET_ROOT:-/boxes}}/.skein/plugin-turn-state/probe/box-pane.sh\"; \
         if [ -r \"$obs\" ]; then command -v setsid >/dev/null 2>&1 || setsid() {{ \"$@\"; }}; \
         ( {socket_env}setsid nice -n 19 bash \"$obs\" {tmux_name} >/dev/null 2>&1 & ) ; fi;"
    )
}

/// Wrap the command that becomes a tmux session's agent process so a *failure to start* leaves the
/// window alive as a shell with the provider's error still on screen. Without it the window exits
/// instantly and the attach right behind it dies on tmux's own "can't find session", the real cause
/// already scrolled away — the shape a failed start kept taking.
/// Embedded single-quoted in the outer shell ([`crate::util::sh_quote`], in `agent_session_shell`),
/// so every word of it reaches tmux's shell as written here. It was embedded double-quoted until
/// SKEIN-1678, and so could hold no `$`: the outer shell would have expanded it first.
///
/// **It says what became of the agent's process** (SKEIN-1678): `box-launch.sh started` before the
/// command and `exited <status>` once it returns, into `<store>/status/<box>.agent.json`
/// (`signals::agent_launch`). An agent that never came up, or exited and left this shell, has no
/// session to say so, and the board used to learn it from the screen alone. A box whose plugin has
/// no `box-launch.sh` says nothing and starts its agent all the same. The `started` names this
/// shell (`$$`), so that a session closed under the agent, which kills this shell before it can say
/// `exited`, is said `closed` by the watcher `box-launch.sh` leaves for it (SKEIN-1693).
///
/// **It also drops the sandbox's placeholder API key when the box has a login** (SKEIN-1334). The
/// launcher makes that choice once, at box start (`src/box-session.sh`, "A login the user made must
/// beat the placeholder key"), and the box's tmux server keeps the answer for its whole life — so a
/// box that started with no login kept `ANTHROPIC_API_KEY=proxy-managed` after a login was placed,
/// every agent session made in it afterwards inherited it, and the runtime, which prefers an API
/// key to a stored login, failed with "Invalid API key". So the same rule is asked again here, every
/// time an agent session is made: a restart picks up a login placed since the box started.
pub fn guarded_agent_command(agent: &str, command: &str) -> String {
    format!(
        "{LOGIN_BEATS_PLACEHOLDER}{LAUNCH_NOTE}skein_launch started {agent} $$; {command}; skein_rc=$?; skein_launch exited {agent} \"$skein_rc\"; [ \"$skein_rc\" = 0 ] || {{ echo; echo 'skein: {agent} could not start — see the error above; keeping this session as a shell'; exec bash -li; }}"
    )
}

/// How long `sandbox::agent_session_shell` waits for a missing agent CLI before saying it is
/// missing. Here rather than in `sandbox` so `probes` can name it without depending on `sandbox`.
pub(crate) const AGENT_CLI_WAIT_SECS: u32 = 20;

/// What the attach shell runs when the agent's CLI is still not on PATH after its wait
/// (`agent_session_shell`, SKEIN-1685): `box-launch.sh missing`, naming the command it looked for
/// and for how long, into the same `<store>/status/<box>.agent.json` the guard writes. No guard
/// runs in that branch, since no session is made, so without this the board learnt of a box with
/// no CLI only from its screen. Each word single-quoted ([`sh_quote`]): the attach shell hands them
/// to the script as written.
pub(crate) fn agent_cli_missing_note(agent: &str, executable: &str, waited: u32) -> String {
    format!(
        "{LAUNCH_NOTE}skein_launch missing {} {} {waited}",
        sh_quote(agent),
        sh_quote(executable)
    )
}

/// The function [`guarded_agent_command`] reports through: `box-launch.sh` from the read-only
/// plugin (`probes::start_helpers`), with no terminal to read and nothing to print into the pane.
const LAUNCH_NOTE: &str = "skein_launch() { bash \"${SKEIN_FLEET_ROOT:-/boxes}/.skein/plugin-turn-state/probe/box-launch.sh\" \"$@\" </dev/null >/dev/null 2>&1; }; ";

/// The launcher's "login beats the placeholder key" rule, asked when an agent session is made
/// rather than only when the box started — see [`guarded_agent_command`]. Same files, same names.
const LOGIN_BEATS_PLACEHOLDER: &str =
    "{ [ -s ~/.claude/.credentials.json ] && unset ANTHROPIC_API_KEY; }; ";

/// Refresh the concise Skein-managed block in a runtime's native durable instruction file before
/// creating its agent process. Reattaching to a live tmux session skips this entire branch.
///
/// The store is `box-self.sh`'s answer, as it is for every script skein ships into a box
/// (SKEIN-1174): a box whose store cannot be found says the guide could not be refreshed, rather
/// than reading the checkout's own `.claude` as the store.
///
/// **`plugin` is the plugin the session about to start is given** ([`box_plugin`], read once by
/// the caller and used for both), so the helper can tell whether that session's hooks module will
/// load, and write the box guide into the instruction file only when it will not (SKEIN-1661).
/// `guide` is the file it writes, the full variant's shipped [`BOX_GUIDE`] ([`box_guide_under`]),
/// the one `hooks/guide.ts` reads, whichever variant the session gets. A runtime whose start takes
/// no plugin passes neither, and the helper leaves the guide block as it is.
pub(crate) fn agent_instruction_setup(
    runtime: &RuntimeAdapter,
    plugin: &str,
    guide: &str,
) -> String {
    let instruction = sh_quote(runtime.instruction_file);
    let override_ = sh_quote(runtime.instruction_override);
    let (plugin, guide) = if runtime.interactive_start.contains("{plugin}") {
        (sh_quote(plugin), sh_quote(guide))
    } else {
        ("''".to_string(), "''".to_string())
    };
    format!(
        r#"root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"; helper="${{SKEIN_FLEET_ROOT:-/boxes}}/.skein/plugin-turn-state/probe/agent-guide.sh"; if [ -r "$helper" ] && . "${{SKEIN_FLEET_ROOT:-/boxes}}/.skein/plugin-turn-state/probe/box-self.sh" 2>/dev/null; then store="$(skein_box_store "$root")" && bash "$helper" "$store" {instruction} {override_} {plugin} {guide} || echo 'skein: durable agent guidance could not be refreshed' >&2; else echo 'skein: agent guide helper is unavailable; restart the host server to refresh this store' >&2; fi"#
    )
}

/// Resolve `{box}` in a runtime's start command, on the host, where the box's name is known.
///
/// Deliberately not `$SKEIN_BOX` left for the box to expand. The command is handed to tmux by the
/// attach shell, and that shell is a fresh entry into the box's namespace — a different
/// process lineage from the session `box-session.sh` exported that variable into, so it would be
/// unset there. The obvious fallback, `$(hostname)`, is the trap: in a shared sandbox every box
/// reports `skein-fleet`, so all of them would answer to one name and `SendMessage` would have
/// nothing to address. A box is not a sandbox, in its newest costume.
///
/// `{plugin}` is resolved here too, to [`plugin_dir`] shell-quoted, for the same reason: it is a
/// path under the fleet root, which the host knows and a fresh crossing into the box need not.
///
/// **And `{plugin}` names the narrower of the plugin's two variants when the fleet's switch is
/// off** ([`box_plugin_on`]): the one with the turn-state hooks and nothing else.
pub(crate) fn for_box(command: &str, name: &str) -> String {
    for_box_with(command, name, &box_plugin())
}

/// [`for_box`] with the plugin already chosen, for a caller that hands the same choice to
/// [`agent_instruction_setup`]: two reads of the switch could straddle a change to it.
pub(crate) fn for_box_with(command: &str, name: &str, plugin: &str) -> String {
    command
        .replace("{box}", name)
        .replace("{plugin}", &sh_quote(plugin))
}

/// The plugin a box's next session is given: the Settings switch's read site (SKEIN-1058). The
/// plugin carries skein's turn-state hooks as well as the resource holds and the `skein_*` tools
/// (SKEIN-1062), and **the owner's rule** is that off drops only the holds and the tools: turn
/// state keeps loading. So off does not remove the flag; it points it at [`turn_state_plugin_dir`],
/// which carries the turn-state hooks alone. Exactly one `--plugin-dir` either way, and both
/// variants are the one plugin named `skein`.
pub(crate) fn box_plugin() -> String {
    match box_plugin_on() {
        true => plugin_dir(),
        false => turn_state_plugin_dir(),
    }
}

/// Whether the fleet loads skein's plugin into agents' sessions: the Settings switch
/// ([`crate::config::Config::box_plugin`]), which `$SKEIN_BOX_PLUGIN=off` can hold off and nothing
/// in the environment can switch on ([`crate::config::env_holds_off`]). Read in skein-server, on
/// the host.
pub(crate) fn box_plugin_on() -> bool {
    crate::config::load_config().box_plugin && !crate::config::env_holds_off("SKEIN_BOX_PLUGIN")
}

/// A runtime's headless command for one box, with `prompt` (already shell-quoted) in place.
pub(crate) fn headless(runtime: &RuntimeAdapter, name: &str, prompt: &str) -> String {
    for_box(runtime.headless_resume, name).replace("{prompt}", prompt)
}

/// Where skein's own box plugin is installed: under the fleet root's `.skein`, which every box
/// has bound read-only (box-plugin §2.1). Installed with the launcher on every start and heal, so
/// it is always the plugin of the skein build that is running.
pub(crate) fn plugin_dir() -> String {
    plugin_dir_under(&fleet_root())
}

/// [`plugin_dir`] under a fleet root the caller names, for a caller that must not resolve the
/// live one: the isolation tests install the plugin into a fixture fleet through this.
pub fn plugin_dir_under(fleet_root: &str) -> String {
    format!("{}/.skein/plugin", fleet_root)
}

/// The plugin's narrower variant, for a fleet whose switch is off: skein's manifest and its
/// turn-state hooks, with no resource holds, monitor or tools (SKEIN-1062). Beside [`plugin_dir`]
/// under the same read-only `.skein`, rather than inside it, so that loading one variant can never
/// load the other with it.
pub(crate) fn turn_state_plugin_dir() -> String {
    turn_state_plugin_dir_under(&fleet_root())
}

/// The box guide the full variant ships under a fleet root: what `agent-guide.sh` writes into a
/// box whose session will load no hooks module (SKEIN-1661).
pub fn box_guide_under(fleet_root: &str) -> String {
    format!("{}/{BOX_GUIDE}", plugin_dir_under(fleet_root))
}

/// [`turn_state_plugin_dir`] under a fleet root the caller names.
pub fn turn_state_plugin_dir_under(fleet_root: &str) -> String {
    // Spelt out rather than built from [`TURN_STATE_PLUGIN`]: `fleet::disk` reads the names
    // under `.skein` from `{}/.skein/<name>` in the source.
    format!("{}/.skein/plugin-turn-state", fleet_root)
}

/// The name of [`turn_state_plugin_dir`] under `.skein`. This variant, and not [`plugin_dir`],
/// because it is installed whatever the fleet's switch says.
pub(crate) const TURN_STATE_PLUGIN: &str = "plugin-turn-state";

/// The plugin's files, relative to [`plugin_dir`], as the build carries them. `src/plugin/` is the
/// source; `fleet::install_launcher` writes them beside the launcher through
/// `probes::plugin_install`, which adds skein's turn-state hooks to `hooks/hooks.json`.
pub(crate) const PLUGIN_FILES: &[(&str, &str)] = &[
    (
        ".claude-plugin/plugin.json",
        include_str!("plugin/.claude-plugin/plugin.json"),
    ),
    ("hooks/hooks.json", include_str!("plugin/hooks/hooks.json")),
    (
        "monitors/monitors.json",
        include_str!("plugin/monitors/monitors.json"),
    ),
    (
        "bin/skein-resources",
        include_str!("plugin/bin/skein-resources"),
    ),
    // The in-box tools (box-plugin §2.3, SKEIN-1059): an MCP server over stdio, registered by the
    // plugin's own `.mcp.json`, so it loads and unloads with the plugin.
    (".mcp.json", include_str!("plugin/.mcp.json")),
    ("bin/skein-mcp", include_str!("plugin/bin/skein-mcp")),
    // The heavy-work wrapper (SKEIN-1388): `skein-job run -- <argv>` waits for a fleet slot and
    // runs the command as its own child, in the box's cgroup.
    ("bin/skein-job", include_str!("plugin/bin/skein-job")),
    // The repo's install lock (SKEIN-1431): `skein-lock [name] -- <argv>` runs the command under
    // an flock in the repo's tools area, which every box of the repo shares.
    ("bin/skein-lock", include_str!("plugin/bin/skein-lock")),
    // The hooks module (SKEIN-1359): the file `hooks/hooks.json` names under `modules`, and one
    // file per feature it imports. Every file under `src/plugin/hooks/` is listed here, which
    // `every_hooks_module_file_ships` holds; the tests, the `$.state` contract and the tsconfig
    // are for `tools/plugin-check.sh` and stay out of a box.
    (
        "hooks/register.tsx",
        include_str!("plugin/hooks/register.tsx"),
    ),
    (
        "hooks/identity.ts",
        include_str!("plugin/hooks/identity.ts"),
    ),
    (
        "hooks/attention.ts",
        include_str!("plugin/hooks/attention.ts"),
    ),
    ("hooks/permask.ts", include_str!("plugin/hooks/permask.ts")),
    ("hooks/band.tsx", include_str!("plugin/hooks/band.tsx")),
    ("hooks/keeper.ts", include_str!("plugin/hooks/keeper.ts")),
    ("hooks/guide.ts", include_str!("plugin/hooks/guide.ts")),
    ("hooks/tracker.ts", include_str!("plugin/hooks/tracker.ts")),
    // An idle agent woken with the owner's answer to its question (SKEIN-1467).
    ("hooks/wake.ts", include_str!("plugin/hooks/wake.ts")),
    // A failed tool result that hit one of skein's walls says which, in one line (SKEIN-1620).
    ("hooks/walls.ts", include_str!("plugin/hooks/walls.ts")),
    // What `hooks/guide.ts` puts in the system prompt (SKEIN-1365): the box guide, whose one
    // source this is (SKEIN-1615).
    (BOX_GUIDE, include_str!("plugin/guide/box-guide.md")),
];

/// Where the plugin ships the box guide, under its root: the file `hooks/guide.ts` reads
/// (its guide path there), and the one `agent-guide.sh` copies into a box whose hooks module will
/// not load (SKEIN-1661).
pub(crate) const BOX_GUIDE: &str = "guide/box-guide.md";

pub(crate) fn agent_session_name(name: &str, runtime: &str) -> String {
    if runtime == agent_for_box(name) {
        "skein-agent".to_string()
    } else {
        format!("skein-agent-{runtime}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **An agent session made after a login was placed runs on the login, not the placeholder
    /// key** (SKEIN-1334), and one made with no login keeps the key, which is how a fleet that
    /// runs on API keys works.
    ///
    /// Run through both shells the guard really passes through: the outer one that embeds it
    /// single-quoted (the attach shell's `tmux new-session …`), and the one tmux runs it with.
    ///
    /// What would make it fail: dropping `LOGIN_BEATS_PLACEHOLDER` from `guarded_agent_command`
    /// (the `claude login` row keeps the key), or unsetting without asking (the `no login` row
    /// loses the key). Spelling it with `$HOME` no longer would: since SKEIN-1675 the outer shell
    /// passes it on single-quoted, so tmux's shell expands it, here to the same home.
    #[test]
    fn an_agent_session_runs_on_a_login_placed_after_the_box_started() {
        let probe = guarded_agent_command("claude", "env | grep _API_KEY= | sort");
        let run = |claude: bool| {
            let home = crate::testutil::tempdir();
            let home: &std::path::Path = home.as_ref();
            if claude {
                std::fs::create_dir_all(home.join(".claude")).unwrap();
                std::fs::write(home.join(".claude/.credentials.json"), "{}").unwrap();
            }
            // Only this test's own values in the environment: the machine running it may hold
            // real keys under these names and their neighbours.
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("sh -c {}", crate::util::sh_quote(&probe)))
                .env_clear()
                .env("PATH", "/usr/local/bin:/usr/bin:/bin")
                .env("HOME", home)
                .env("ANTHROPIC_API_KEY", "skein-test-placeholder")
                .output()
                .expect("run sh");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let anthropic = "ANTHROPIC_API_KEY=skein-test-placeholder";
        for (what, claude, keeps) in [("no login", false, true), ("claude login", true, false)] {
            let seen = run(claude);
            assert_eq!(
                seen.contains(anthropic),
                keeps,
                "with {what}, the agent session's keys were: {seen:?}"
            );
        }
    }

    /// **Every `claude` the adapter can start carries skein's plugin**, both halves of every `||`,
    /// and the placeholder resolves to the read-only build's copy under the fleet root.
    ///
    /// What would make it fail: dropping `--plugin-dir {plugin}` from any of the three strings, or
    /// from the fallback half of one (a box whose `--continue` finds nothing would then start
    /// without the plugin); or `for_box` leaving `{plugin}` unresolved. And a headless half
    /// without `CLAUDE_CODE_ENABLE_FUNCTION_HOOKS=1` in front of its `claude` (SKEIN-1359): a
    /// build that asks for the switch would then run the headless turn without skein's hooks
    /// module.
    #[test]
    fn every_claude_the_adapter_starts_loads_skeins_plugin() {
        const MODS: &str = "CLAUDE_CODE_ENABLE_FUNCTION_HOOKS=1 ";
        let claude = runtime_adapter("claude").unwrap();
        for (what, command) in [
            ("interactive_start", claude.interactive_start),
            ("interactive_resume", claude.interactive_resume),
            ("headless_resume", claude.headless_resume),
            ("interactive_first_task", claude.interactive_first_task),
        ] {
            let starts: Vec<&str> = command.split("||").map(str::trim).collect();
            for start in starts {
                let start = match what {
                    "headless_resume" => start.strip_prefix(MODS).unwrap_or_else(|| {
                        panic!("{what} starts a claude without the hooks-module switch: {start:?}")
                    }),
                    _ => start,
                };
                assert!(
                    start.starts_with("claude ") && start.contains(" --plugin-dir {plugin}"),
                    "{what} starts a claude without skein's plugin: {start:?}"
                );
            }
        }

        let _lock = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", "/fleet-root-example");
        env.set("SKEIN_HOME", "/skein-home-example");
        // The switch at its default: no `config.json` there, and no override.
        env.unset("SKEIN_BOX_PLUGIN");
        let resolved = for_box(claude.interactive_resume, "web-main");
        assert!(!resolved.contains("{plugin}"), "{resolved}");
        assert_eq!(
            resolved
                .matches(
                    "claude --name 'web-main' --plugin-dir '/fleet-root-example/.skein/plugin'"
                )
                .count(),
            2,
            "{resolved}"
        );
    }

    /// **The fleet's switch decides which variant of the plugin a session's argv names**, for all
    /// three starts, and `$SKEIN_BOX_PLUGIN=off` holds it off (SKEIN-1058) — but `=on` never beats
    /// a switch the person turned off (`config::env_holds_off`).
    /// On names the full plugin; off names the turn-state one (SKEIN-1062). Every `claude` carries
    /// exactly one `--plugin-dir` either way.
    ///
    /// Written through the real `config.json` in a pinned `$SKEIN_HOME`, the file the Settings
    /// route writes. What would make it fail: `for_box` not reading the value (every "off" case
    /// still names the full plugin); the value's default flipped to off (the file with no key would
    /// lose it); the env's off not consulted, or its on allowed to beat the file's off; off dropping
    /// the flag, as it did before the turn-state hooks moved into the plugin; or half a flag left
    /// behind (`--plugin-dir` with no path, which `claude` would reject).
    #[test]
    fn the_fleets_switch_decides_which_plugin_the_argv_names() {
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", "/fleet-root-example");
        env.set("SKEIN_HOME", &home);
        env.unset("SKEIN_BOX_PLUGIN");
        let claude = runtime_adapter("claude").unwrap();
        let starts = [
            claude.interactive_start,
            claude.interactive_resume,
            claude.headless_resume,
        ];
        let config = |body: &str| {
            std::fs::write(home.join("config.json"), body).unwrap();
        };
        // (full, turn-state-only) flags in one resolved command.
        let carries = |command: &str| {
            let resolved = for_box(command, "web-main");
            let flags = resolved.matches("--plugin-dir").count();
            let full = resolved
                .matches("--plugin-dir '/fleet-root-example/.skein/plugin'")
                .count();
            let narrow = resolved
                .matches("--plugin-dir '/fleet-root-example/.skein/plugin-turn-state'")
                .count();
            assert_eq!(flags, full + narrow, "half a flag left behind: {resolved}");
            assert!(!resolved.contains("{plugin}"), "{resolved}");
            (full, narrow)
        };
        for (body, env_value, on) in [
            ("{}", None, true),
            (r#"{"box_plugin": true}"#, None, true),
            (r#"{"box_plugin": false}"#, None, false),
            (r#"{"box_plugin": true}"#, Some("off"), false),
            (r#"{"box_plugin": false}"#, Some("on"), false),
        ] {
            config(body);
            match env_value {
                Some(v) => env.set("SKEIN_BOX_PLUGIN", v),
                None => env.unset("SKEIN_BOX_PLUGIN"),
            };
            for command in starts {
                let halves = command.split("||").count();
                assert_eq!(
                    carries(command),
                    if on { (halves, 0) } else { (0, halves) },
                    "config {body}, $SKEIN_BOX_PLUGIN {env_value:?}: {}",
                    for_box(command, "web-main")
                );
            }
        }
        // Off changes the directory and nothing else.
        config(r#"{"box_plugin": false}"#);
        env.unset("SKEIN_BOX_PLUGIN");
        assert_eq!(
            for_box(claude.interactive_resume, "web-main"),
            "claude --name 'web-main' --plugin-dir '/fleet-root-example/.skein/plugin-turn-state' \
             --continue || claude --name 'web-main' --plugin-dir \
             '/fleet-root-example/.skein/plugin-turn-state'"
        );
    }

    /// **The plugin the build carries is the one its argv names**: a manifest, the three resource
    /// hooks the design gives it and no others, a monitor, and the in-box tools' MCP server. These
    /// are its own files in `src/plugin/`; the turn-state hooks join them at install
    /// (`probes::plugin_install`, tested by `turn_state_hooks_load_whichever_way_the_switch_is_set`).
    ///
    /// What would make it fail: a plugin file missing from `PLUGIN_FILES` (the install would put a
    /// plugin with no hooks under `.skein`), a resource hook event added or dropped, or the
    /// `PreToolUse` matcher losing `Bash`. It also keeps the resource hooks away from `Stop`, where
    /// the turn-state set's `mailbox.sh stop-check` runs. And it fails if `.mcp.json` names a
    /// server other than the shipped `bin/skein-mcp`.
    #[test]
    fn the_plugin_carries_its_three_hooks_and_its_monitor() {
        let file = |rel: &str| {
            PLUGIN_FILES
                .iter()
                .find(|(r, _)| *r == rel)
                .unwrap_or_else(|| panic!("the plugin ships no {rel}"))
                .1
        };
        let manifest: serde_json::Value =
            serde_json::from_str(file(".claude-plugin/plugin.json")).unwrap();
        assert_eq!(manifest["name"], "skein");

        let hooks: serde_json::Value = serde_json::from_str(file("hooks/hooks.json")).unwrap();
        let events: Vec<&str> = hooks["hooks"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            events,
            vec!["PreToolUse", "SessionStart", "UserPromptSubmit"],
            "the plugin's hook events moved"
        );
        let matcher = hooks["hooks"]["PreToolUse"][0]["matcher"].as_str().unwrap();
        assert!(
            matcher.split('|').any(|m| m == "Bash"),
            "the hold no longer reaches Bash: {matcher}"
        );
        for event in &events {
            let command = hooks["hooks"][event][0]["hooks"][0]["command"]
                .as_str()
                .unwrap();
            assert!(
                command.contains("${CLAUDE_PLUGIN_ROOT}/bin/skein-resources"),
                "{event} runs something the plugin does not ship: {command}"
            );
        }

        let monitors: serde_json::Value =
            serde_json::from_str(file("monitors/monitors.json")).unwrap();
        assert_eq!(monitors[0]["name"], "resources");
        assert!(
            monitors[0]["command"]
                .as_str()
                .unwrap()
                .ends_with("/bin/skein-resources\" monitor"),
            "{}",
            monitors[0]
        );
        assert!(file("bin/skein-resources").starts_with("#!/usr/bin/env python3"));

        // The tools: registered by the plugin, and run from the plugin's own copy.
        let mcp: serde_json::Value = serde_json::from_str(file(".mcp.json")).unwrap();
        let servers = mcp["mcpServers"].as_object().expect("no mcpServers");
        assert_eq!(servers.len(), 1, "{mcp}");
        let args = servers["skein"]["args"].as_array().unwrap();
        assert_eq!(
            args[0], "${CLAUDE_PLUGIN_ROOT}/bin/skein-mcp",
            "the tools run something the plugin does not ship: {mcp}"
        );
        assert!(file("bin/skein-mcp").starts_with("#!/usr/bin/env python3"));
    }

    /// **The box guide has one source, and it tells a box's agent what it cannot find out for
    /// itself** (SKEIN-1365, SKEIN-1458, SKEIN-1615, SKEIN-1647). `hooks/guide.ts` puts the shipped
    /// `guide/box-guide.md` in the prompt whole, so this reads that copy: it is the only `guide/`
    /// file the plugin ships, it opens with its heading, and it names the wrapper for heavy work,
    /// the question tool, the shared folder, both rule tools and a repo-wide rule's scope. Until
    /// SKEIN-1458 named the first two, no box used either: the question tool is deferred, so an
    /// agent saw only its name.
    ///
    /// And the kit says it nowhere else: `agent-guide.sh` carries no guide text of its own (for a
    /// session with no hooks module it copies this same file, SKEIN-1661), and the kit spec has no
    /// `memory:` block, the two places the guide was said again.
    ///
    /// What would make it fail: a section deleted or a name reworded out of the guide; a second
    /// `guide/` file shipped, or the guide not shipped; a block of text put back into the kit's
    /// guide writer, or a `memory:` block back in the kit spec.
    #[test]
    fn the_box_guide_has_one_source_and_names_what_a_box_cannot_find_out() {
        let guides: Vec<_> = PLUGIN_FILES
            .iter()
            .filter(|(r, _)| r.starts_with("guide/"))
            .collect();
        assert_eq!(
            guides.iter().map(|(r, _)| *r).collect::<Vec<_>>(),
            ["guide/box-guide.md"],
            "the plugin ships the guide from more than one file, or not at all"
        );
        let guide = guides[0].1;
        assert!(
            guide.starts_with("# skein box guide\n"),
            "the guide does not open with its heading"
        );
        for name in [
            "skein-job run --",
            "skein_ask_person",
            "`~/shared`",
            "remember_rule",
            "change_rule",
            "scope `repo`",
            "skein_request_package",
            "skein_request_write",
            "skein_request_disk",
        ] {
            assert!(
                guide.contains(name),
                "the box guide does not name `{name}`, so no agent learns of it"
            );
        }

        let writer = include_str!("store/agent-guide.sh");
        assert!(
            !writer.contains("<<"),
            "the kit's guide writer writes a text of its own again"
        );
        assert!(
            !include_str!("kit/spec.yaml")
                .lines()
                .any(|l| l.starts_with("memory:")),
            "the kit spec carries a `memory:` block, a second copy of the guide"
        );
    }

    /// **The guide refresh tells the helper which plugin the session gets, and where the guide is**
    /// (SKEIN-1661): the plugin the caller chose, which is the one the start command is given, and
    /// the full variant's shipped [`BOX_GUIDE`], whichever variant that is. Without them the helper
    /// cannot tell a session with no hooks module from one with, and writes no guide for either.
    ///
    /// What would make it fail: the refresh dropping either argument, or naming another plugin than
    /// the one it was handed.
    #[test]
    fn the_guide_refresh_names_the_sessions_plugin_and_the_shipped_guide() {
        let _lock = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", "/fleet-root-example");
        let claude = resolve_runtime("claude");
        let narrow = turn_state_plugin_dir_under("/fleet-root-example");
        let guide = box_guide_under("/fleet-root-example");
        let setup = agent_instruction_setup(claude, &narrow, &guide);
        let guide = sh_quote(&format!("/fleet-root-example/.skein/plugin/{BOX_GUIDE}"));
        assert!(
            setup.contains(&format!(
                "{} {} {guide} ||",
                sh_quote(claude.instruction_override),
                sh_quote(&narrow)
            )),
            "{setup}"
        );
        assert!(
            for_box_with(claude.interactive_start, "b", &narrow).contains(&sh_quote(&narrow)),
            "the session is not given the plugin the refresh was told of"
        );
    }

    /// **The hooks module a box loads is the whole of it** (SKEIN-1359): `hooks/hooks.json` names
    /// a module the build ships, every file under `src/plugin/hooks/` ships with the bytes it has
    /// on disk, and every file a shipped module imports for its values ships too. A box gets only
    /// [`PLUGIN_FILES`], so a feature file written beside `register.tsx` and not listed there loads
    /// in `claude plugin test` and fails in every box.
    ///
    /// `import type` is left out of the last rule: the engine strips it, so `../types` (the
    /// `$.state` contract, which a box does not get) is imported that way, and it was measured
    /// loading from the shipped files alone.
    ///
    /// What would make it fail: a file in `src/plugin/hooks/` missing from `PLUGIN_FILES`, or
    /// listed there with other bytes; `modules` naming a file that is not shipped; or a shipped
    /// module importing a value from a file that is not.
    #[test]
    fn every_hooks_module_file_ships() {
        let shipped = |rel: &str| {
            PLUGIN_FILES
                .iter()
                .find(|(r, _)| *r == rel)
                .map(|(_, b)| *b)
        };
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugin/hooks");
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            let rel = format!("hooks/{name}");
            let on_disk = std::fs::read_to_string(&path).unwrap();
            assert_eq!(
                shipped(&rel),
                Some(on_disk.as_str()),
                "src/plugin/{rel} is not in PLUGIN_FILES as it is on disk"
            );
        }

        let hooks: serde_json::Value =
            serde_json::from_str(shipped("hooks/hooks.json").unwrap()).unwrap();
        let modules = hooks["modules"]
            .as_array()
            .expect("hooks.json names no module");
        assert_eq!(
            modules.len(),
            1,
            "the engine takes one hooks module: {modules:?}"
        );
        let entry = modules[0].as_str().unwrap();
        let entry = format!("hooks/{}", entry.trim_start_matches("./"));
        assert!(
            shipped(&entry).is_some(),
            "{entry} is named and not shipped"
        );

        // Every value import of a shipped module, resolved the way the engine resolves one: the
        // path as written, or with a code suffix added.
        const SUFFIXES: [&str; 9] = [
            "", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts",
        ];
        // A statement at a time rather than a line, so an import a formatter spread over several
        // lines is read whole: everything from one `import ` to its first `from '…'`.
        for (rel, body) in PLUGIN_FILES.iter().filter(|(r, _)| r.starts_with("hooks/")) {
            let statements = body
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            for statement in statements.split("import ").skip(1) {
                if statement.starts_with("type ") {
                    continue;
                }
                let Some(target) = statement
                    .split_once("from '")
                    .and_then(|(_, rest)| rest.split_once('\''))
                    .map(|(target, _)| target)
                else {
                    continue;
                };
                let Some(local) = target.strip_prefix("./") else {
                    assert!(
                        !target.starts_with('.'),
                        "{rel} imports {target}, outside hooks/, which a box may not have"
                    );
                    continue;
                };
                assert!(
                    SUFFIXES
                        .iter()
                        .any(|s| shipped(&format!("hooks/{local}{s}")).is_some()),
                    "{rel} imports {target}, which the plugin does not ship"
                );
            }
        }
    }

    /// A feature file hooks no event bare: the events several features watch are hooked once, in
    /// `register.tsx`, which calls each feature's `on<Event>` in a written order, and every hook a
    /// feature keeps names what it is for in a matcher (docs/decisions/skein-is-a-mod.md, "The
    /// shape a feature takes").
    ///
    /// `claude plugin validate --strict` (`tools/plugin-check.sh`, step 1) refuses a module that
    /// hooks one event bare twice. This holds the stronger rule, that only `register.tsx` hooks
    /// bare, so a feature's lone bare hook cannot stand until a second feature collides with it.
    ///
    /// What would make it fail: `on('session.start', async ($, e, next) => …)` or any other
    /// `on('<event>', <hook>)` with no matcher in a shipped `hooks/` file other than `register.tsx`.
    #[test]
    fn only_the_module_entry_hooks_an_event_bare() {
        for (rel, body) in PLUGIN_FILES.iter().filter(|(r, _)| {
            r.starts_with("hooks/")
                && *r != "hooks/register.tsx"
                && (r.ends_with(".ts") || r.ends_with(".tsx"))
        }) {
            let code = body
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            let mut hooks = 0;
            for (at, _) in code.match_indices("on('") {
                let before = code[..at].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '$') {
                    continue;
                }
                let rest = &code[at + "on('".len()..];
                let Some((event, after)) = rest.split_once("',") else {
                    continue;
                };
                hooks += 1;
                assert!(
                    after.trim_start().starts_with('{'),
                    "{rel} hooks {event} with no matcher; hook it in register.tsx and export an on<Event>"
                );
            }
            assert!(
                hooks > 0 || !body.contains("export function register"),
                "{rel} registers hooks this test found none of: it reads them wrong"
            );
        }
    }

    /// **An agent whose session is closed under it is on record as `closed`, and a session that is
    /// running, or that started since, is never written over** (SKEIN-1693).
    ///
    /// The real guard, run by a real tmux on a socket of this test's own, under both shells tmux
    /// can be given (`sh`, `bash`), with the plugin's own `box-launch.sh` and `box-self.sh` where
    /// the guard looks for them and the store found the way a box finds it. Each round: a session
    /// is made and at once remade, the way a restart does it (`kill-session`, `new-session`); after
    /// longer than the watcher takes to notice a shell gone, the record still says `started`, by
    /// the second session's shell. Then that session is killed: the record says `closed` and the
    /// agent's process is gone. Last, an agent that exits by itself: the record says `exited 0`,
    /// and still does once its session has gone.
    ///
    /// **What makes it fail:** `$$` dropped from the guard's `started` (no shell named, so no
    /// watcher, and the killed session stays `started`); the watcher not started, or started in the
    /// session's process group without SIGHUP ignored (the hangup that ends the agent ends it too);
    /// `closed` not checking that the record is still `started` (it writes over the `exited 0`);
    /// or not checking that it is the same shell's (it writes over the restarted session's start
    /// when the first session's watcher notices after it, which is run by hand, since how soon a
    /// watcher notices is `tail`'s to decide).
    #[test]
    fn an_agent_whose_session_is_killed_is_recorded_as_closed() {
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        use std::process::Command;
        use std::time::{Duration, Instant};
        if Command::new("tmux").arg("-V").output().is_err() {
            crate::testutil::skip("no tmux here, so there is no session to kill");
            return;
        }
        let dir = crate::testutil::tempdir();
        let dir: &Path = dir.as_ref();
        let fleet = dir.join(".box-script/fleet");
        let project = dir.join(".box-script/project");
        let script = |path: &Path, body: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let probe = fleet.join(".skein/plugin-turn-state/probe");
        script(&probe.join("box-launch.sh"), crate::probes::PROBE_LAUNCH_SH);
        script(&probe.join("box-self.sh"), crate::probes::BOX_SELF_SH);
        let store = dir.join("store");
        std::fs::create_dir_all(store.join("skein")).unwrap();
        std::fs::create_dir_all(project.join(".claude")).unwrap();
        std::os::unix::fs::symlink(store.join("skein"), project.join(".claude/skein")).unwrap();
        let record = store.join("status/thing-x.agent.json");
        let sock = dir.join("t.sock");

        // This test's tmux server, and nobody else's: its own socket, no config, and taken down
        // with everything in it however the test ends.
        struct Server(String);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = Command::new("tmux")
                    .args(["-S", &self.0, "kill-server"])
                    .env_remove("TMUX")
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
        let _server = Server(sock.display().to_string());
        let tmux = |shell: &str, args: &str| {
            let out = crate::testutil::box_shell(dir)
                .arg("-c")
                .arg(format!(
                    "tmux -S {} -f /dev/null {args}",
                    crate::util::sh_quote(&sock.display().to_string())
                ))
                .env_remove("TMUX")
                .env("SHELL", shell)
                .env("SKEIN_BOX", "thing-x")
                .env("PATH", "/usr/local/bin:/usr/bin:/bin")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "tmux {args}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let session = |command: &str| {
            format!(
                "new-session -d -s skein-agent -c {} {}",
                crate::util::sh_quote(&project.display().to_string()),
                crate::util::sh_quote(&guarded_agent_command("claude", command))
            )
        };
        let read = || -> serde_json::Value {
            std::fs::read_to_string(&record)
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or(serde_json::Value::Null)
        };
        let eventually = |ok: &dyn Fn(&serde_json::Value) -> bool| {
            let until = Instant::now() + Duration::from_secs(15);
            while !ok(&read()) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(50));
            }
            read()
        };
        // Longer than the watcher's own poll of a shell (`tail --pid`'s second) and its write.
        let settle = || std::thread::sleep(Duration::from_millis(2500));
        let alive = |pid: &str| {
            Command::new("kill")
                .args(["-0", pid])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        let started = |v: &serde_json::Value| v["event"] == "started" && v["pid"].is_u64();

        let mut wrong: Vec<String> = Vec::new();
        for shell in ["/bin/sh", "/bin/bash"] {
            let agent_pid = dir.join("agent.pid");
            let _ = std::fs::remove_file(&agent_pid);
            let _ = std::fs::remove_file(&record);
            // The agent: a process of its own that writes its pid and runs until it is stopped.
            let agent = format!("sh -c 'echo $$ >{}; exec sleep 300'", agent_pid.display());

            tmux(shell, &session(&agent));
            let first = eventually(&started);
            tmux(
                shell,
                &format!(r"kill-session -t skein-agent \; {}", session(&agent)),
            );
            let second = eventually(&|v| started(v) && v["pid"] != first["pid"]);
            settle();
            let now = read();
            if !started(&now) || now["pid"] != second["pid"] || now["pid"] == first["pid"] {
                wrong.push(format!(
                    "{shell}: a session remade at once read {now} after it settled, not the \
                     second start (first {first}, second {second})"
                ));
            }
            // How soon the first session's watcher notices its shell gone is `tail`'s to decide
            // (a second's poll, or at once), so the order above is not the test's to choose. A
            // watcher that noticed only now, after the second start, is run by hand.
            let late = crate::testutil::box_shell(dir)
                .arg("-c")
                .arg(format!(
                    "bash \"$SKEIN_FLEET_ROOT/.skein/plugin-turn-state/probe/box-launch.sh\" \
                     closed claude {}",
                    first["pid"]
                ))
                .env("SKEIN_BOX", "thing-x")
                .env("PATH", "/usr/local/bin:/usr/bin:/bin")
                .status()
                .unwrap();
            let now = read();
            if !late.success() || !started(&now) || now["pid"] != second["pid"] {
                wrong.push(format!(
                    "{shell}: the first session's watcher, late, left {now} in place of the second \
                     start {second}"
                ));
            }
            let pid = std::fs::read_to_string(&agent_pid).unwrap_or_default();
            let pid = pid.trim().to_string();
            if pid.is_empty() || !alive(&pid) {
                wrong.push(format!(
                    "{shell}: the running session's agent is not running"
                ));
            }

            tmux(shell, "kill-session -t skein-agent");
            let closed = eventually(&|v| v["event"] == "closed");
            if (
                closed["event"].as_str(),
                closed["agent"].as_str(),
                closed["box"].as_str(),
                closed["code"].is_null(),
            ) != (Some("closed"), Some("claude"), Some("thing-x"), true)
            {
                wrong.push(format!(
                    "{shell}: once its session was killed, the record was {closed}"
                ));
            }
            let until = Instant::now() + Duration::from_secs(5);
            while !pid.is_empty() && alive(&pid) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(50));
            }
            if !pid.is_empty() && alive(&pid) {
                wrong.push(format!(
                    "{shell}: the agent ({pid}) still runs after its session was killed"
                ));
            }

            // An agent that returns: its own shell says so, and nothing says otherwise after.
            tmux(shell, &session("true"));
            let exited = eventually(&|v| v["event"] == "exited");
            settle();
            let now = read();
            if (now["event"].as_str(), now["code"].as_i64()) != (Some("exited"), Some(0)) {
                wrong.push(format!(
                    "{shell}: an agent that exited 0 read {exited}, then {now} once its session \
                     had gone"
                ));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
