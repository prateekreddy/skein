//! What a place IS: the `Where` shape of an address, the `Place` that carries it, the `Purpose`
//! a placement records, and the two addresses that name a whole sandbox.

use super::*;

/// How a box's sandbox is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Where {
    /// A whole sandbox, addressed as itself. Nothing to enter — there is no box inside this
    /// address, so [`Place::enter`] contributes no hop and [`Place::tmux`] is the sandbox's own
    /// bare `tmux`.
    ///
    /// Every production caller names the **fleet's own sandbox**: `ensure_substrate`,
    /// `ensure_fleet_root`, `install_launcher` and `install_docker_config` all address the sandbox
    /// the boxes live in, through [`own_sandbox`]. skein's original per-box microVMs had this shape
    /// too — a box that *was* a sandbox named after it — and nothing resolves to that any more
    /// (`place_of` returns `None` for such a name), which is why the one thing this variant still
    /// has to decide is [`Place::unreachable_from_fleet`]: whether the sandbox named is the one
    /// this process is standing in.
    SandboxItself,
    /// The sandbox hosts several boxes. This one lives in a bwrap namespace anchored by `ns_pid`,
    /// with its own `/tmp` and `$HOME` bound in there.
    ///
    /// `ns_pid` is the box's **tmux server**, not the process that launched it. The launcher starts
    /// the session and exits — tmux double-forks away from it — so its pid names a corpse while the
    /// box runs happily. The server is the honest anchor: it is in the namespace, and it lives
    /// exactly as long as the box. Box alive ⇔ server alive ⇔ namespace joinable.
    ///
    /// Reaching in means joining that namespace. Both the user and mount namespaces have to be
    /// joined together — joining the mount namespace alone is refused — and credentials must be
    /// preserved, or `setgroups` fails for an unprivileged caller. Verified inside a real box;
    /// getting either detail wrong looks like a permissions bug rather than a missing flag.
    Shared {
        ns_pid: u32,
        /// The HOME a script runs with — the sandbox's own path, not a private directory.
        ///
        /// Explicit rather than inherited, because `nsenter` carries the caller's environment in and
        /// a script that reads `~` must read the box's view of it. The privacy is in the *mounts*:
        /// `box-session.sh` binds the few paths that must differ per box (`~/.claude.json`,
        /// `~/.claude`, `~/.config/sync`) and leaves the rest shared. Replacing HOME
        /// outright was the earlier design and it could not work — `claude` lives under `~/.local/bin`
        /// and its credentials under `~/.claude`, so the box had no agent to start.
        home: String,
        /// The box's checkout. Every script skein sends assumes it starts at the repo root.
        tree: String,
        /// The box's tmux socket, deliberately *outside* the private mounts so it is the same path
        /// inside and out. That is what lets skein list, attach to and kill a box's session from
        /// the sandbox without entering its namespace first — and `ns_pid` is that very server.
        sock: String,
        /// The proof that `ns_pid` is still the process skein recorded — see
        /// [`PlaceRecord::generation`] and [`PlaceRecord::ns_start`].
        ///
        /// Carried in the *address* rather than checked when the address is built, because a check
        /// that ran here would be a check with a gap after it: pids die, and a box that exited
        /// between the check and the `nsenter` would be entered as whatever took its number. The
        /// only place the answer cannot go stale is the same process that crosses, immediately
        /// before it crosses — so this rides along and [`Place::guard`] spends it there.
        generation: String,
        ns_start: u64,
    },
}

/// Where one box runs.
///
/// `sandbox` is the sbx name to exec into; `name` is the box. Under [`Where::SandboxItself`] there
/// is no box — the two are the same string — and this type exists precisely so that they need not
/// stay equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub sandbox: String,
    pub at: Where,
}

pub use crate::state::places::Purpose;

/// A whole sandbox, addressed as itself — [`Where::SandboxItself`].
///
/// **What every production caller passes is the fleet's own sandbox**, which is how [`crate::fleet`]
/// provisions and heals the sandbox the boxes live in. The name is a hangover from skein's original
/// model, where a box owned a sandbox named after it; nothing resolves a box that way now.
///
/// It is also what the argv builders use for a name `place_of` rejects: they used to interpolate
/// the name directly and had no failure path, so refusing here would turn a bad name from a command
/// that fails in the box into a panic in the server. Such an address reaches
/// [`Place::unreachable_from_fleet`], which refuses it in-band rather than aiming it at whatever
/// sandbox skein happens to be standing in.
pub fn own_sandbox(name: &str) -> Place {
    Place {
        name: name.to_string(),
        sandbox: name.to_string(),
        at: Where::SandboxItself,
    }
}

/// `Ok` when `sandbox` is the one this skein is standing in, so its files are this process's files,
/// and [`Place::exec`]'s refusal otherwise.
///
/// For a reader that reads a sandbox's files itself rather than through a script there — the
/// drop-box queues, which must not be read by a shell that follows links (SKEIN-1406). A script
/// addressed to another sandbox is refused in-band; reading here instead must refuse it the same
/// way, rather than read this sandbox's files under another one's name.
pub fn standing_in(sandbox: &str) -> Result<(), String> {
    match own_sandbox(sandbox).unreachable_from_fleet() {
        None => Ok(()),
        Some(_) => Err(format!(
            "{sandbox} is not the sandbox this skein is running inside, so its files cannot be \
             read from here"
        )),
    }
}

/// The name of the one sandbox that hosts every box.
///
/// Empty is not a second model any more — it is a fleet with no name, which no box can be started in.
/// See [`crate::config::Config::fleet_sandbox`].
pub fn fleet_sandbox() -> String {
    load_config().fleet_sandbox.trim().to_string()
}

/// Where [`is_lxc_container`] looks: `/`, or `$SKEIN_LXC_PROBE_ROOT` when a test points it at a
/// tree of its own — the same seam bootstrap.sh and the doorway read.
pub fn lxc_probe_root() -> std::path::PathBuf {
    match std::env::var_os("SKEIN_LXC_PROBE_ROOT") {
        Some(root) if !root.is_empty() => root.into(),
        _ => "/".into(),
    }
}

/// Whether the fleet's sandbox is an LXC system container (Incus), read under `root`
/// ([`lxc_probe_root`] outside tests).
///
/// On a Linux host with no hypervisor the fleet is an Incus container rather than an sbx microVM
/// (README.md, "Linux without virtualisation"). Read from what an LXC container shows itself:
/// systemd writes the container manager's name, `lxc` for Incus and LXC, to
/// `run/systemd/container`, and LXC makes `dev/.lxc` whether or not systemd runs. An sbx sandbox
/// has neither.
pub fn is_lxc_container(root: &std::path::Path) -> bool {
    let said_by_systemd = std::fs::read_to_string(root.join("run/systemd/container"))
        .map(|manager| manager.trim() == "lxc")
        .unwrap_or(false);
    said_by_systemd || root.join("dev/.lxc").is_dir()
}

/// The fleet container's name in an Incus fleet, for the lines run on the host: `fleet_sandbox`
/// if this installation recorded one, else the container's host name, which Incus sets to the
/// container's name; `<container>` if neither can be read. An Incus fleet is made by hand from the
/// README, so nothing writes `fleet_sandbox` for it the way an sbx create does.
pub fn incus_container() -> String {
    let named = fleet_sandbox();
    if !named.is_empty() {
        return named;
    }
    match std::fs::read_to_string("/proc/sys/kernel/hostname") {
        Ok(host) if !host.trim().is_empty() => host.trim().to_string(),
        _ => "<container>".to_string(),
    }
}
