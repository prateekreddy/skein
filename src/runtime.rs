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

/// The runtime a box runs when nobody picked one for it: [`default_agent`].
///
/// **A per-box pick, and one default** (the owner, 2026-09-27). A repo used to carry its own
/// runtime, and the fleet had a Default agent setting; that setting went with the old page's New
/// box dialog (SKEIN-1735), so the default is the one runtime this build has.
pub(crate) fn fleet_default_runtime() -> String {
    default_agent()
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

/// What a claude session started by the `|| claude` fallback of `interactive_resume` is told at
/// start, in its system prompt (SKEIN-1882): that it is not the conversation it replaced, and that
/// whatever that one scheduled is gone. A macro so `concat!` can spell it into
/// `interactive_resume`, where it is single-quoted: it must hold no `'`.
macro_rules! resume_failed_note {
    () => {
        "skein started this conversation new because claude --continue exited with an error: \
         either this box had no earlier conversation to continue, or the earlier one could not be \
         opened. None of an earlier conversation is in this context, and any \
         job it scheduled with CronCreate or ScheduleWakeup did not come back. If there was one, \
         its transcript is the most recent .jsonl file under ~/.claude/projects/ for this \
         directory, other than the one for this conversation: read it before redoing work it may \
         have finished, and schedule again any job that still matters."
    };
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
    /// The first interactive start of a new box given a first task (SKEIN-1675): a fresh
    /// conversation that opens on that task. `{prompt}` is replaced with a shell-quoted value.
    pub(crate) interactive_first_task: &'static str,
}

pub(crate) static RUNTIME_ADAPTERS: &[RuntimeAdapter] = &[RuntimeAdapter {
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
    // plugin, loaded from the read-only build for this session only (box-plugin.md §2.1, SKEIN-1056).
    // Passed by the launcher's argv rather than installed into settings, so a box cannot unload
    // it and no box can remove it from another. `{plugin}` is resolved by [`for_box_with`].
    interactive_start: "claude --name '{box}' --plugin-dir {plugin}",
    // `|| claude` is not belt-and-braces: a box can legitimately have nothing to continue — a
    // box whose transcript was cleared, a session killed before its first turn. There `claude --continue` exits with
    // "No conversation found", the tmux session dies with it, and every reconnect replayed that
    // same failure. Fall back to a fresh conversation.
    //
    // **Only when `--continue` fails at once** (SKEIN-1892, the owner's answer): within
    // 15 s of starting it (`-lt 15`). Measured on 2.1.332, `--continue` with nothing to
    // continue, or with a transcript it cannot read, says "No conversation found to continue" and
    // exits 1 in about 2 s; a session that opened and ended later can exit 1 too, so the status
    // cannot tell the two apart and the time does. A later non-zero exit is the session's own:
    // `(exit N)` hands its status to the guard, which keeps the shell and records `exited N`, and
    // the board says it as it says any exit. Starting a new conversation there would bury the
    // error under a fresh session. `date +%s` and `$(( ))` only: tmux runs this with `sh`.
    //
    // **And never quietly** (SKEIN-1882). The fallback also runs when the conversation it
    // should have continued could not be opened, and then the earlier
    // conversation and every job it scheduled are gone: measured on 2.1.332, a resumed session
    // gets its `CronCreate` jobs back from the transcript, and every job is session-only, even
    // one asked for with `durable: true` ("not written to disk, dies when Claude exits"). So the
    // fallback says so three times: a line in the pane for the person, with `--continue`'s
    // status, and `resume_failed_note!` in the new session's system prompt for the agent. The
    // note goes by `--append-system-prompt` rather than a file the plugin reads, because this
    // shell is the one place that knows the resume failed, the flag reaches a session given
    // either variant of the plugin, and there is no file left behind for a later session to
    // misread. It sends no turn: the session waits at its prompt as before.
    //
    // And the third time to the board (SKEIN-1892): `skein_launch started claude $$ <status>`,
    // the launch guard's own function ([`guarded_agent_command`], which every attach shell runs
    // this under), writes the launch record again for the same shell with the status as
    // `resume_failed`, which the row says while this new session runs and which its exit or a
    // closed session replaces. The status is kept first: `echo` sets `$?`.
    interactive_resume: concat!(
        "skein_t0=$(date +%s); ",
        "claude --name '{box}' --plugin-dir {plugin} --continue || { skein_continue=$?; ",
        "if [ $(( $(date +%s) - skein_t0 )) -lt 15 ]; then ",
        "echo \"skein: claude --continue exited $skein_continue, so this is a new conversation. ",
        "Anything an earlier one scheduled did not come back.\"; ",
        "skein_launch started claude $$ \"$skein_continue\"; ",
        "claude --name '{box}' --plugin-dir {plugin} --append-system-prompt '",
        resume_failed_note!(),
        "'; else (exit \"$skein_continue\"); fi; }"
    ),
    // Claude Code's one positional argument is the prompt its interactive session opens on.
    // After `--`, so a task that begins with `-` is the prompt and not an option: measured on
    // 2.1.332, `claude --bogus` is refused as an unknown option and `claude -- --bogus` is not.
    // No `--continue`: a box given a first task is new, so there is nothing to continue, and a
    // `|| claude` fallback would have to carry the task twice.
    interactive_first_task: "claude --name '{box}' --plugin-dir {plugin} -- {prompt}",
}];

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

/// Wrap the command that becomes a tmux session's agent process so a *failure to start* leaves the
/// window alive as a shell with the provider's error still on screen. Without it the window exits
/// instantly and the attach right behind it dies on tmux's own "can't find session", the real cause
/// already scrolled away — the shape a failed start kept taking.
/// Embedded single-quoted in the outer shell ([`crate::util::sh_quote`], in `agent_session_shell`),
/// so every word of it reaches tmux's shell as written here. It was embedded double-quoted until
/// SKEIN-1678, and so could hold no `$`: the outer shell would have expanded it first.
///
/// **It says what became of the agent's process** (SKEIN-1678): `box-launch.sh started` before the
/// command and `exited <status>` once it returns, into the box's own
/// `agent.json` report ([`crate::reports::LAUNCH`], SKEIN-1896)
/// (`signals::agent_launch`). An agent that never came up, or exited and left this shell, has no
/// session to say so, and the board used to learn it from the screen alone. A box whose plugin has
/// no `box-launch.sh` says nothing and starts its agent all the same. The `started` names this
/// shell (`$$`), so that a session closed under the agent, which kills this shell before it can say
/// `exited`, is said `closed` by the watcher `box-launch.sh` leaves for it (SKEIN-1693).
///
/// **It leaves the API keys as the session holds them.** It used to drop `ANTHROPIC_API_KEY` when
/// the box had a login (SKEIN-1334), because the session could still hold the sandbox's
/// placeholder. The start now removes the placeholder from every box
/// (`place::PLACEHOLDER_KEY`, SKEIN-1813),
/// so there is nothing left here to drop, and a key that is not the placeholder is somebody's own.
pub fn guarded_agent_command(agent: &str, command: &str) -> String {
    format!(
        "{LAUNCH_NOTE}skein_launch started {agent} $$; {command}; skein_rc=$?; skein_launch exited {agent} \"$skein_rc\"; [ \"$skein_rc\" = 0 ] || {{ echo; echo 'skein: {agent} could not start — see the error above; keeping this session as a shell'; exec bash -li; }}"
    )
}

/// How long `sandbox::agent_session_shell` waits for a missing agent CLI before saying it is
/// missing. Here rather than in `sandbox` so `probes` can name it without depending on `sandbox`.
pub(crate) const AGENT_CLI_WAIT_SECS: u32 = 20;

/// What the attach shell runs when the agent's CLI is still not on PATH after its wait
/// (`agent_session_shell`, SKEIN-1685): `box-launch.sh missing`, naming the command it looked for
/// and for how long, into the same `agent.json` report the guard writes. No guard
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
        r#"root="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"; helper="${{SKEIN_FLEET_ROOT:-/boxes}}/.skein/plugin-turn-state/probe/agent-guide.sh"; if [ -r "$helper" ] && . "${{SKEIN_FLEET_ROOT:-/boxes}}/.skein/plugin-turn-state/probe/box-self.sh" 2>/dev/null; then store="$(skein_box_store "$root")" && bash "$helper" "$store" {instruction} {override_} {plugin} {guide} || echo 'skein: durable agent guidance could not be refreshed' >&2; else echo 'skein: agent guide helper is unavailable; this box has no fleet .skein to run it from' >&2; fi"#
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
/// off** ([`box_plugin_on`]): the one with the turn-state hooks and nothing else. The plugin is
/// passed in, chosen by [`box_plugin`], because the caller hands the same choice to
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

/// Where skein's own box plugin is installed: under the fleet root's `.skein`, which every box
/// has bound read-only (box-plugin.md §2.1). Installed with the launcher on every start and heal, so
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
    // The in-box tools (box-plugin.md §2.3, SKEIN-1059): an MCP server over stdio, registered by the
    // plugin's own `.mcp.json`, so it loads and unloads with the plugin.
    (".mcp.json", include_str!("plugin/.mcp.json")),
    ("bin/skein-mcp", include_str!("plugin/bin/skein-mcp")),
    // The heavy-work wrapper (SKEIN-1388): `skein-job run -- <argv>` waits for a fleet slot and
    // runs the command as its own child, in the box's cgroup.
    ("bin/skein-job", include_str!("plugin/bin/skein-job")),
    // The repo's install lock (SKEIN-1431): `skein-lock [name] -- <argv>` runs the command under
    // an flock in the repo's tools area, which every box of the repo shares.
    ("bin/skein-lock", include_str!("plugin/bin/skein-lock")),
    // The port claim (SKEIN-1872): `skein-port 4173` prints the port this box should serve on, so
    // two boxes in the fleet's one network namespace never share one test server.
    ("bin/skein-port", include_str!("plugin/bin/skein-port")),
    // The shared-file claim (SKEIN-1873): `skein-claim ~/shared/notes.md` says this box is editing
    // it, or names the box that is, so two boxes do not overwrite each other's work there.
    ("bin/skein-claim", include_str!("plugin/bin/skein-claim")),
    // More time before a restart this box has notice of (SKEIN-1428): `skein-more-time 7 "why"`.
    (
        "bin/skein-more-time",
        include_str!("plugin/bin/skein-more-time"),
    ),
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
    // How permask.ts and keeper.ts file an envelope into the box's outbox (SKEIN-1517).
    ("hooks/outbox.ts", include_str!("plugin/hooks/outbox.ts")),
    ("hooks/band.tsx", include_str!("plugin/hooks/band.tsx")),
    ("hooks/keeper.ts", include_str!("plugin/hooks/keeper.ts")),
    // The agent searches its rules and the repo's memory files by words (SKEIN-1525).
    ("hooks/recall.ts", include_str!("plugin/hooks/recall.ts")),
    ("hooks/guide.ts", include_str!("plugin/hooks/guide.ts")),
    (
        "hooks/housekeeping.ts",
        include_str!("plugin/hooks/housekeeping.ts"),
    ),
    ("hooks/tracker.ts", include_str!("plugin/hooks/tracker.ts")),
    // An idle agent woken with the owner's answer to its question (SKEIN-1467).
    ("hooks/wake.ts", include_str!("plugin/hooks/wake.ts")),
    // What else wakes it (SKEIN-1368): CI finishing on a commit it pushed, and the usage limit its
    // last turn stopped on resetting, with the pacing that holds wakes back as a limit nears.
    ("hooks/ci.ts", include_str!("plugin/hooks/ci.ts")),
    ("hooks/limit.ts", include_str!("plugin/hooks/limit.ts")),
    // A failed tool result that hit one of skein's walls says which, in one line (SKEIN-1620).
    ("hooks/walls.ts", include_str!("plugin/hooks/walls.ts")),
    // The agent's own question, answered from the Inbox while its dialog is open; the owner's
    // notification; the calls skein allows in a box's own tree and caches (SKEIN-1369).
    ("hooks/dialog.ts", include_str!("plugin/hooks/dialog.ts")),
    ("hooks/notify.ts", include_str!("plugin/hooks/notify.ts")),
    ("hooks/allow.ts", include_str!("plugin/hooks/allow.ts")),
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

    /// **An agent session keeps the API key its session holds, login or no login** (SKEIN-1813).
    /// The launcher removes the sandbox's placeholder from every box at start, so a key that is
    /// still there is somebody's own, and the guard must not take it away because a login exists.
    ///
    /// Run through both shells the guard really passes through: the outer one that embeds it
    /// single-quoted (the attach shell's `tmux new-session …`), and the one tmux runs it with.
    ///
    /// What would make it fail: the guard unsetting `ANTHROPIC_API_KEY` again, whether when a login
    /// exists (the `claude login` row) or always (both rows).
    #[test]
    fn an_agent_session_keeps_the_key_its_session_holds_with_or_without_a_login() {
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
                .env("ANTHROPIC_API_KEY", "skein-test-own-key")
                .output()
                .expect("run sh");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let anthropic = "ANTHROPIC_API_KEY=skein-test-own-key";
        for (what, claude) in [("no login", false), ("claude login", true)] {
            let seen = run(claude);
            assert!(
                seen.contains(anthropic),
                "with {what}, the agent session lost the key its session held: {seen:?}"
            );
        }
    }

    /// **A failed `--continue` says so, in the pane and to the session that replaces it**
    /// (SKEIN-1882). Before, `|| claude` started a fresh conversation without a word, and every
    /// job the lost one had scheduled was gone with nobody told.
    ///
    /// The resolved `interactive_resume`, inside the real guard, run through both shells it
    /// passes through (the attach shell's single-quoted embedding, then tmux's `sh -c`), with a
    /// stub `claude` that records each argv, one argument per line, and fails `--continue` or not.
    /// The fleet root is pinned at a temp dir, so the guard's `box-launch.sh` is not found and
    /// nothing is written to a real fleet's record.
    ///
    /// **What makes it fail:** the fallback a bare `|| claude` again (no line, no note); the line's
    /// `$?` lost, or expanded by the outer shell (the status printed is not 1); the note quoted so
    /// that a shell splits or alters it (the argument the stub receives is not
    /// `resume_failed_note!` whole), which a `'` in its text would do; or the fallback run after a
    /// `--continue` that worked (`;` for `||`), which starts a second claude.
    #[test]
    fn a_failed_continue_says_so_in_the_pane_and_to_the_new_session() {
        let claude = runtime_adapter("claude").unwrap();
        let run = |continue_fails: bool| -> (String, Vec<Vec<String>>) {
            let dir = crate::testutil::tempdir();
            let dir: &std::path::Path = dir.as_ref();
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let log = dir.join("argv");
            let fail = if continue_fails { 1 } else { 0 };
            crate::testutil::write_executable(bin.join("claude"), format!(
                    "#!/bin/sh\n{{ for a in \"$@\"; do printf '%s\\n' \"$a\"; done; echo ---; }} >>'{log}'\n\
                     for a in \"$@\"; do [ \"$a\" = --continue ] && exit {fail}; done\nexit 0\n",
                    log = log.display()
                ));
            let command = guarded_agent_command(
                "claude",
                &claude
                    .interactive_resume
                    .replace("{box}", "web-main")
                    .replace("{plugin}", "/p"),
            );
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("sh -c {}", crate::util::sh_quote(&command)))
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("HOME", dir)
                .env("SKEIN_FLEET_ROOT", dir.join("fleet"))
                .output()
                .expect("run sh");
            let argvs = std::fs::read_to_string(&log)
                .unwrap_or_default()
                .split("---\n")
                .filter(|a| !a.is_empty())
                .map(|a| a.lines().map(str::to_string).collect())
                .collect();
            (String::from_utf8_lossy(&out.stdout).into_owned(), argvs)
        };

        let (said, argvs) = run(true);
        assert!(
            said.contains("skein: claude --continue exited 1, so this is a new conversation."),
            "a failed --continue started a new conversation without a line saying so: {said:?}"
        );
        assert_eq!(argvs.len(), 2, "{argvs:?}");
        let fresh = &argvs[1];
        assert!(!fresh.iter().any(|a| a == "--continue"), "{fresh:?}");
        let note = fresh
            .iter()
            .position(|a| a == "--append-system-prompt")
            .and_then(|i| fresh.get(i + 1));
        assert_eq!(
            note.map(String::as_str),
            Some(resume_failed_note!()),
            "the new session was not told, whole, that it replaced a lost one: {fresh:?}"
        );

        let (said, argvs) = run(false);
        assert_eq!(
            argvs.len(),
            1,
            "a --continue that worked started a second claude: {argvs:?}"
        );
        assert!(!said.contains("skein: claude --continue"), "{said:?}");
    }

    /// **Every `claude` the adapter can start carries skein's plugin**, both halves of every `||`,
    /// and the placeholder resolves to the read-only build's copy under the fleet root.
    ///
    /// What would make it fail: dropping `--plugin-dir {plugin}` from any of the three strings, or
    /// from the fallback half of one (a box whose `--continue` finds nothing would then start
    /// without the plugin); or `for_box_with` leaving `{plugin}` unresolved.
    #[test]
    fn every_claude_the_adapter_starts_loads_skeins_plugin() {
        let claude = runtime_adapter("claude").unwrap();
        for (what, command) in [
            ("interactive_start", claude.interactive_start),
            ("interactive_resume", claude.interactive_resume),
            ("interactive_first_task", claude.interactive_first_task),
        ] {
            // Each half starts one claude, the fallback after the line it prints first.
            let starts: Vec<&str> = command.split("||").map(str::trim).collect();
            for start in starts {
                assert!(
                    start.matches("claude --name ").count() == 1
                        && start.contains("claude --name '{box}' --plugin-dir {plugin}"),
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
        let resolved = for_box_with(claude.interactive_resume, "web-main", &box_plugin());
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

    /// **The fleet's switch decides which variant of the plugin a session's argv names**, for both
    /// starts that resume, and `$SKEIN_BOX_PLUGIN=off` holds it off (SKEIN-1058) — but `=on` never beats
    /// a switch the person turned off (`config::env_holds_off`).
    /// On names the full plugin; off names the turn-state one (SKEIN-1062). Every `claude` carries
    /// exactly one `--plugin-dir` either way.
    ///
    /// Written through the real `config.json` in a pinned `$SKEIN_HOME`, the file the Settings
    /// route writes. What would make it fail: `for_box_with`'s caller not reading the value (every "off" case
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
        let starts = [claude.interactive_start, claude.interactive_resume];
        let config = |body: &str| {
            std::fs::write(crate::state::home::config(&home), body).unwrap();
        };
        // (full, turn-state-only) flags in one resolved command.
        let carries = |command: &str| {
            let resolved = for_box_with(command, "web-main", &box_plugin());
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
                    for_box_with(command, "web-main", &box_plugin())
                );
            }
        }
        // Off changes the directory and nothing else.
        config(r#"{"box_plugin": false}"#);
        env.unset("SKEIN_BOX_PLUGIN");
        assert_eq!(
            for_box_with(claude.interactive_resume, "web-main", &box_plugin()),
            claude
                .interactive_resume
                .replace("{box}", "web-main")
                .replace("{plugin}", "'/fleet-root-example/.skein/plugin-turn-state'")
        );
    }

    /// **The plugin the build carries is the one its argv names**: a manifest, the four resource
    /// hooks the design gives it and no others, a monitor, and the in-box tools' MCP server. These
    /// are its own files in `src/plugin/`; the turn-state hooks join them at install
    /// (`probes::plugin_install`, tested by `turn_state_hooks_load_whichever_way_the_switch_is_set`).
    ///
    /// What would make it fail: a plugin file missing from `PLUGIN_FILES` (the install would put a
    /// plugin with no hooks under `.skein`), a resource hook event added or dropped, or the
    /// `PreToolUse` matcher losing `Bash`. The resource hook on `Stop` only marks the turn over for
    /// the monitor and prints nothing, so it never blocks a stop beside the turn-state set's
    /// `mailbox.sh stop-check` (`resource_signal`'s
    /// `the_monitor_keeps_quiet_while_the_turn_is_over_and_says_each_change_once` reads its output).
    /// And it fails if `.mcp.json` names a server other than the shipped `bin/skein-mcp`.
    #[test]
    fn the_plugin_carries_its_four_hooks_and_its_monitor() {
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
            vec!["PreToolUse", "SessionStart", "Stop", "UserPromptSubmit"],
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
    /// the question tool, the shared folder, both rule tools and a repo-wide rule's scope, the port
    /// claim and committing by explicit path, two lessons boxes kept relearning (SKEIN-1876). Until
    /// SKEIN-1458 named the first two, no box used either: the question tool is deferred, so an
    /// agent saw only its name.
    ///
    /// The kit says it nowhere else: for a session with no hooks module `agent-guide.sh` copies
    /// this same file, byte for byte (SKEIN-1661), which `kit`'s
    /// `the_box_guide_is_in_claude_md_only_when_the_hooks_module_will_not_load` runs.
    ///
    /// What would make it fail: a section deleted or a name reworded out of the guide; a second
    /// `guide/` file shipped, or the guide not shipped.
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
            "skein_repo",
            "skein-port",
            "git commit -- <paths>",
        ] {
            assert!(
                guide.contains(name),
                "the box guide does not name `{name}`, so no agent learns of it"
            );
        }
    }

    /// **Every `skein-job` option the box guide names is one the shipped `skein-job` takes**
    /// (SKEIN-1423). The guide tells every box how to ask for cores, and an option `skein-job`
    /// does not know answers with its usage and runs nothing, so a box that followed a misspelt
    /// guide would never start its job.
    ///
    /// The options are the backticked `--` words of the guide's "Heavy work" section that are all
    /// lower case: `skein-job`'s are, and `--strictPort` there is Vite's. Each is asked of the
    /// shipped script itself, run with the option (and a value, where the guide writes one after
    /// it anywhere in the section) and then `--class` set to a class that does not exist: an option it takes is parsed and
    /// the run stops at the class, which it checks before it queues or runs anything; an option it
    /// does not take stops at its usage.
    ///
    /// What would make it fail: the guide naming an option `skein-job` does not have (`--core`,
    /// `--minimum`), or `skein-job` dropping one the guide names; the section naming none.
    #[test]
    fn every_skein_job_option_the_box_guide_names_is_one_it_takes() {
        let guide = include_str!("plugin/guide/box-guide.md");
        let section = guide
            .split("\n## ")
            .find(|s| s.starts_with("Heavy work"))
            .expect("the guide has no Heavy work section");
        // Each option, and whether the guide writes a value after it anywhere (`--cores N`).
        let mut options: std::collections::BTreeMap<String, bool> = Default::default();
        for span in section.split('`').skip(1).step_by(2) {
            let words: Vec<&str> = span.split_whitespace().collect();
            for (i, word) in words.iter().enumerate() {
                let Some(name) = word.strip_prefix("--") else {
                    continue;
                };
                if name.is_empty()
                    || !name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                {
                    continue;
                }
                let valued = words
                    .get(i + 1)
                    .is_some_and(|v| v.chars().all(|c| c.is_ascii_uppercase()));
                *options.entry(word.to_string()).or_default() |= valued;
            }
        }
        assert!(
            options.len() >= 2,
            "read {options:?} out of the guide's Heavy work section, so this checks nothing"
        );

        let dir = crate::testutil::tempdir();
        let script = dir.join("skein-job");
        let body = PLUGIN_FILES
            .iter()
            .find(|(rel, _)| *rel == "bin/skein-job")
            .expect("the plugin ships skein-job")
            .1;
        std::fs::write(&script, body).unwrap();
        for (option, valued) in &options {
            let mut args = vec!["run", option.as_str()];
            if *valued {
                args.push("1");
            }
            args.extend(["--class", "not-a-class", "--", "true"]);
            let out = std::process::Command::new("python3")
                .arg(&script)
                .args(&args)
                .env_remove("SKEIN_JOB_ID")
                .output()
                .expect("python3 runs skein-job");
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(
                said.contains("unknown class 'not-a-class'"),
                "the box guide names `{option}`, and skein-job does not take it: {args:?} said \
                 {said}"
            );
        }
    }

    /// **The box guide stays under 600 words** (SKEIN-1876). Every box carries it whole in its
    /// system prompt, so each line it grows by is read by every box on every session; it says only
    /// what a box cannot find out from a tool's own text, a command's `--help` or the message a
    /// wall answers with. Words are counted as `wc -w` counts them, by whitespace.
    ///
    /// What would make it fail: the guide grown to 600 words or more.
    #[test]
    fn the_box_guide_stays_under_600_words() {
        let guide = include_str!("plugin/guide/box-guide.md");
        let words = guide.split_whitespace().count();
        assert!(
            words < 600,
            "the box guide is {words} words; it must stay under 600, so cut before adding"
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
    /// when the first session's watcher notices after it, which is run by hand, since a watcher
    /// notices only at its next once-a-second poll).
    #[test]
    fn an_agent_whose_session_is_killed_is_recorded_as_closed() {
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
            crate::testutil::write_executable(path, body);
        };
        let probe = fleet.join(".skein/plugin-turn-state/probe");
        script(&probe.join("box-launch.sh"), crate::probes::PROBE_LAUNCH_SH);
        script(&probe.join("box-self.sh"), crate::probes::BOX_SELF_SH);
        let store = dir.join("store");
        std::fs::create_dir_all(store.join("skein")).unwrap();
        std::fs::create_dir_all(project.join(".claude")).unwrap();
        std::os::unix::fs::symlink(store.join("skein"), project.join(".claude/skein")).unwrap();
        // The box's own reports, which the launcher makes (SKEIN-1896).
        let record = dir
            .join(".box-script/fleet")
            .join(".skein/reports/thing-x/agent.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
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
        // Longer than the watcher's own poll of a shell (its once-a-second `kill -0`) and its write.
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
            // The first session's watcher notices its shell gone at its next poll, up to a second
            // later, so the order above is not the test's to choose. A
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

    /// **A watcher waiting on a shell costs no CPU, and says `closed` once the shell goes**
    /// (SKEIN-2022).
    ///
    /// The plugin's own `box-launch.sh watch`, started as a child of the test against a `sleep`
    /// the test owns, with a `started` record by that pid in place. Its CPU, its own and that of
    /// every process under it (`utime + stime + cutime + cstime` from `/proc/<pid>/stat`, in the
    /// kernel's fixed 100 Hz clock ticks), is read before and after three seconds of waiting. Then the shell is
    /// killed, and the record must read `closed` and the watcher must exit.
    ///
    /// **What makes it fail:** the wait put back as `tail --pid="$pid" -f /dev/null`, which uutils
    /// tail 0.8 serves with a busy poll, about seven ticks in the three seconds (measured);
    /// the loop's `read -rt 1` dropped, so it spins on `kill -0`; or the loop not ending when the
    /// shell does, so `closed` never arrives.
    #[test]
    fn a_waiting_watcher_costs_no_cpu_and_still_says_closed() {
        use std::path::Path;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};
        if !Path::new("/proc/self/stat").exists() {
            crate::testutil::skip("no /proc here, so a process's CPU cannot be read");
            return;
        }
        let dir = crate::testutil::tempdir();
        let dir: &Path = dir.as_ref();
        let fleet = dir.join(".box-script/fleet");
        let project = dir.join(".box-script/project");
        let probe = fleet.join(".skein/plugin-turn-state/probe");
        std::fs::create_dir_all(&probe).unwrap();
        crate::testutil::write_executable(
            probe.join("box-launch.sh"),
            crate::probes::PROBE_LAUNCH_SH,
        );
        crate::testutil::write_executable(probe.join("box-self.sh"), crate::probes::BOX_SELF_SH);
        let store = dir.join("store");
        std::fs::create_dir_all(store.join("skein")).unwrap();
        std::fs::create_dir_all(project.join(".claude")).unwrap();
        std::os::unix::fs::symlink(store.join("skein"), project.join(".claude/skein")).unwrap();
        let record = fleet.join(".skein/reports/thing-x/agent.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();

        // The test's own processes, killed however it ends.
        struct Reap(Vec<std::process::Child>);
        impl Drop for Reap {
            fn drop(&mut self) {
                for child in &mut self.0 {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let mut reap = Reap(Vec::new());
        reap.0
            .push(Command::new("sleep").arg("300").spawn().unwrap());
        let shell = reap.0[0].id();
        std::fs::write(
            &record,
            format!(
                "{{\"box\":\"thing-x\",\"from\":\"launch\",\"agent\":\"claude\",\
                 \"event\":\"started\",\"code\":null,\"pid\":{shell},\
                 \"ts\":\"2026-12-22T00:00:00Z\"}}\n"
            ),
        )
        .unwrap();
        reap.0.push(
            crate::testutil::box_shell(dir)
                .arg(probe.join("box-launch.sh"))
                .args(["watch", "claude", &shell.to_string()])
                .env("SKEIN_BOX", "thing-x")
                .env("PATH", "/usr/local/bin:/usr/bin:/bin")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let watcher = reap.0[1].id();
        // A process's CPU and that of every process under it: a child still running is not in
        // its parent's `cutime` until it is reaped, and a `tail` the watcher waits in is one.
        fn ticks(pid: u32) -> u64 {
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                return 0;
            };
            // After the `)` that ends the command name: state is field 3, utime field 14.
            let rest = &stat[stat.rfind(')').unwrap() + 2..];
            let fields: Vec<&str> = rest.split_whitespace().collect();
            let own: u64 = fields[11..15]
                .iter()
                .map(|f| f.parse::<u64>().unwrap())
                .sum();
            let tasks = std::fs::read_dir(format!("/proc/{pid}/task"))
                .into_iter()
                .flatten();
            let children = tasks
                .flatten()
                .filter_map(|task| std::fs::read_to_string(task.path().join("children")).ok())
                .collect::<String>();
            own + children
                .split_whitespace()
                .filter_map(|child| child.parse::<u32>().ok())
                .map(ticks)
                .sum::<u64>()
        }
        assert!(
            Path::new(&format!("/proc/{watcher}/task/{watcher}/children")).exists(),
            "this kernel does not list a process's children, so the CPU of what the watcher \
             runs cannot be counted"
        );
        let ticks = || ticks(watcher);

        std::thread::sleep(Duration::from_millis(500));
        let before = ticks();
        std::thread::sleep(Duration::from_secs(3));
        let spent = ticks() - before;
        assert!(
            spent <= 2,
            "a watcher waiting three seconds on a live shell spent {spent} clock ticks of CPU, \
             where waiting should cost none"
        );

        reap.0[0].kill().unwrap();
        reap.0[0].wait().unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let read = || std::fs::read_to_string(&record).unwrap_or_default();
        while !read().contains("\"event\":\"closed\"") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        let now = read();
        assert!(
            now.contains("\"agent\":\"claude\",\"event\":\"closed\",\"code\":null"),
            "the shell was killed and the watcher left {now}"
        );
        while reap.0[1].try_wait().unwrap().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            reap.0[1].try_wait().unwrap().is_some(),
            "the watcher still runs after saying closed"
        );
    }

    /// **A resume that failed at once is on the launch record while the new conversation runs,
    /// and one that failed later is the session's own exit** (SKEIN-1892).
    ///
    /// The resolved `interactive_resume` inside the real guard, run by `sh` the way tmux runs it,
    /// with the plugin's own `box-launch.sh` and `box-self.sh` where the guard looks for them and
    /// the store found the way a box finds it. A stub `claude` logs each start; for `--continue`
    /// it copies the record, may sleep, and exits with the status it is given, and otherwise
    /// copies the record as it stands while the new session runs, since the guard's `exited`
    /// replaces it once it returns.
    ///
    /// * `--continue` exits 7 at once: the record says `started` by the same shell with
    ///   `resume_failed` 7 while the new session runs, and `exited 0` after it.
    /// * `--continue` works: no `resume_failed`.
    /// * `--continue` exits 1 after the window, which this test shortens from 15 s to 1 s by
    ///   rewriting the `-lt 15` it is spelled as: one claude only, no pane line, and the record
    ///   says `exited 1`, which the board says as any exit.
    ///
    /// **What makes it fail:** the fallback not calling `skein_launch` (the record still says the
    /// first `started`, with no `resume_failed`); the status taken after the `echo` (0, which the
    /// reader refuses); `box-launch.sh` not writing the fourth word; the second `started` naming
    /// another shell than the first; the time not checked (a late failure starts a second claude);
    /// or a late failure's status lost (`exited 0`) or ended with `exit`, which ends the guard's
    /// shell before it can say `exited`.
    #[test]
    fn a_failed_resume_is_on_the_launch_record_while_the_new_session_runs() {
        use std::path::Path;
        let dir = crate::testutil::tempdir();
        let dir: &Path = dir.as_ref();
        let script = |path: &Path, body: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            crate::testutil::write_executable(path, body);
        };
        let probe = dir.join(".box-script/fleet/.skein/plugin-turn-state/probe");
        script(&probe.join("box-launch.sh"), crate::probes::PROBE_LAUNCH_SH);
        script(&probe.join("box-self.sh"), crate::probes::BOX_SELF_SH);
        let store = dir.join("store");
        let project = dir.join(".box-script/project");
        std::fs::create_dir_all(store.join("skein")).unwrap();
        std::fs::create_dir_all(project.join(".claude")).unwrap();
        std::os::unix::fs::symlink(store.join("skein"), project.join(".claude/skein")).unwrap();
        // The box's own reports, which the launcher makes (SKEIN-1896).
        let record = dir
            .join(".box-script/fleet")
            .join(".skein/reports/thing-x/agent.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        let seen = dir.join("seen.json");
        let first = dir.join("first.json");
        let starts = crate::state::starts::dir(dir);
        let resume = for_box_with(
            runtime_adapter("claude").unwrap().interactive_resume,
            "thing-x",
            "/p",
        );
        struct Run {
            before: serde_json::Value,
            running: serde_json::Value,
            after: serde_json::Value,
            starts: usize,
            pane: String,
        }
        let run = |resume: &str, fail: u8, sleep: u8| -> Run {
            for path in [&record, &seen, &first, &starts] {
                let _ = std::fs::remove_file(path);
            }
            script(
                &dir.join("bin/claude"),
                &format!(
                    "#!/bin/sh\necho start >>'{starts}'\n\
                     for a in \"$@\"; do [ \"$a\" = --continue ] && [ {fail} != 0 ] && \
                     {{ cat '{record}' >'{first}'; sleep {sleep}; exit {fail}; }}; done\n\
                     cat '{record}' >'{seen}'\nexit 0\n",
                    starts = starts.display(),
                    record = record.display(),
                    first = first.display(),
                    seen = seen.display()
                ),
            );
            let out = crate::testutil::box_shell(dir)
                .arg("-c")
                .arg(format!(
                    "sh -c {}",
                    crate::util::sh_quote(&guarded_agent_command("claude", resume))
                ))
                .env("SKEIN_BOX", "thing-x")
                .env(
                    "PATH",
                    format!("{}:/usr/local/bin:/usr/bin:/bin", dir.join("bin").display()),
                )
                .output()
                .unwrap();
            let read = |path: &Path| {
                std::fs::read_to_string(path)
                    .ok()
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .unwrap_or(serde_json::Value::Null)
            };
            Run {
                before: read(&first),
                running: read(&seen),
                after: read(&record),
                starts: std::fs::read_to_string(&starts)
                    .unwrap_or_default()
                    .lines()
                    .count(),
                pane: String::from_utf8_lossy(&out.stdout).into_owned(),
            }
        };

        let Run {
            before,
            running,
            after,
            starts: n,
            ..
        } = run(&resume, 7, 0);
        assert_eq!(
            (
                running["event"].as_str(),
                running["agent"].as_str(),
                running["resume_failed"].as_i64(),
                running["pid"].is_u64(),
            ),
            (Some("started"), Some("claude"), Some(7), true),
            "while the new conversation ran, the record did not say the resume failed: {running}"
        );
        assert_eq!(
            (before["event"].as_str(), before.get("resume_failed")),
            (Some("started"), None),
            "the guard's own start, before --continue ran: {before}"
        );
        assert_eq!(
            running["pid"], before["pid"],
            "the failed resume was said by another shell than the one that started the agent"
        );
        assert_eq!(
            (after["event"].as_str(), after["code"].as_i64(), n),
            (Some("exited"), Some(0), 2),
            "the new session's exit is the last word, after two starts: {after}"
        );

        let Run { running, .. } = run(&resume, 0, 0);
        assert_eq!(
            (running["event"].as_str(), running.get("resume_failed")),
            (Some("started"), None),
            "a resume that worked was said to have failed: {running}"
        );

        assert_eq!(
            resume.matches(" -lt 15 ]").count(),
            1,
            "the window is not spelled `-lt 15` once, so this test cannot shorten it: {resume}"
        );
        let Run {
            after,
            starts: n,
            pane,
            ..
        } = run(&resume.replace(" -lt 15 ]", " -lt 1 ]"), 1, 2);
        assert_eq!(
            (after["event"].as_str(), after["code"].as_i64(), n),
            (Some("exited"), Some(1), 1),
            "a --continue that failed after the window was not left as its own exit: {after}"
        );
        assert!(
            !pane.contains("so this is a new conversation"),
            "a late failure said it started a new conversation: {pane}"
        );
    }
}
