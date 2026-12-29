//! Docker inside the fleet: where dockerd keeps its data and its cgroup, the label that ties a
//! container to its box, and the probe that says whether a resize would lose docker's state.

use super::*;

/// The label a box's containers carry, and the only thing that says whose they are.
///
/// Docker records nothing about which box asked. Every box reaches the same daemon over the same
/// socket at the same uid, and [`CONTAINER_CGROUP`] is one parent shared by all of them — which is
/// deliberate, because it is what makes a box's containers count against the fleet's ceilings
/// (SKEIN-89). Shared accounting and per-box ownership are different questions, and the second one
/// had no answer at all: stopping a box left its containers running, with nothing anywhere able to
/// say which they were.
pub const CONTAINER_LABEL: &str = "skein.box";

/// Where one box's containers live: a child of the shared parent, so the fleet ceiling above still
/// applies to every box's containers together while each box's are separately reachable.
///
/// Under rootless Docker ([`docker_rootless`]) that parent is [`CONTAINER_SLICE`] in agent's user
/// manager, inside [`FLEET_SLICE`], and the box's child is its slice there
/// ([`container_cgroup_parent`]): the systemd driver rootless Docker needs puts a container's scope
/// only under a slice of the manager that runs it.
pub fn box_container_cgroup(name: &str) -> String {
    box_container_cgroup_for(docker_rootless(), name)
}

/// [`box_container_cgroup`] for a daemon that is rootless or not, as asked rather than looked up.
pub fn box_container_cgroup_for(rootless: bool, name: &str) -> String {
    match rootless {
        false => format!("{}{CONTAINER_CGROUP}/{name}", crate::util::cgroup_root()),
        true => format!(
            "{}/{}/{}",
            crate::util::cgroup_root(),
            containers_cgroup_rel_for(true),
            container_cgroup_parent_for(true, name)
        ),
    }
}

/// What the docker shim gives a box's container as `--cgroup-parent` (and compose as
/// `cgroup_parent`): the path under [`CONTAINER_CGROUP`] for a rootful daemon on cgroupfs, or the
/// box's slice under [`CONTAINER_SLICE`] for a rootless one on the systemd driver, which refuses a
/// path ("cgroup-parent for systemd cgroup should be a valid slice").
///
/// The slice is `skein-containers-<box>.slice`, which systemd places under
/// `skein-containers.slice` because a `-` in a slice's name makes a child, with the box's name
/// escaped as systemd escapes a unit name ([`systemd_escape`]): `web-main`'s slice spelled bare
/// would be a child of `web`'s, and stopping `web` would kill `web-main`'s containers.
pub fn container_cgroup_parent(name: &str) -> String {
    container_cgroup_parent_for(docker_rootless(), name)
}

/// [`container_cgroup_parent`] for a daemon that is rootless or not, as asked.
pub fn container_cgroup_parent_for(rootless: bool, name: &str) -> String {
    match rootless {
        false => format!("{CONTAINER_CGROUP}/{name}"),
        true => format!("skein-containers-{}.slice", systemd_escape(name)),
    }
}

/// The slice in agent's user manager that holds the whole fleet when Docker is rootless
/// (`image/mkosi.extra/etc/systemd/user/skein.slice`): every box's containers, under
/// [`CONTAINER_SLICE`], and the boxes themselves, under [`BOXES_UNIT`], when [`boxes_tree`] puts
/// them there. Its ceiling is then the fleet's one ceiling, as `/skein`'s is in a rootful fleet.
pub const FLEET_SLICE: &str = "skein.slice";

/// The slice every box's containers are under when Docker is rootless, inside [`FLEET_SLICE`]
/// (`image/mkosi.extra/etc/systemd/user/skein-containers.slice`), where the containers' share is
/// written: what `skein/containers` is in a rootful fleet.
pub const CONTAINER_SLICE: &str = "skein-containers.slice";

/// The user unit whose cgroup holds every box's when Docker is rootless (SKEIN-2020,
/// `image/mkosi.extra/etc/systemd/user/skein-boxes.service`): a service with `Delegate=yes`, so its
/// cgroup is agent's to divide, whose one process, a `sleep`, is in its `keeper` child. The boxes
/// are in its `boxes` child ([`boxes_cgroup_rel`]). A service of its own rather than skein-server's,
/// so a server restart, which systemd ends with every process in the unit's cgroup, ends no box.
pub const BOXES_UNIT: &str = "skein-boxes.service";

/// The containers' shared parent, below the cgroup mount: `skein/containers` for a rootful daemon,
/// [`CONTAINER_SLICE`] in agent's user manager for a rootless one. What the ceilings, `doctor` and
/// the pressure counters read and write as `skein/containers`.
pub fn containers_cgroup_rel() -> String {
    containers_cgroup_rel_for(docker_rootless())
}

/// [`containers_cgroup_rel`] for a daemon that is rootless or not, as asked.
pub fn containers_cgroup_rel_for(rootless: bool) -> String {
    match rootless {
        false => CONTAINER_CGROUP.trim_start_matches('/').to_string(),
        true => format!(
            "{}/{FLEET_SLICE}/{CONTAINER_SLICE}",
            user_manager_cgroup_rel()
        ),
    }
}

/// A cgroup named as `skein` or `skein/containers` by the ceilings and counters, as it is in this
/// fleet: [`fleet_cgroup_rel`] and [`containers_cgroup_rel`] for those two, every other name as it
/// is.
pub fn cgroup_rel_of(name: &str) -> String {
    match name {
        "skein" => fleet_cgroup_rel(),
        _ if name == CONTAINER_CGROUP.trim_start_matches('/') => containers_cgroup_rel(),
        _ => name.to_string(),
    }
}

/// Where this fleet's boxes' cgroups are, as [`boxes_tree`] decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxesTree {
    /// `/skein`, root's, made through sudo: a fleet whose Docker is not rootless (sbx).
    Root,
    /// Under [`BOXES_UNIT`] in agent's user manager, beside the containers in [`FLEET_SLICE`], so
    /// one ceiling on that slice covers both (SKEIN-2020).
    UserManager,
    /// `/skein`, root's, in a fleet whose Docker is rootless, so the boxes and the containers have
    /// a ceiling each: putting the boxes in agent's hands is not safe here, for the reason given.
    Kept(String),
}

/// Where the boxes' cgroups are in this fleet, which is decided here and only here: every path to
/// a box's cgroup, the launcher's included (`SKEIN_BOXES_CGROUP`), comes from
/// [`boxes_cgroup_rel`], which asks this.
///
/// Under agent's user manager only when all four hold, and in root's `/skein` otherwise:
///
/// * Docker is rootless ([`docker_rootless`]), so the containers are in [`FLEET_SLICE`] and that
///   is where one ceiling over boxes and containers can be;
/// * [`BOXES_UNIT`]'s cgroup is there, so the boxes have a delegated cgroup to go in rather than
///   one made behind the user manager's back;
/// * the cgroup2 mount has `nsdelegate`. A box's cgroup is agent's under the user manager, and
///   every box runs as agent, so the read-only cover on `/sys/fs/cgroup` (`walls::cgroup_cover`)
///   would be all that keeps a box from writing its own limits. A box can still mount a fresh
///   cgroup2 in a cgroup namespace of its own, whose root is its own cgroup; `nsdelegate` is what
///   refuses a write to that root's limits and `cgroup.kill`. Without it the cgroup stays root's,
///   where the box's uid owns nothing (SKEIN-2026's proof, `tests/isolation_bwrap/cgroupwall.rs`);
/// * this process is under agent's user manager. The launcher a server runs starts in the server's
///   cgroup, and the kernel lets it move into agent's cgroups only from below a common ancestor
///   agent may write, which outside the user manager it has not. A server started from a login
///   shell keeps its boxes in `/skein`, as before, rather than starting them in no cgroup at all.
///
/// Read once in a server, which asks for every process it attributes; the launchers and scripts it
/// runs are in its cgroup, so they read the same four facts and agree. A `skein` run by hand from
/// a login shell may not, and says so (`skein doctor`). **In a test nothing is cached**, the rootless answer
/// is the test's (`$SKEIN_TEST_DOCKER_ROOTLESS`), and the unit is looked for under the pinned
/// cgroup root, where no mount lists `nsdelegate`, so a test process keeps `/skein`; the decision
/// itself is [`boxes_tree_at`], which a test hands what it read.
pub fn boxes_tree() -> BoxesTree {
    // Before the cgroup root is asked for: a rootful fleet needs none of it, and a path to a box's
    // cgroup below the mount is text that asks the guard nothing (`box_cgroup_rel`).
    if !docker_rootless() {
        return BoxesTree::Root;
    }
    let read = || {
        boxes_tree_at(
            docker_rootless(),
            &crate::util::cgroup_root(),
            &std::fs::read_to_string("/proc/self/mounts").unwrap_or_default(),
            &std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default(),
        )
    };
    if crate::util::in_test() {
        return read();
    }
    static TREE: std::sync::OnceLock<BoxesTree> = std::sync::OnceLock::new();
    TREE.get_or_init(read).clone()
}

/// [`boxes_tree`] from what it reads: whether Docker is rootless, the cgroup mount `root`, the
/// mount table (`/proc/self/mounts`) and this process's cgroup (`/proc/self/cgroup`).
pub fn boxes_tree_at(rootless: bool, root: &str, mounts: &str, own: &str) -> BoxesTree {
    if !rootless {
        return BoxesTree::Root;
    }
    let unit = format!(
        "{root}/{}/{FLEET_SLICE}/{BOXES_UNIT}",
        user_manager_cgroup_rel()
    );
    if !std::path::Path::new(&unit).is_dir() {
        return BoxesTree::Kept(format!(
            "agent's user manager is not running {BOXES_UNIT}, so there is no cgroup of agent's \
             for the boxes beside their containers ({unit} is missing)"
        ));
    }
    let delegating = mounts.lines().any(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        f.len() >= 4
            && f[1] == root
            && f[2] == "cgroup2"
            && f[3].split(',').any(|o| o == "nsdelegate")
    });
    if !delegating {
        return BoxesTree::Kept(format!(
            "the cgroup2 mount at {root} is not mounted with nsdelegate, so a box that mounted a \
             cgroup2 of its own could write the limits on its own cgroup if agent owned it"
        ));
    }
    let manager = format!("/{}/", user_manager_cgroup_rel());
    let here = own
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .unwrap_or("")
        .trim();
    if !format!("{here}/").starts_with(&manager) {
        return BoxesTree::Kept(format!(
            "this process is not under agent's user manager (its cgroup is {here}), so a box it \
             starts could not be moved into agent's cgroups"
        ));
    }
    BoxesTree::UserManager
}

/// The cgroup every box's own is a child of, below the cgroup mount: `skein`, or
/// [`BOXES_UNIT`]'s `boxes` under agent's user manager ([`boxes_tree`]).
pub fn boxes_cgroup_rel() -> String {
    boxes_cgroup_rel_for(&boxes_tree())
}

/// [`boxes_cgroup_rel`] for a tree as given.
pub fn boxes_cgroup_rel_for(tree: &BoxesTree) -> String {
    match tree {
        BoxesTree::UserManager => format!(
            "{}/{FLEET_SLICE}/{BOXES_UNIT}/boxes",
            user_manager_cgroup_rel()
        ),
        BoxesTree::Root | BoxesTree::Kept(_) => "skein".to_string(),
    }
}

/// What `skein doctor` says when a rootless fleet keeps its boxes in `/skein`: why, and what it
/// costs. `None` when the boxes are where this fleet means them to be.
pub fn boxes_kept_warning() -> Option<String> {
    match boxes_tree() {
        BoxesTree::Kept(why) => Some(format!(
            "boxes and containers have a ceiling each, not one between them: {why}"
        )),
        _ => None,
    }
}

/// The shell `skein doctor` probes delegation with: make the boxes' parent, directly and then
/// through `sudo -n`, under the cgroup root's guard (a test must pin it, SKEIN-1840).
pub fn boxes_mkdir_probe() -> String {
    let boxes = sh_quote(&format!(
        "{}/{}",
        crate::util::cgroup_root(),
        boxes_cgroup_rel()
    ));
    format!("{{ mkdir -p {boxes} || sudo -n mkdir -p {boxes}; }}")
}

/// The cgroup the fleet's one ceiling is on, below the mount: `skein`, which holds the boxes and
/// `skein/containers`, or [`FLEET_SLICE`] when the boxes are under agent's user manager. With the
/// boxes kept in `skein` beside a rootless daemon, `skein` bounds only the boxes and
/// [`CONTAINER_SLICE`] the containers.
pub fn fleet_cgroup_rel() -> String {
    match boxes_tree() {
        BoxesTree::UserManager => format!("{}/{FLEET_SLICE}", user_manager_cgroup_rel()),
        BoxesTree::Root | BoxesTree::Kept(_) => "skein".to_string(),
    }
}

/// [`cgroup_rel_of`] under `root`, the cgroup mount it is read from.
pub fn cgroup_path_in(root: &str, name: &str) -> String {
    format!("{root}/{}", cgroup_rel_of(name))
}

/// agent's user manager's cgroup, below the mount: `user.slice/user-<uid>.slice/user@<uid>.service`.
/// Delegated to agent by systemd, so everything under it is agent's to write without sudo.
pub fn user_manager_cgroup_rel() -> String {
    // SAFETY: getuid cannot fail and has no memory effects.
    let uid = unsafe { libc::getuid() };
    format!("user.slice/user-{uid}.slice/user@{uid}.service")
}

/// A unit-name component escaped as `systemd-escape` escapes it: every byte but ASCII letters,
/// digits, `:`, `_` and a `.` that is not the first becomes `\xNN`.
pub fn systemd_escape(name: &str) -> String {
    let mut out = String::new();
    for (i, b) in name.bytes().enumerate() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b':' | b'_' => out.push(b as char),
            b'.' if i > 0 => out.push('.'),
            _ => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out
}

/// The name [`systemd_escape`] was given, from the escaped form: `\xNN` back to its byte.
pub fn systemd_unescape(escaped: &str) -> Option<String> {
    let mut out = Vec::new();
    let bytes = escaped.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let hex = escaped.get(i + 2..i + 4)?;
            (bytes.get(i + 1) == Some(&b'x')).then_some(())?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The box a container's `/proc/<pid>/cgroup` path puts it in under rootless Docker: the name in
/// `.../skein-containers.slice/skein-containers-<escaped box>.slice/...`, or `None` for any other
/// path.
pub fn box_of_container_slice(path: &str) -> Option<String> {
    let rest = path
        .split_once(&format!("/{CONTAINER_SLICE}/skein-containers-"))?
        .1;
    let escaped = rest.split_once(".slice")?.0;
    let name = systemd_unescape(escaped)?;
    crate::util::valid_name(&name).then_some(name)
}

/// Whether this fleet's Docker is rootless: run by agent's user manager from the unit skein ships
/// in the image (`/etc/systemd/user/docker.service`), rather than as root by the system's.
///
/// The unit file, because it is there whether or not the daemon is up right now, so a box started
/// while Docker restarts is given the same `--cgroup-parent` as one started a minute later. An sbx
/// sandbox has none, and keeps its rootful daemon and [`CONTAINER_CGROUP`].
///
/// **In a test the file is not read**: `$SKEIN_TEST_DOCKER_ROOTLESS` set to `1` says yes, anything
/// else no, so no test asks about the machine it runs on.
pub fn docker_rootless() -> bool {
    if crate::util::in_test() {
        return std::env::var("SKEIN_TEST_DOCKER_ROOTLESS").as_deref() == Ok("1");
    }
    std::path::Path::new(ROOTLESS_DOCKER_UNIT).exists()
}

/// The user unit that runs rootless Docker in the fleet image ([`docker_rootless`]).
pub const ROOTLESS_DOCKER_UNIT: &str = "/etc/systemd/user/docker.service";

/// Stop the containers a box started, and keep them: what a box's stop and restart do (the owner,
/// 2026-12-15: "when box is stopped, just stop the docker/compose stack").
///
/// **`docker stop`, not a signal**, and that is the whole reason this is separate from
/// [`namespace_kill`]: killing a container's processes behind the daemon's back is a crash, not a
/// stop, and a database ended that way is one that has to recover. `docker stop` is the daemon's own
/// ending, with the container's grace period, and what it leaves is a container the next `docker
/// start` or `docker compose up` starts again, with its name, its volumes and its writable layer as
/// they were. Only the running ones are asked: a container already stopped has nothing to stop.
///
/// Then the cgroup, as a backstop for the case the first half cannot cover: a daemon that is not
/// answering. `docker ps` needs dockerd, and a wedged dockerd is one of the ways a box's container
/// got out of hand in the first place — so the kill is aimed at the box's own subtree under the
/// shared parent, which reaches the container's processes with dockerd out of the picture. After a
/// `docker stop` that worked, the subtree is empty and the write ends nothing. One that hangs answers
/// nothing for ever, so every `docker` here has a time limit ([`DOCKER_ANSWERS_SECS`], SKEIN-2164).
///
/// **A container that takes long to stop is left to the daemon.** It may have a grace period of
/// minutes, and the daemon ends it when that is over whether or not anyone waits. So when the wait
/// here is over and the daemon still answers, the box's stop is done and nothing is killed.
///
/// Neither half reaches a container the shim never saw. A box holds the daemon (R11 of docs/decisions/a-box-is-covered-not-enumerated.md says so),
/// so a container started by talking to the socket directly carries no label and lands in whatever
/// cgroup it asked for. That is stated rather than closed, and [`unattributed_containers`] is what
/// keeps it from being silent.
pub fn box_containers_stop(name: &str) -> String {
    let silent = format!(
        "! {} ps -q >/dev/null 2>&1",
        docker_within(DOCKER_ANSWERS_SECS)
    );
    box_containers_end(name, "ps -q", "stop", &silent)
}

/// Remove the containers a box started: what destroying a box does (the owner, 2026-12-15: "when
/// box is removed, remove the docker/compose stack as well").
///
/// **`docker rm -f`**, every one of them, running or stopped: a destroyed box has no next start to
/// reuse them, and a stopped container left behind keeps its name taken and its layer on disk for
/// nobody. Named volumes are not removed (`rm` without `-v`): a volume can hold data someone means
/// to keep, and the box that made it is no longer there to ask. The cgroup backstop is the same as
/// [`box_containers_stop`]'s, for the same reason.
pub fn box_containers_remove(name: &str) -> String {
    box_containers_end(name, "ps -aq", "rm -f", "true")
}

/// How long a stop or a delete waits for the daemon to list containers. One that takes longer is not
/// answering.
pub(super) const DOCKER_ANSWERS_SECS: u32 = 10;

/// How long a stop or a delete waits for the daemon to end a box's containers.
pub(super) const DOCKER_ENDS_SECS: u32 = 20;

/// The docker CLI with a time limit, for a script.
fn docker_within(secs: u32) -> String {
    format!("timeout -k 2 {secs} {}", sh_quote(&docker_program()))
}

/// The shared shape of [`box_containers_stop`] and [`box_containers_remove`]: find the box's
/// containers by [`CONTAINER_LABEL`], end them with `verb`, then the cgroup backstop. When `verb`
/// ran out of its time (124), the backstop runs only if the shell test `kill_if` says so.
fn box_containers_end(name: &str, list: &str, verb: &str, kill_if: &str) -> String {
    format!(
        "boxed=\"\"; ended=0; \
         if command -v {docker} >/dev/null 2>&1; then \
           boxed=\"$({ask} {list} --filter {filter} 2>/dev/null)\"; \
           if [ -n \"$boxed\" ]; then {end} {verb} $boxed >/dev/null 2>&1; ended=$?; fi; \
         fi; \
         if [ \"$ended\" != 124 ] || {kill_if}; then \
           {{ echo 1 > {kill}; }} 2>/dev/null || sudo sh -c 'echo 1 > \"$1\"' _ {kill} 2>/dev/null || true; \
         fi",
        docker = sh_quote(&docker_program()),
        ask = docker_within(DOCKER_ANSWERS_SECS),
        end = docker_within(DOCKER_ENDS_SECS),
        filter = sh_quote(&format!("label={CONTAINER_LABEL}={name}")),
        kill = sh_quote(&format!("{}/cgroup.kill", box_container_cgroup(name))),
    )
}

/// Running containers no box can be held responsible for, named rather than left unmentioned.
///
/// The shim stamps [`CONTAINER_LABEL`] onto `docker run`, `docker create` and compose's stacks, and
/// that is a convention: a container started by curling the socket or by the real binary, a compose
/// project the shim could not read, and anything begun before the shim existed all carry nothing. Those are exactly the containers a stop cannot end,
/// so a stop that said nothing about them would report success over the thing it missed — which is
/// the shape of the bug this whole item is about, one layer up.
pub fn unattributed_containers() -> String {
    format!(
        "if command -v {docker} >/dev/null 2>&1; then \
           orphans=\"$({ask} ps --filter label={label} --format '{{{{.Names}}}}' 2>/dev/null)\" \
             && all=\"$({ask} ps --format '{{{{.Names}}}}' 2>/dev/null)\" || all=\"\"; \
           for c in $all; do \
             case \" $orphans \" in *\" $c \"*) continue ;; esac; \
             echo \"skein: container $c belongs to no box skein can name, so stopping a box does not stop it\" >&2; \
           done; \
         fi",
        docker = sh_quote(&docker_program()),
        ask = docker_within(DOCKER_ANSWERS_SECS),
        label = CONTAINER_LABEL,
    )
}

/// The docker CLI skein runs: plain `docker` from `$PATH` — and **in a test process, the fixture
/// `$SKEIN_TEST_DOCKER` names, or a refusal** (SKEIN-1408), the rule [`crate::util::fleet_root`]
/// and [`crate::github::api_base`] hold for the fleet and for GitHub.
///
/// The live daemon is not under `$SKEIN_FLEET_ROOT`: `docker` finds it through `/run/docker.sock`,
/// `$DOCKER_HOST` or a context, so pinning the fleet root does nothing to keep a test off it. And a
/// test reached it. `sandbox`'s stop test runs [`unattributed_containers`] for real, and a full
/// `cargo test` printed "container … belongs to no box" for every container this machine was
/// running. The same scripts' [`box_containers_stop`] and [`box_containers_remove`] send `docker
/// stop` and `docker rm -f` to whatever carries the test box's label. `volume`'s move plan and [`reconcile_unowned`] ask the daemon directly.
///
/// So every docker call in skein goes through here. A test names a fake, a recording one or a
/// path where nothing is, and one that names nothing is refused before anything runs.
///
/// **Outside a test the variable is not read at all.** It is a test seam. Honouring it in production
/// would hand whoever sets the server's environment a way to change what the stop script runs.
pub fn docker_program() -> String {
    if !crate::util::in_test() {
        return "docker".into();
    }
    match std::env::var("SKEIN_TEST_DOCKER")
        .ok()
        .filter(|v| !v.is_empty())
    {
        Some(fixture) => fixture,
        None => panic!(
            "$SKEIN_TEST_DOCKER is unset in a test process (${marker}). Refusing to run the real \
             `docker`: it talks to whatever daemon this machine has, which on a machine running \
             skein is the owner's, and the stop script sends that daemon `docker rm -f` \
             (SKEIN-1408). Pin $SKEIN_TEST_DOCKER to a fake docker this test made, or to a path \
             where nothing is (`/dev/null/docker`) if docker is not what is being asserted.",
            marker = crate::util::TEST_MARKER,
        ),
    }
}

/// Where dockerd is told to put the containers it runs: **inside** the workload cgroup, beside the
/// boxes rather than in a tree of its own.
///
/// This is what makes the merged pool real. [`memory_plan`] gives the boxes and the containers they
/// start one share between them, and until dockerd is told this, that share was an intention with
/// nothing enforcing it — `/sys/fs/cgroup/skein` bounded only the boxes, and a container could take
/// as much again beside it. Nested here, the one ceiling on `skein` covers both, first-come, which
/// is what "one pool" was supposed to mean.
///
/// It has to be a *child* of `skein` rather than a sibling with its own ceiling, because a second
/// ceiling would be a second reservation — the boxes idling memory the containers may not have and
/// the other way round, which is the thing the merge removed.
pub const CONTAINER_CGROUP: &str = "/skein/containers";

/// Where dockerd keeps its data when it shares the boxes' disk.
///
/// Beside `.skein` in the fleet root rather than under `/var/lib`, for two reasons. It is plainly
/// skein's doing, next to the other thing skein put there; and the leading dot keeps it out of
/// `/boxes/*/`, which is how every box is enumerated — a `docker` directory there would read as a
/// box, and a box with no repo is one nothing can say where its work came from.
pub fn docker_data_root() -> String {
    format!("{}/.docker", fleet_root())
}

/// Point the sandbox's dockerd at [`CONTAINER_CGROUP`].
///
/// **Why this can be done at all, when capping `/sys/fs/cgroup/docker` could not.** That cgroup is
/// where dockerd puts its containers *and* where the sandbox's own container lives — init, socat,
/// dockerd, containerd — so every ceiling written there hit the machinery that answers `sbx exec`
/// rather than the build that overshot. `cgroup-parent` moves only the containers. What is left in
/// `/docker` is the sandbox itself, which is what [`MemoryPlan::plumbing`] and the reserve are for
/// and which nothing caps.
///
/// **It takes effect at the next dockerd start, not now.** `cgroup-parent` is not one of the
/// options dockerd re-reads on SIGHUP, and restarting dockerd here would stop every running
/// container — this sandbox has no live-restore, so a database someone is using would go down to
/// apply a memory ceiling. Written and left for the next cycle instead. Containers already running
/// stay where they are, outside the ceiling, until they are next recreated.
///
/// **Merged, never clobbered, and validated before it lands.** A `daemon.json` that does not parse
/// stops dockerd starting at all, so the failure this guards against is a fleet with no Docker: the
/// existing file is read first and kept if it holds other settings, a file that cannot be parsed is
/// reported and left exactly as it is rather than overwritten with something valid, and the new
/// content is re-read from disk before it replaces the old one.
///
/// Only on a machine this process may change: the file is `/etc`'s, or the person's home's.
pub(super) fn install_docker_config(sandbox: &str) -> Result<(), String> {
    if !crate::place::may_change_this_machine() {
        return Ok(());
    }
    // Empty when Docker keeps its own disk. Passed either way so the script has one shape.
    let root = if load_config().fleet_one_disk {
        docker_data_root()
    } else {
        String::new()
    };
    let (script, path) = docker_config_script(docker_rootless(), &root);
    sandbox_itself(sandbox)
        .write(
            &script,
            DOCKER_CONFIG_PY.as_bytes(),
            Duration::from_secs(30),
        )
        .map(|_| ())
        .map_err(|e| format!("writing {path} in {sandbox}: {e}"))
}

/// The shell [`install_docker_config`] runs, and the file it writes, for a rootful daemon or a
/// rootless one.
///
/// Rootful: `/etc/docker/daemon.json`, root's, so through `sudo`, with [`CONTAINER_CGROUP`] on the
/// cgroupfs driver. **Rootless** (SKEIN-2016, SKEIN-2017): agent's own
/// `~/.config/docker/daemon.json`, which the rootless daemon reads, written as agent with no `sudo`
/// at all, with [`CONTAINER_SLICE`] on the systemd driver, the one a rootless daemon can put a
/// container's cgroup with.
fn docker_config_script(rootless: bool, root: &str) -> (String, &'static str) {
    match rootless {
        false => (
            format!(
                "sudo mkdir -p /etc/docker && sudo python3 - /etc/docker/daemon.json {} {} {}",
                sh_quote(CONTAINER_CGROUP),
                sh_quote(root),
                sh_quote("native.cgroupdriver=cgroupfs"),
            ),
            "/etc/docker/daemon.json",
        ),
        true => (
            format!(
                "mkdir -p \"$HOME/.config/docker\" && python3 - \"$HOME/.config/docker/daemon.json\" {} {} {}",
                sh_quote(CONTAINER_SLICE),
                sh_quote(root),
                sh_quote("native.cgroupdriver=systemd"),
            ),
            "~/.config/docker/daemon.json",
        ),
    }
}

/// The edit [`install_docker_config`] makes, as a program rather than a shell one-liner: it is a
/// read-modify-write of a file that stops dockerd booting when it is wrong, and that is worth being
/// able to read.
const DOCKER_CONFIG_PY: &str = r#"import json, os, sys
path, parent = sys.argv[1], sys.argv[2]
# Empty means "leave Docker on its own disk" — the argument is always passed, so the absent case is
# a value rather than a different invocation.
root = sys.argv[3] if len(sys.argv) > 3 else ""
# The cgroup driver the parent above is spelled for: cgroupfs for a rootful daemon's path, systemd
# for a rootless daemon's slice. cgroupfs when not given, as before there was a second.
driver = sys.argv[4] if len(sys.argv) > 4 else "native.cgroupdriver=cgroupfs"
try:
    config = json.load(open(path))
    if not isinstance(config, dict):
        raise ValueError("the top level is not an object")
except FileNotFoundError:
    config = {}          # no config at all is the normal case, not a problem
except Exception as e:
    # Deliberately not repaired. Something else wrote this, and replacing it with a valid file of
    # our own would take away settings dockerd is running on.
    sys.exit("skein: %s is not readable as JSON (%s); leaving it alone" % (path, e))
want_root = config.get("data-root") if not root else root
# `cgroup-parent` is a cgroupfs path, and dockerd refuses to start with one under its systemd
# driver ("cgroup-parent for systemd cgroup should be a valid slice"). dockerd picks the systemd
# driver by itself when systemd is pid 1, as in an Incus container; an sbx sandbox has no systemd,
# so its dockerd already runs cgroupfs and naming it changes nothing there. Any other driver option
# is replaced, since with it the parent above would stop dockerd starting; other options are kept.
opts = config.get("exec-opts") if isinstance(config.get("exec-opts"), list) else []
want_opts = [o for o in opts if not str(o).startswith("native.cgroupdriver=")] + [driver]
if (config.get("cgroup-parent") == parent and config.get("data-root") == want_root
        and driver in opts and len(opts) == len(want_opts)):
    sys.exit(0)
config["cgroup-parent"] = parent
config["exec-opts"] = want_opts
# One pool rather than two ceilings: dockerd's data goes on the sandbox's root filesystem, the same
# one the boxes are on, so a single number sizes the lot. Only ever *set*, never cleared — turning
# the setting off leaves dockerd reading the data it already has, because removing the key would
# point it back at an empty disk and make every image and volume vanish without deleting any of it.
if root:
    config["data-root"] = root
# Written beside the real file and re-read before it replaces it, so a half-written or unparseable
# result can never become the file dockerd starts from. `os.replace` is atomic within a filesystem.
scratch = path + ".skein-new"
with open(scratch, "w") as f:
    f.write(json.dumps(config, indent=2) + "\n")
json.load(open(scratch))
os.replace(scratch, path)
print("skein: dockerd will place containers under %s from its next start" % parent)
if root:
    print("skein: and keep its data in %s, on the same disk as the boxes" % root)
"#;

/// A memory size as MiB. Accepts what sbx accepts (`26g`, `512M`, a bare byte count).
///
/// `None` rather than a guess when it cannot be read: a mis-parsed ceiling is worse than no ceiling,
/// because it would silently cap every box at some number nobody chose.
pub(crate) fn parse_mib(value: &str) -> Option<u64> {
    let value = value.trim().to_lowercase();
    // `26gi` and `26g` are the same size, so drop the `i` before looking at the unit — reading it as
    // the unit is exactly the mis-parse this function exists to avoid.
    let value = value.strip_suffix('i').unwrap_or(&value);
    let unit = value.chars().last()?;
    if unit.is_ascii_digit() {
        // A bare number: sbx reads it as bytes.
        return value.parse::<u64>().ok().map(|b| b / (1024 * 1024));
    }
    let digits = value[..value.len() - unit.len_utf8()].trim();
    let n = digits.parse::<u64>().ok()?;
    let mib = match unit {
        'g' => n.checked_mul(1024)?,
        'm' => n,
        'k' => n / 1024,
        _ => return None,
    };
    // More bytes than a number holds is no size, and would be read back as a small one.
    mib.checked_mul(1024 * 1024).map(|_| mib)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// One pool: dockerd's data moved onto the disk the boxes are on, so one number sizes both.
    ///
    /// Run for real, because what this is really testing is a file that stops dockerd booting when
    /// it is wrong — and `data-root` is the one key in it that can make every image and volume on
    /// the machine disappear from view. Three properties matter, and the last is the sharp one:
    ///
    /// 1. It lands, alongside the cgroup setting rather than instead of it.
    /// 2. It is idempotent, since this runs on every server start.
    /// 3. **Turning the setting off never removes it.** Removing the key would point dockerd back
    ///    at a disk it has not written to since, and every image and volume would vanish — none of
    ///    them deleted, all of them gone as far as anything asking Docker is concerned. Off must
    ///    mean "stop moving it", not "move it back".
    #[test]
    fn sharing_one_disk_with_docker_is_set_once_and_never_silently_undone() {
        let dir = tempdir();
        let path = std::path::Path::new(&dir).join("daemon.json");
        let run = |root: &str| -> std::process::Output {
            use std::io::Write;
            let mut child = std::process::Command::new("python3")
                .args(["-", &path.to_string_lossy(), CONTAINER_CGROUP, root])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("python3");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(DOCKER_CONFIG_PY.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        };
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
        };
        let pool = "/boxes/.docker";

        assert!(run(pool).status.success());
        assert_eq!(
            read()["data-root"],
            pool,
            "docker was not moved onto the pool"
        );
        assert_eq!(
            read()["cgroup-parent"],
            CONTAINER_CGROUP,
            "moving the data must not cost the memory ceiling"
        );

        let again = run(pool);
        assert!(again.status.success());
        assert!(
            String::from_utf8_lossy(&again.stdout).is_empty(),
            "a config already pointed at the pool is not news, and this runs every server start"
        );

        // The sharp one. Off means stop moving it, not move it back.
        assert!(run("").status.success());
        assert_eq!(
            read()["data-root"],
            pool,
            "turning the setting off pointed dockerd back at an empty disk, and every image and \
             volume on the fleet would read as gone"
        );

        // And it is added to a config someone else owns, not substituted for it.
        std::fs::write(&path, r#"{"dns":["1.1.1.1"]}"#).unwrap();
        assert!(run(pool).status.success());
        assert_eq!(read()["dns"][0], "1.1.1.1");
        assert_eq!(read()["data-root"], pool);
    }

    /// **The cgroup parent comes with the driver it is a path for.** `/skein/containers` is a
    /// cgroupfs path, and under dockerd's systemd driver, which it picks by itself wherever systemd
    /// is pid 1 (an Incus container), the daemon refuses to start at all. Run for real. What would
    /// make it fail: the driver not written, a systemd driver someone set left beside the parent,
    /// their other exec-opts dropped, or a rerun rewriting a file that is already right.
    #[test]
    fn the_cgroup_parent_carries_the_cgroupfs_driver_an_incus_fleet_needs() {
        let dir = tempdir();
        let path = std::path::Path::new(&dir).join("daemon.json");
        let run = || -> std::process::Output {
            use std::io::Write;
            let mut child = std::process::Command::new("python3")
                .args(["-", &path.to_string_lossy(), CONTAINER_CGROUP, ""])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("python3");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(DOCKER_CONFIG_PY.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        };
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
        };

        assert!(run().status.success());
        assert_eq!(
            read()["exec-opts"],
            serde_json::json!(["native.cgroupdriver=cgroupfs"])
        );

        std::fs::write(
            &path,
            r#"{"cgroup-parent":"/skein/containers","exec-opts":["native.cgroupdriver=systemd","native.umask=normal"]}"#,
        )
        .unwrap();
        assert!(run().status.success());
        assert_eq!(
            read()["exec-opts"],
            serde_json::json!(["native.umask=normal", "native.cgroupdriver=cgroupfs"]),
            "a systemd driver left beside a cgroupfs parent stops dockerd starting"
        );
        assert_eq!(read()["cgroup-parent"], CONTAINER_CGROUP);

        let again = run();
        assert!(again.status.success());
        assert!(
            String::from_utf8_lossy(&again.stdout).is_empty(),
            "a config already right is not news, and this runs every server start"
        );
    }

    /// `/etc/docker/daemon.json` is a file that stops dockerd starting *at all* when it is wrong, so
    /// the failure being guarded against is a fleet with no Docker. Run for real rather than
    /// asserted about, because what matters is what Python does to the file, not what this file
    /// believes it does.
    #[test]
    fn pointing_dockerd_at_the_workload_cgroup_never_costs_an_existing_config() {
        let dir = tempdir();
        let path = std::path::Path::new(&dir).join("daemon.json");
        // The empty third argument is Docker keeping its own disk — the shape every existing fleet
        // runs in, and the one this test has always been about.
        let run = || -> std::process::Output {
            use std::io::Write;
            let mut child = std::process::Command::new("python3")
                .args(["-", &path.to_string_lossy(), CONTAINER_CGROUP, ""])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("python3");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(DOCKER_CONFIG_PY.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        };
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
        };

        // No file is the normal case, not an error.
        assert!(run().status.success());
        assert_eq!(read()["cgroup-parent"], CONTAINER_CGROUP);

        // Settings someone else put there survive: this adds a key, it does not own the file.
        std::fs::write(&path, r#"{"log-driver":"json-file","dns":["1.1.1.1"]}"#).unwrap();
        assert!(run().status.success());
        assert_eq!(read()["log-driver"], "json-file");
        assert_eq!(read()["dns"][0], "1.1.1.1");
        assert_eq!(read()["cgroup-parent"], CONTAINER_CGROUP);

        // Idempotent — this runs on every server start.
        let again = run();
        assert!(again.status.success());
        assert!(
            String::from_utf8_lossy(&again.stdout).is_empty(),
            "a config already pointed at the right place is not news"
        );

        // And a file that cannot be parsed is LEFT ALONE. Replacing it with a valid file of our own
        // would take away whatever dockerd is currently running on; refusing costs only the ceiling.
        let broken = "{ this is not json";
        std::fs::write(&path, broken).unwrap();
        let refused = run();
        assert!(!refused.status.success());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            broken,
            "a config skein cannot read is one it must not overwrite"
        );
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("leaving it alone"),
            "and it has to say so, or the ceiling is silently absent"
        );
    }

    // A mis-parsed ceiling is worse than no ceiling: it would silently cap every box at a number
    // nobody chose, and the symptom is builds dying with no explanation. So an unreadable size
    // yields None and the box runs uncapped-but-loud, rather than capped-and-wrong.
    #[test]
    fn a_memory_size_is_read_or_refused_never_guessed() {
        assert_eq!(parse_mib("26g"), Some(26624));
        assert_eq!(parse_mib(" 26G "), Some(26624));
        assert_eq!(
            parse_mib("26gi"),
            Some(26624),
            "the i suffix is the same size"
        );
        assert_eq!(parse_mib("512m"), Some(512));
        assert_eq!(
            parse_mib("2097152"),
            Some(2),
            "a bare number is bytes, as sbx reads it"
        );
        for bad in [
            "",
            "lots",
            "26 gigs",
            "g",
            "-4g",
            "18014398509481984g",
            "17592186044416m",
        ] {
            assert_eq!(parse_mib(bad), None, "{bad:?} must not parse to a number");
        }
    }

    /// The docker shim, run for real against a fake `docker` that reports the argv it was given.
    ///
    /// The installed body itself (`docker-shim.sh`) rather than a restatement: a copy of the shim
    /// in a test is a second thing to keep in step, and it would go on passing after the real one
    /// broke. The three lines in front are the ones the launcher writes for each box.
    fn docker_shim_argv(name: &str, args: &[&str]) -> Vec<String> {
        docker_shim_argv_for(false, name, args)
    }

    /// [`docker_shim_argv`], for a box of a fleet whose daemon is rootless or not.
    fn docker_shim_argv_for(rootless: bool, name: &str, args: &[&str]) -> Vec<String> {
        let dir = crate::testutil::tempdir();
        let real = dir.join("docker.real");
        let seen = dir.join("argv");
        crate::testutil::write_executable(
            &real,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > {}\n",
                seen.display()
            ),
        );

        let block = DOCKER_SHIM_SH;
        let shim = dir.join("docker");
        crate::testutil::write_executable(
            &shim,
            format!(
                "#!/bin/sh\nskein_box='{name}'\nskein_docker='{}'\nskein_fleet='{}'\n\
                 skein_cgroup_parent='{}'\n{block}\n",
                real.display(),
                dir.join("fleet").display(),
                container_cgroup_parent_for(rootless, name),
            ),
        );

        let ran = std::process::Command::new("sh")
            .arg(&shim)
            .args(args)
            .output()
            .expect("run the docker shim");
        assert!(
            ran.status.success(),
            "the shim failed: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        std::fs::read_to_string(&seen)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// A container a box starts says which box started it — the fact nothing recorded.
    #[test]
    fn a_container_a_box_starts_carries_the_boxs_name() {
        let argv = docker_shim_argv("web-feat-x", &["run", "-it", "img", "sh", "-c", "a b"]);
        assert_eq!(
            argv,
            vec![
                "run",
                "--label",
                "skein.box=web-feat-x",
                "--cgroup-parent",
                "/skein/containers/web-feat-x",
                "-it",
                "img",
                "sh",
                "-c",
                // The container's own command, still one argument. Rebuilding the list through a
                // string would have split this, and the failure would be a container running the
                // wrong command rather than an error anybody sees.
                "a b",
            ]
        );
    }

    /// Under a rootless daemon a box's container goes in the box's own slice of agent's user
    /// manager, named so systemd reads it as ONE slice (SKEIN-2016). What would make it fail: the
    /// rootful path stamped (the systemd driver refuses it and the run fails), or the box's `-` left
    /// bare, which makes `skein-containers-web-main.slice` a child of
    /// `skein-containers-web.slice`, so ending `web` would
    /// end `web-main`'s containers too. tests/image_docker.rs runs the same shim against the real
    /// daemon.
    #[test]
    fn a_rootless_boxs_container_is_stamped_with_its_own_slice() {
        let argv = docker_shim_argv_for(true, "web-main", &["run", "-d", "img"]);
        assert_eq!(
            argv,
            vec![
                "run",
                "--label",
                "skein.box=web-main",
                "--cgroup-parent",
                "skein-containers-web\\x2dmain.slice",
                "-d",
                "img",
            ]
        );
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        assert_eq!(
            box_container_cgroup_for(true, "web-main")
                .strip_prefix("/dev/null/cgroup")
                .unwrap(),
            format!(
                "/{}/skein.slice/skein-containers.slice/skein-containers-web\\x2dmain.slice",
                user_manager_cgroup_rel()
            )
        );
    }

    /// The slice name is read back to the box that owns it, so a container's cgroup line names its
    /// box (`fleet::clean`, `fleet::unowned`). Fails if escape and unescape disagree, if a name
    /// with no escape is read as some other box, or if a slice that is not a box's is read as one.
    #[test]
    fn a_box_slice_name_round_trips_and_nothing_else_reads_as_one() {
        for name in ["web-main", "a", "x_y.z-1", "api-b--c"] {
            let esc = systemd_escape(name);
            assert!(
                !esc.contains('-'),
                "{esc} would nest in systemd's slice tree"
            );
            assert_eq!(systemd_unescape(&esc).as_deref(), Some(name));
            let path = format!(
                "/user.slice/user-1000.slice/user@1000.service/skein.slice/skein-containers.slice/skein-containers-{esc}.slice/docker-ab.scope"
            );
            assert_eq!(
                box_of_container_slice(&path).as_deref(),
                Some(name),
                "{path}"
            );
        }
        for not in [
            "/skein/web-main",
            "/user.slice/user-1000.slice/user@1000.service/app.slice/x.service",
            "/user.slice/user-1000.slice/user@1000.service/skein.slice/skein-containers.slice/skein-containers-\\xzz.slice/d.scope",
            "/user.slice/user-1000.slice/user@1000.service/skein.slice/skein-boxes.service/boxes/web/box",
        ] {
            assert_eq!(box_of_container_slice(not), None, "{not}");
        }
    }

    /// SKEIN-2017: a rootless daemon's config is agent's own file, written with no sudo, with the
    /// slice on the systemd driver; a rootful one's is still root's, through sudo. Run for real
    /// through the same Python for the rootless arguments. Fails if the rootless script reaches for
    /// sudo or `/etc/docker`, or the driver written is not the one the parent is for.
    #[test]
    fn a_rootless_daemon_config_is_agents_own_and_on_the_systemd_driver() {
        let (rootless, path) = docker_config_script(true, "");
        assert!(
            !rootless.contains("sudo") && !rootless.contains("/etc/docker"),
            "{rootless}"
        );
        assert!(
            rootless.contains("$HOME/.config/docker/daemon.json"),
            "{rootless}"
        );
        assert_eq!(path, "~/.config/docker/daemon.json");
        let (rootful, _) = docker_config_script(false, "");
        assert!(
            rootful.starts_with("sudo mkdir -p /etc/docker && sudo python3 -"),
            "{rootful}"
        );

        let dir = tempdir();
        let file = std::path::Path::new(&dir).join("daemon.json");
        use std::io::Write;
        let mut child = std::process::Command::new("python3")
            .args([
                "-",
                &file.to_string_lossy(),
                CONTAINER_SLICE,
                "",
                "native.cgroupdriver=systemd",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("python3");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(DOCKER_CONFIG_PY.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        let read: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(read["cgroup-parent"], CONTAINER_SLICE);
        assert_eq!(
            read["exec-opts"],
            serde_json::json!(["native.cgroupdriver=systemd"])
        );
    }

    /// `docker container run` and `docker container create` are `run` and `create` spelled through
    /// the management group, and they are stamped after the word that says which (SKEIN-1285).
    /// Anything else under `container` passes through untouched.
    ///
    /// Fails if the shim reads only the first word again: `container` is then not `run` or
    /// `create`, the call is passed through, and the container carries no label.
    #[test]
    fn a_container_run_through_the_management_group_is_stamped_too() {
        for sub in ["run", "create"] {
            let argv = docker_shim_argv("web-x", &["container", sub, "-d", "img"]);
            assert_eq!(
                argv,
                vec![
                    "container",
                    sub,
                    "--label",
                    "skein.box=web-x",
                    "--cgroup-parent",
                    "/skein/containers/web-x",
                    "-d",
                    "img",
                ]
            );
        }
        assert_eq!(
            docker_shim_argv("web-x", &["container", "ls", "-a"]),
            vec!["container", "ls", "-a"],
            "a container command that makes nothing was stamped"
        );
    }

    /// The verb is not always `$1`, and the options that precede it can take arguments of their own.
    /// Reading `unix:///var/run/docker.sock` as the verb would stamp nothing and say nothing.
    #[test]
    fn the_stamp_finds_the_verb_past_dockers_own_options() {
        let argv = docker_shim_argv("api-x", &["-H", "unix:///run/docker.sock", "run", "img"]);
        assert_eq!(
            argv,
            vec![
                "-H",
                "unix:///run/docker.sock",
                "run",
                "--label",
                "skein.box=api-x",
                "--cgroup-parent",
                "/skein/containers/api-x",
                "img",
            ]
        );
    }

    /// Everything that is not a container being made passes through untouched. The shim is on every
    /// `docker` call in every box, so the shape matters more than the logic.
    #[test]
    fn the_docker_shim_is_out_of_the_way_of_everything_else() {
        assert_eq!(docker_shim_argv("api-x", &["ps", "-a"]), vec!["ps", "-a"]);
        assert_eq!(
            docker_shim_argv("api-x", &["compose", "logs", "-f"]),
            vec!["compose", "logs", "-f"]
        );
        assert_eq!(
            docker_shim_argv("api-x", &["container", "ls", "-a"]),
            vec!["container", "ls", "-a"]
        );
    }

    /// A caller who named a cgroup parent meant it, and keeps it: overruling them would be skein
    /// deciding placement on the one flag whose whole purpose is placement. The label still goes
    /// on, because it says whose the container is, which the placement does not change. It used to
    /// be dropped with the cgroup, so such a container was nobody's.
    ///
    /// Fails if the shim goes back to passing the whole call through when it sees the flag.
    #[test]
    fn a_container_placed_by_its_caller_is_still_labelled() {
        assert_eq!(
            docker_shim_argv("api-x", &["run", "--cgroup-parent", "/mine", "img"]),
            vec![
                "run",
                "--label",
                "skein.box=api-x",
                "--cgroup-parent",
                "/mine",
                "img"
            ]
        );
    }

    /// A fake docker daemon and CLI in one, for the shim to stand in front of. What the daemon holds
    /// is `state/containers`, one line per container: `name|label|working_dir|project|state`, and
    /// `state/volumes`, `state/networks` and `state/images`, one line each: `name|label|project`, with
    /// `state/uses` saying which container uses which (`container|name`). Every call
    /// that reaches it is a line of `state/log`, so a refusal is told from a pass by what is NOT
    /// there.
    ///
    /// Its `compose up` labels a container only from the files it was handed, which is the one
    /// thing about compose the labelling depends on: a label the shim put anywhere else would not
    /// reach the container here, as it would not with the real compose. (That real compose merges
    /// the extra file's labels into a service's own, keeps its override file and its project name,
    /// was checked by hand with `docker compose config`, which reads files and asks no daemon.)
    const FAKE_DOCKER: &str = r##"# A fake docker daemon and CLI, in one: `$state/containers` is what the daemon holds, one line per
# container, `name|label|working_dir|project|running-or-exited`, and `$state/log` is every call that
# reached it.
state=${FAKE_DOCKER_STATE:?}
printf '%s\n' "$*" >>"$state/log"
while :; do
  case "$1" in -H | --host | -c | --context) shift 2 ;; -*) shift ;; *) break ;; esac
done
touch "$state/volumes" "$state/networks" "$state/images" "$state/uses"
# What is after `--format`, thrown away, and the names into `$names`.
names_of() {
  names=''
  while [ $# -gt 0 ]; do
    case "$1" in --format | --label) shift 2 ;; -*) shift ;; *) names="$names $1"; shift ;; esac
  done
}
# `<verb> <args>` on the lines of `$state/$1`: a volume, a network or an image.
thing() {
  file=$state/$1
  verb=$2
  shift 2
  case "$verb" in
    inspect)
      rc=0
      names_of "$@"
      # One that is there and is not said in the form asked for.
      case "$*" in --format*\ unsaid) return 1 ;; esac
      for n in $names; do
        line=$(grep "^$n|" "$file") || { rc=1; continue; }
        case "$file" in
          */images)
            case "$*" in
              *RepoTags*) printf 'id-%s 1\n' "$n" ;;
              *) printf 'id-%s\n' "$n" ;;
            esac
            ;;
          */volumes) printf 'made-%s\n' "$line" | cut -d'|' -f1,2 ;;
          *) printf '%s\n' "$line" | cut -d'|' -f1,2 ;;
        esac
      done
      return "$rc"
      ;;
    create)
      label=''
      proj=''
      for a in "$@"; do
        case "$a" in
          skein.box=*) label=${a#*=} ;;
          com.docker.compose.project=*) proj=${a#*=} ;;
        esac
      done
      names_of "$@"
      for n in $names; do
        grep -q "^$n|" "$file" || printf '%s|%s|%s\n' "$n" "$label" "$proj" >>"$file"
      done
      ;;
    ls)
      for a in "$@"; do case "$a" in label=*project=*) proj=${a##*=} ;; esac; done
      grep "|$proj\$" "$file" | cut -d'|' -f1
      ;;
    rm | remove)
      names_of "$@"
      for n in $names; do
        grep -v "^$n|" "$file" >"$state/kept"
        cat "$state/kept" >"$file"
      done
      ;;
    *) not_told ;;
  esac
  return 0
}
drop() { grep -v "$1" "$state/containers" >"$state/kept"; cat "$state/kept" >"$state/containers"; }
# Set the last field of the lines matching $1 to $2.
mark() {
  sed "/$1/s/|[a-z]*\$/|$2/" "$state/containers" >"$state/kept"
  cat "$state/kept" >"$state/containers"
}
case "$1" in
  volume | network | image)
    if [ "$2" != prune ]; then
      kind=$1
      shift
      thing "${kind}s" "$@"
      exit
    fi
    ;;
  rmi) shift; thing images rm "$@"; exit ;;
  pull | build | tag) for a in "$@"; do :; done; [ "$1" = build ] && a=$3; thing images create "$a"; exit ;;
esac
case "$1" in
  container) shift ;;
esac
case "$1" in
  inspect)
    shift
    case "$*" in *.Mounts*)
      names_of "$@"
      for n in $names; do
        for v in $(grep "^$n|" "$state/uses" | cut -d'|' -f2); do
          grep -q "^$v|" "$state/volumes" && printf '%s\n' "$v"
        done
      done
      exit 0 ;;
    *'{{.ID}} {{.Image}}'*)
      names_of "$@"
      for n in $names; do printf '%s %s\n' "$n" "$(grep "^$n|id-" "$state/uses" | cut -d'|' -f2)"; done
      exit 0 ;;
    esac
    rc=0
    skip=0
    for n in "$@"; do
      if [ "$skip" = 1 ]; then skip=0; continue; fi
      case "$n" in --format | -f) skip=1; continue ;; -*) continue ;; esac
      line=$(grep "^$n|" "$state/containers") || { rc=1; continue; }
      printf '/%s\n' "$line" | cut -d'|' -f1-3
    done
    exit "$rc"
    ;;
  ps)
    # `-a` for stopped ones too; `--filter label=skein.box` for any label, `=<box>` for one box's.
    shift
    all=0
    want=''
    while [ $# -gt 0 ]; do
      case "$1" in
        -a | -aq) all=1; shift ;;
        --filter)
          case "$2" in
            label=com.docker.compose.project=*)
              grep "|${2##*=}|[a-z]*\$" "$state/containers" | cut -d'|' -f1
              exit 0
              ;;
            label=*) want=${2#label=} ;;
            *)
              for c in $(sed -n "s/|${2#*=}\$//p" "$state/uses"); do
                grep -q "^$c|" "$state/containers" && printf '%s\n' "$c"
              done
              exit 0
              ;;
          esac
          shift 2
          ;;
        *) shift ;;
      esac
    done
    while IFS='|' read -r name label from project run; do
      [ "$all" = 1 ] || [ "$run" = running ] || continue
      case "$want" in
        '') ;;
        skein.box) [ -n "$label" ] || continue ;;
        skein.box=*) [ "$label" = "${want#skein.box=}" ] || continue ;;
      esac
      printf '%s\n' "$name"
    done <"$state/containers"
    ;;
  rm | stop | kill | start)
    verb=$1
    shift
    for n in "$@"; do
      case "$n" in
        -*) ;;
        *)
          case "$verb" in
            rm) drop "^$n|" ;;
            stop | kill) mark "^$n|" exited ;;
            start) mark "^$n|" running ;;
          esac
          ;;
      esac
    done
    exit 0
    ;;
  compose)
    shift
    files=''
    proj=''
    while [ $# -gt 0 ]; do
      case "$1" in
        -f | --file) files="$files${files:+:}$2"; shift 2 ;;
        -p | --project-name) proj=$2; shift 2 ;;
        -p*) proj=${1#-p}; shift ;;
        --profile | --project-directory | --env-file) shift 2 ;;
        -*) shift ;;
        *) break ;;
      esac
    done
    sub=$1
    shift
    [ -n "$files" ] || files=${COMPOSE_FILE-}
    # compose's own search, cut down to the one name the tests use.
    d=$PWD
    while [ -z "$files" ] && [ "$d" != / ]; do
      [ -f "$d/compose.yaml" ] && files=$d/compose.yaml
      d=$(dirname "$d")
    done
    first=${files%%:*}
    [ -n "$proj" ] || proj=${COMPOSE_PROJECT_NAME-}
    [ -n "$proj" ] || proj=$(sed -n 's/^name: *//p' "$first" 2>/dev/null)
    [ -n "$proj" ] || proj=$(basename "$(cd "$(dirname "${first:-$PWD/x}")" && pwd)")
    case "$sub" in
      config)
        old_ifs=$IFS; IFS=:
        for f in $files; do [ -f "$f" ] || exit 1; done
        IFS=$old_ifs
        [ -n "$first" ] || exit 1
        [ "${1-}" = -q ] && exit 0
        [ "${1-}" = --services ] && {
          awk '/^[^ ]/ { on = /^services:/ } on && /^  [^ ]/ { sub(/:$/, ""); print $1 }' "$first"
          exit 0
        }
        [ "${1-}" = --images ] && { sed -n 's/^    image: //p' "$first"; exit 0; }
        printf 'name: %s\n' "$proj"
        grep -v '^name:' "$first"
        ;;
      ps) grep "|$proj|[a-z]*\$" "$state/containers" | cut -d'|' -f1 ;;
      up | create | run)
        # An existing project is started again, as compose does when nothing about it changed.
        if grep -q "|$proj|[a-z]*\$" "$state/containers"; then
          mark "|$proj|[a-z]*\$" running
          exit 0
        fi
        label=$(printf '%s' "$files" | tr ':' '\n' | xargs -r grep -h 'skein.box:' 2>/dev/null |
          sed 's/.*skein.box: *"\(.*\)"/\1/' | head -1)
        for svc in $(awk '/^  [^ ]/ { sub(/:$/, ""); print $1 }' "$first"); do
          printf '%s|%s|%s|%s|running\n' "$proj-$svc-1" "$label" \
            "$(cd "$(dirname "$first")" && pwd)" "$proj" >>"$state/containers"
        done
        ;;
      down | rm) drop "|$proj|[a-z]*\$" ;;
      *) not_told ;;
    esac
    ;;
  prune) ;;
  system) [ "$2" = prune ] || not_told ;;
  *) not_told ;;
esac
exit 0
"##;

    /// Two boxes on one daemon, each with its own docker shim, as the launcher writes it.
    struct TwoBoxes {
        _docker: crate::testutil::DockerStandIn,
        dir: crate::testutil::TempDir,
    }

    impl TwoBoxes {
        const A: &'static str = "web-a";
        const B: &'static str = "api-b";

        fn new() -> TwoBoxes {
            let dir = crate::testutil::tempdir();
            std::fs::create_dir_all(dir.join("state")).unwrap();
            std::fs::write(dir.join("state/containers"), "").unwrap();
            std::fs::write(dir.join("state/log"), "").unwrap();
            let docker = crate::testutil::docker_stand_in(dir.join("docker.real"), FAKE_DOCKER);
            let fleet = TwoBoxes {
                _docker: docker,
                dir,
            };
            fleet.starts(Self::A);
            fleet.starts(Self::B);
            fleet
        }

        /// A box named `name`: its folders and its docker.
        fn starts(&self, name: &str) {
            let dir = &self.dir;
            let block = DOCKER_SHIM_SH;
            std::fs::create_dir_all(dir.join(format!("fleet/{name}/tree"))).unwrap();
            std::fs::create_dir_all(dir.join(format!("home-{name}"))).unwrap();
            let shim = dir.join(format!("shim-{name}"));
            crate::testutil::write_executable(
                &shim,
                format!(
                    "#!/bin/sh\nskein_box='{name}'\nskein_docker='{}'\nskein_fleet='{}'\n\
                     skein_cgroup_parent='{}'\n{block}\n",
                    dir.join("docker.real").display(),
                    dir.join("fleet").display(),
                    container_cgroup_parent_for(false, name),
                ),
            );
        }

        /// The project `docker compose <args>` is of, typed in box `name` at `cwd` in its checkout.
        fn project(&self, name: &str, cwd: &str, env: &[(&str, &str)], args: &[&str]) -> String {
            let args = [&["compose"], args, &["config"]].concat();
            let out = self.docker(name, &format!("fleet/{name}/tree/{cwd}"), env, &args);
            let said = String::from_utf8_lossy(&out.stdout).to_string();
            let first = said.lines().next().unwrap_or_default();
            first.trim_start_matches("name: ").to_string()
        }

        fn write(&self, path: &str, body: &str) {
            let path = self.dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }

        /// A container the daemon already holds, as a line of `state/containers`.
        fn holds(&self, line: &str) {
            self.has("containers", line);
        }

        /// One more line of `state/<kind>`.
        fn has(&self, kind: &str, line: &str) {
            let path = self.dir.join("state").join(kind);
            let mut all = std::fs::read_to_string(&path).unwrap_or_default();
            all.push_str(line);
            all.push('\n');
            std::fs::write(path, all).unwrap();
        }

        /// `docker <args>` in box `name`, from `cwd` (under the scratch directory), with `env` set.
        fn docker(
            &self,
            name: &str,
            cwd: &str,
            env: &[(&str, &str)],
            args: &[&str],
        ) -> std::process::Output {
            let mut command = std::process::Command::new("sh");
            command
                .arg(self.dir.join(format!("shim-{name}")))
                .args(args)
                .current_dir(self.dir.join(cwd))
                .env("HOME", self.dir.join(format!("home-{name}")))
                .env("FAKE_DOCKER_STATE", self.dir.join("state"))
                .env_remove("XDG_CACHE_HOME")
                .env_remove("COMPOSE_FILE")
                .env_remove("COMPOSE_PROJECT_NAME")
                .env_remove("COMPOSE_ENV_FILES")
                .env_remove("COMPOSE_PATH_SEPARATOR")
                .env_remove("SKEIN_DOCKER_ANY_BOX")
                .stdin(std::process::Stdio::null());
            for (k, v) in env {
                command.env(k, v);
            }
            command.output().expect("run the docker shim")
        }

        /// The containers the daemon holds, as `name -> label`.
        fn labels(&self) -> std::collections::BTreeMap<String, String> {
            std::fs::read_to_string(self.dir.join("state/containers"))
                .unwrap()
                .lines()
                .filter_map(|l| {
                    let mut f = l.split('|');
                    Some((f.next()?.to_string(), f.next()?.to_string()))
                })
                .collect()
        }

        /// The calls that reached the daemon since the last time this was asked, and clears them.
        fn reached(&self) -> Vec<String> {
            let path = self.dir.join("state/log");
            let log = std::fs::read_to_string(&path).unwrap();
            std::fs::write(&path, "").unwrap();
            log.lines().map(str::to_string).collect()
        }

        /// Two compose stacks, one per box, started the two ways compose is ordinarily started: box A
        /// from a subdirectory of its project with no file named, so compose's own search finds it;
        /// box B with `-f` and `-p`.
        fn with_two_stacks() -> TwoBoxes {
            let fleet = TwoBoxes::new();
            fleet.write(
                "fleet/web-a/tree/deploy/compose.yaml",
                "name: deploy\nservices:\n  db:\n    image: postgres\n  web:\n    image: nginx\n    cgroup_parent: /mine\n",
            );
            fleet.write("fleet/web-a/tree/deploy/sub/.keep", "");
            fleet.write(
                "fleet/api-b/tree/stack.yml",
                "services:\n  cache:\n    image: redis\n",
            );
            for (name, cwd, args) in [
                (
                    Self::A,
                    "fleet/web-a/tree/deploy/sub",
                    &["compose", "up", "-d"][..],
                ),
                (
                    Self::B,
                    "fleet/api-b/tree",
                    &["compose", "-f", "stack.yml", "-p", "stackb", "up", "-d"][..],
                ),
            ] {
                let up = fleet.docker(name, cwd, &[], args);
                assert!(
                    up.status.success() && up.stderr.is_empty(),
                    "{name}'s `docker {}` did not run cleanly: {}",
                    args.join(" "),
                    String::from_utf8_lossy(&up.stderr)
                );
            }
            fleet.reached();
            fleet
        }
    }

    /// **A compose stack carries the label of the box that started it** (SKEIN-1520 (a)). On
    /// 2026-11-22 none of the 16 containers on the fleet's daemon had one, and every one of them
    /// was compose's: compose makes its containers through the API, never through `docker run`, so
    /// the shim's stamp never reached them.
    ///
    /// Fails if the shim stops adding its file for compose (every label below comes back empty), if
    /// it names the file in a way that turns compose's own search off without naming what the search
    /// found (box A's `up` then has no project), or if it writes another box's name.
    #[test]
    fn two_boxes_compose_stacks_each_carry_their_own_box() {
        let fleet = TwoBoxes::with_two_stacks();
        let labels = fleet.labels();
        let expect: std::collections::BTreeMap<String, String> = [
            ("deploy-db-1", "web-a"),
            ("deploy-web-1", "web-a"),
            ("stackb-cache-1", "api-b"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert_eq!(
            labels, expect,
            "a compose container is not labelled for its box"
        );

        // The box's cgroup too, except where the service named its own.
        let extra = std::fs::read_dir(fleet.dir.join("home-web-a/.cache/skein/compose"))
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .collect::<String>();
        assert_eq!(
            extra,
            "services:\n  db:\n    labels:\n      skein.box: \"web-a\"\n    cgroup_parent: /skein/containers/web-a\n  \
             web:\n    labels:\n      skein.box: \"web-a\"\n",
            "the compose file the shim adds"
        );
    }

    /// **One box's Docker commands stay off another box's containers** (SKEIN-1520 (b)). Every box
    /// shares the daemon, so a box tidying up after itself could take another box's database down.
    ///
    /// Each refusal is asserted by what did NOT reach the daemon and what it still holds, and each
    /// has a control that passes, so a shim that refused everything fails as surely as one that
    /// refused nothing. Fails if the ownership check is dropped from `rm`/`stop`, from compose's
    /// `down`, or if a compose container with no label stops being attributed by the directory
    /// compose recorded.
    #[test]
    fn a_box_cannot_stop_or_remove_another_boxs_containers() {
        let fleet = TwoBoxes::with_two_stacks();
        let destructive = |reached: &[String]| {
            reached
                .iter()
                .filter(|l| {
                    !l.split(' ')
                        .any(|w| matches!(w, "inspect" | "ps" | "config"))
                })
                .cloned()
                .collect::<Vec<_>>()
        };

        // B takes down A's compose project, by its name.
        let down = fleet.docker(TwoBoxes::B, ".", &[], &["compose", "-p", "deploy", "down"]);
        let said = String::from_utf8_lossy(&down.stderr).to_string();
        assert!(!down.status.success(), "B was let take down A's stack");
        assert!(
            said.contains("deploy-db-1 (box web-a)") && said.contains("deploy-web-1 (box web-a)"),
            "the refusal does not say whose they are: {said}"
        );
        assert!(
            said.contains("SKEIN_DOCKER_ANY_BOX=1 docker compose -p deploy down"),
            "the refusal does not give the command to run once the person agrees: {said}"
        );
        assert_eq!(destructive(&fleet.reached()), Vec::<String>::new());

        // B removes and stops A's containers by name, mixed in with its own.
        for args in [
            &["rm", "-f", "stackb-cache-1", "deploy-db-1"][..],
            &["stop", "-t", "5", "deploy-web-1"][..],
            &["container", "kill", "deploy-db-1"][..],
        ] {
            let out = fleet.docker(TwoBoxes::B, ".", &[], args);
            assert!(
                !out.status.success(),
                "B was let run `docker {}`",
                args.join(" ")
            );
            assert_eq!(destructive(&fleet.reached()), Vec::<String>::new());
        }
        assert_eq!(
            fleet.labels().len(),
            3,
            "a container went: {:?}",
            fleet.labels()
        );

        // The controls: each box on its own, and the person's agreement.
        let own = fleet.docker(TwoBoxes::A, ".", &[], &["stop", "-t", "5", "deploy-db-1"]);
        assert!(
            own.status.success(),
            "{}",
            String::from_utf8_lossy(&own.stderr)
        );
        assert_eq!(destructive(&fleet.reached()), vec!["stop -t 5 deploy-db-1"]);
        let own = fleet.docker(TwoBoxes::B, ".", &[], &["compose", "-p", "stackb", "down"]);
        assert!(
            own.status.success(),
            "{}",
            String::from_utf8_lossy(&own.stderr)
        );
        assert_eq!(
            destructive(&fleet.reached()),
            vec!["compose -p stackb down"]
        );
        let agreed = fleet.docker(
            TwoBoxes::B,
            ".",
            &[("SKEIN_DOCKER_ANY_BOX", "1")],
            &["rm", "-f", "deploy-web-1"],
        );
        assert!(agreed.status.success());
        assert_eq!(destructive(&fleet.reached()), vec!["rm -f deploy-web-1"]);

        // A stack started before compose was labelled: whose it is comes from where compose was
        // run. One inside box A, one outside every box.
        let a_dir = fleet.dir.join("fleet/web-a/tree/old");
        fleet.holds(&format!("old-db-1||{}|old|running", a_dir.display()));
        fleet.holds("stray-1||/srv/elsewhere|stray|running");
        let out = fleet.docker(TwoBoxes::B, ".", &[], &["rm", "-f", "old-db-1", "stray-1"]);
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success());
        assert!(
            said.contains("old-db-1 (box web-a)")
                && said.contains("stray-1 (no box: skein cannot tell whose it is)"),
            "{said}"
        );
        fleet.reached();
        let own = fleet.docker(TwoBoxes::A, ".", &[], &["rm", "-f", "old-db-1"]);
        assert!(
            own.status.success(),
            "{}",
            String::from_utf8_lossy(&own.stderr)
        );
        assert_eq!(destructive(&fleet.reached()), vec!["rm -f old-db-1"]);
    }

    const ONE: &str = "services:\n  db:\n    image: postgres\n";

    /// **A compose project nobody named has a name only its box has** (SKEIN-2194), one compose takes,
    /// whatever the box is called, and the same from the folder, below it and with the file named.
    ///
    /// What would make it fail: a name without the box's in it; two boxes whose names differ only in
    /// what compose does not allow, or in where the box's ends and the folder's starts, given one.
    #[test]
    fn an_unnamed_compose_project_goes_by_a_name_only_its_box_has() {
        let fleet = TwoBoxes::new();
        let mut seen = std::collections::BTreeMap::new();
        for name in ["web", "web-a", "Web-a", "web.a", "web_a", "_"] {
            fleet.starts(name);
            for folder in ["", "/a-tree", "/Deploy.d"] {
                fleet.write(&format!("fleet/{name}/tree{folder}/compose.yaml"), ONE);
                let project = fleet.project(name, folder.trim_start_matches('/'), &[], &[]);
                let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
                assert!(project.chars().all(allowed), "{project}");
                assert!(project.starts_with(|c: char| c != '-'), "{project}");
                let other = seen.insert(project.clone(), (name, folder));
                assert_eq!(other, None, "{name}{folder} is {project} too");
            }
        }
        assert_eq!(fleet.project("web-a", "", &[], &[]), "web-a-tree");
        fleet.write("fleet/web-a/tree/sub/.keep", "");
        assert_eq!(fleet.project("web-a", "sub", &[], &[]), "web-a-tree");
        let named = fleet.project("web-a", "sub", &[], &["-f", "../compose.yaml"]);
        assert_eq!(named, "web-a-tree");
    }

    /// **The folder's name stays where somebody chose it, and where skein cannot see whether they
    /// did.**
    ///
    /// What would make it fail: one of these not looked at, so a stack somebody named has a new name
    /// and its data seems gone; or a setting for something else taken for a name.
    #[test]
    fn a_compose_project_somebody_named_keeps_the_name() {
        let fleet = TwoBoxes::new();
        let at = |file: &str| format!("fleet/web-a/tree/{file}");
        let project =
            |env: &[(&str, &str)], args: &[&str]| fleet.project(TwoBoxes::A, "", env, args);
        fleet.write(&at("compose.yaml"), ONE);
        fleet.write(&at("x.env"), "OTHER=1\n export COMPOSE_PROJECT_NAME=tree\n");
        assert_eq!(project(&[], &["-p", "tree"]), "tree");
        assert_eq!(project(&[], &["-ptree"]), "tree");
        assert_eq!(project(&[("COMPOSE_PROJECT_NAME", "tree")], &[]), "tree");
        assert_eq!(project(&[("COMPOSE_ENV_FILES", "x.env")], &[]), "tree");
        assert_eq!(project(&[], &["--env-file", "x.env"]), "tree");
        assert_eq!(project(&[], &["--env-file=x.env"]), "tree");

        fleet.write(&at("over.yaml"), "name: tree\n");
        let both = ["-f", "compose.yaml", "-f", "over.yaml"];
        assert_eq!(project(&[], &both), "tree");
        let both = [("COMPOSE_FILE", "compose.yaml:over.yaml")];
        assert_eq!(project(&both, &[]), "tree");
        fleet.write(&at(".env"), "COMPOSE_FILE=over.yaml\n");
        assert_eq!(project(&[], &[]), "tree");
        fleet.write(&at(".env"), "COMPOSE_PROJECT_NAME=tree\n");
        assert_eq!(project(&[], &[]), "tree");
        fleet.write(&at(".env"), "MY_COMPOSE_PROJECT_NAME=tree\n");
        assert_eq!(project(&[], &[]), "web-a-tree");

        fleet.write(&at("compose.yaml"), "{\n  \"name\": \"tree\"\n}\n");
        assert_eq!(project(&[], &[]), "tree", "as JSON");
        fleet.write(&at("compose.yaml"), "services:\n  name:\n    image: x\n");
        assert_eq!(project(&[], &[]), "web-a-tree", "a service called name");
    }

    /// **A box's stack under the folder's name keeps it while anything of it is there**: a container
    /// or a volume, by its label, by where it was started or by the box's notes. Another box's does
    /// not hold the name, and one that nobody can place leaves it as compose has it.
    ///
    /// What would make it fail: one of those signs not read, so the box's data seems gone; or another
    /// box's stack taken for this one's.
    #[test]
    fn a_boxs_stack_keeps_the_folders_name_while_anything_of_it_is_there() {
        for (kind, line, wants) in [
            ("containers", "tree-db-1|web-a||tree|exited", "tree"),
            (
                "containers",
                "tree-db-1||FLEET/web-a/tree|tree|exited",
                "tree",
            ),
            ("volumes", "tree_data|web-a|tree", "tree"),
            ("notes", "tree_data||tree", "tree"),
            ("containers", "tree-db-1|api-b||tree|running", "web-a-tree"),
            ("volumes", "tree_data|api-b|tree", "web-a-tree"),
            ("volumes", "stack_data||stack", "web-a-tree"),
            ("volumes", "tree_data||tree", "tree"),
        ] {
            let fleet = TwoBoxes::new();
            fleet.write("fleet/web-a/tree/compose.yaml", ONE);
            let line = line.replace("FLEET", fleet.dir.join("fleet").to_str().unwrap());
            if kind == "notes" {
                let notes = "home-web-a/.cache/skein/docker/volumes";
                fleet.write(notes, "tree_data|made-tree_data\n");
                fleet.has("volumes", &line);
            } else {
                fleet.has(kind, &line);
            }
            let project = || fleet.project(TwoBoxes::A, "", &[], &[]);
            assert_eq!(project(), wants, "{kind} {line}");
            // Once the box has a stack under its own name, that is its stack.
            fleet.has("volumes", "web-a-tree_data|web-a|web-a-tree");
            assert_eq!(project(), "web-a-tree", "{kind} {line}");
        }
    }

    /// **An old volume nobody can place is asked about before a stack uses it** (SKEIN-2198): nothing is
    /// started, and the two lines it says each work as printed and settle it, one with the old data and
    /// one without. A command that uses no volume, a volume with a name of its own and a stack whose
    /// file has no such volume are not asked about.
    ///
    /// What would make it fail: the volume used, or left, without a word; a line that is asked again or
    /// is of the wrong project; or the question put where neither answer would change anything.
    #[test]
    fn an_old_volume_nobody_can_place_is_asked_about_before_it_is_used() {
        let with = |volume: &str| format!("{ONE}volumes:\n  data:\n    name: {volume}\n");
        let begin = |volume: &str| {
            let fleet = TwoBoxes::new();
            fleet.write("fleet/web-a/tree/compose.yaml", &with(volume));
            fleet.has("volumes", "tree_data||tree");
            fleet.has("volumes", "fixed||tree");
            fleet
        };
        let run = |fleet: &TwoBoxes, env: &[(&str, &str)], args: &[&str]| {
            let args = [&["compose"], args].concat();
            let out = fleet.docker(TwoBoxes::A, "fleet/web-a/tree", env, &args);
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stderr).to_string(),
            )
        };
        for (project, container) in [("tree", "tree-db-1"), ("web-a-tree", "web-a-tree-db-1")] {
            let fleet = begin("tree_data");
            for args in [
                &["up", "-d"][..],
                &["create"][..],
                &["run", "db", "sh", "-h"][..],
            ] {
                let (ran, said) = run(&fleet, &[], args);
                let line = args.join(" ");
                assert!(!ran, "`{line}` used the volume: {said}");
                assert!(said.contains(":\n  tree_data\n"), "{said}");
                for name in ["tree", "web-a-tree"] {
                    let answer = format!("\n  COMPOSE_PROJECT_NAME={name} docker compose {line}\n");
                    assert!(said.contains(&answer), "{said}");
                }
                assert_eq!(changes(&fleet), Vec::<String>::new(), "`{line}`");
            }
            for args in [&["ps"][..], &["up", "--dry-run"][..]] {
                let (ran, said) = run(&fleet, &[], args);
                assert!(ran && said.is_empty(), "{args:?}: {said}");
            }

            let fleet = begin("tree_data");
            let chosen = [("COMPOSE_PROJECT_NAME", project)];
            let (ran, said) = run(&fleet, &chosen, &["up", "-d"]);
            assert!(ran && said.is_empty(), "{project}: {said}");
            let started = fleet.labels();
            assert_eq!(started[container], "web-a");
            // Settled: with no name given it is the same stack.
            let (ran, said) = run(&fleet, &[], &["up", "-d"]);
            assert!(ran && said.is_empty(), "{project}: {said}");
            assert_eq!(fleet.labels(), started);
        }
        for file in [with("fixed"), ONE.to_string()] {
            let fleet = begin("tree_data");
            fleet.write("fleet/web-a/tree/compose.yaml", &file);
            let (ran, said) = run(&fleet, &[], &["up", "-d"]);
            assert!(ran && said.is_empty(), "{file}: {said}");
        }
        let fleet = begin("tree_data");
        let agreed = [("SKEIN_DOCKER_ANY_BOX", "1")];
        let (ran, said) = run(&fleet, &agreed, &["up", "-d"]);
        assert!(ran && said.is_empty(), "{said}");
    }

    /// The calls that change something, of those that reached the daemon.
    fn changes(fleet: &TwoBoxes) -> Vec<String> {
        let asks = |w: &str| matches!(w, "inspect" | "ps" | "config" | "ls");
        let reached = fleet.reached().into_iter();
        reached.filter(|l| !l.split(' ').any(asks)).collect()
    }

    /// `docker <args>` in `name` is refused, nothing it would change reaches the daemon, and the
    /// refusal says `whose` and ends with the line to run once the person agrees.
    fn refused(fleet: &TwoBoxes, name: &str, args: &[&str], whose: &[&str]) {
        let out = fleet.docker(name, ".", &[], args);
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        let line = args.join(" ");
        assert!(!out.status.success(), "{name} was let run `docker {line}`");
        for whose in whose {
            assert!(said.contains(whose), "`docker {line}` in {name}: {said}");
        }
        assert!(
            said.contains(&format!("\n  SKEIN_DOCKER_ANY_BOX=1 docker {line}\n")),
            "{said}"
        );
        assert_eq!(changes(fleet), Vec::<String>::new(), "`docker {line}`");
    }

    /// `docker <args>` in `name` runs, says nothing of its own, and reaches the daemon.
    fn passes(fleet: &TwoBoxes, name: &str, env: &[(&str, &str)], args: &[&str]) {
        let out = fleet.docker(name, ".", env, args);
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        let line = args.join(" ");
        assert!(out.status.success(), "`docker {line}` in {name}: {said}");
        assert_eq!(changes(fleet).last(), Some(&line), "{said}");
    }

    /// **One box's Docker commands stay off another box's volumes, networks and images**
    /// (SKEIN-2138), whose data an agent could otherwise delete without knowing whose it was. Each
    /// is told by its label, or by the containers that use it, and one nobody can be named for is
    /// refused with that said. So is one docker has and does not describe in the form asked for.
    ///
    /// What would make it fail: `volume rm`, `network rm` or `rmi` passed straight through; the
    /// containers not asked; an object of no known box let go, or refused without saying so; or
    /// the box's own refused.
    #[test]
    fn a_box_cannot_remove_another_boxs_volume_network_or_image() {
        let fleet = TwoBoxes::new();
        let (a, b) = (TwoBoxes::A, TwoBoxes::B);
        fleet.holds("pg|web-a|||exited");
        for (kind, rm, id) in [
            ("volumes", &["volume", "rm"][..], ""),
            ("volumes", &["volume", "remove", "-f"][..], ""),
            ("networks", &["network", "rm"][..], ""),
            ("images", &["rmi", "-f"][..], "id-"),
            ("images", &["image", "rm"][..], "id-"),
        ] {
            let with = |names: &[&'static str]| -> Vec<&'static str> {
                rm.iter().chain(names).copied().collect()
            };
            for state in [kind, "uses"] {
                std::fs::write(fleet.dir.join("state").join(state), "").unwrap();
            }
            fleet.has(kind, "used||");
            fleet.has("uses", &format!("pg|{id}used"));
            fleet.has(kind, "unsaid||");
            fleet.has(kind, "stray||");
            refused(
                &fleet,
                b,
                &with(&["used", "stray", "unsaid"]),
                &[
                    &format!("some of these {kind} are not this box's (api-b)"),
                    "\n  used (box web-a)\n",
                    "\n  stray (no box: skein cannot tell whose it is)\n",
                    "\n  unsaid (no box: skein cannot tell whose it is)\n",
                ],
            );
            // Its own, one docker does not know, and another's once the person agreed.
            passes(&fleet, a, &[], &with(&["used"]));
            passes(&fleet, b, &[], &with(&["never-was"]));
            let agreed = [("SKEIN_DOCKER_ANY_BOX", "1")];
            passes(&fleet, b, &agreed, &with(&["stray"]));
        }
    }

    /// **What a box makes says it is that box's, so it removes it with no extra step** and another
    /// box is told whose it is: a volume or network it creates, a volume `docker run` makes for a
    /// container, though `--rm` leaves no container behind, and an image it builds, pulls or tags.
    ///
    /// What would make it fail: the label missing from any of the ways a volume is made, or put on
    /// one that was already there; a volume made of a word of the container's own command, or of a
    /// folder; or an image's name not noted.
    #[test]
    fn what_a_box_makes_it_can_remove() {
        let fleet = TwoBoxes::new();
        let (a, b) = (TwoBoxes::A, TwoBoxes::B);
        for args in [
            &["volume", "create", "made"][..],
            &["network", "create", "net"][..],
            &[
                "run", "--rm", "-v", "cache:/c", "img", "sh", "-v", "word:/x",
            ][..],
            &[
                "run",
                "-itv",
                "short:/c",
                "-e",
                "X=1",
                "--volume=long:/l:ro",
                "img",
            ][..],
            &[
                "run",
                "--name",
                "n",
                "--mount",
                "type=volume,source=mnt,target=/m",
                "img",
            ][..],
            &[
                "run",
                "-v",
                "/srv:/s",
                "-v",
                "./here:/h",
                "--mount",
                "type=bind,src=x,dst=/y",
                "img",
            ][..],
            &["run", "--volume-driver", "nfs", "-v", "far:/f", "img"][..],
        ] {
            // The stand-in has no `run`, which is after what is judged here.
            fleet.docker(a, ".", &[], args);
        }
        std::fs::remove_file(fleet.dir.join("docker.real.not-told")).unwrap();
        let held =
            |kind: &str| std::fs::read_to_string(fleet.dir.join("state").join(kind)).unwrap();
        assert_eq!(
            held("volumes"),
            "made|web-a|\ncache|web-a|\nshort|web-a|\nlong|web-a|\nmnt|web-a|\n"
        );
        assert_eq!(held("networks"), "net|web-a|\n");
        fleet.reached();
        refused(
            &fleet,
            b,
            &["volume", "rm", "cache"],
            &["cache (box web-a)"],
        );
        refused(&fleet, b, &["network", "rm", "net"], &["net (box web-a)"]);
        passes(&fleet, a, &[], &["volume", "rm", "made", "cache", "mnt"]);
        passes(&fleet, a, &[], &["network", "rm", "net"]);

        passes(&fleet, a, &[], &["build", "-t", "built", "."]);
        passes(&fleet, a, &[], &["pull", "pulled"]);
        passes(&fleet, a, &[], &["tag", "built", "tagged"]);
        for image in ["built", "pulled", "tagged"] {
            refused(&fleet, b, &["rmi", image], &["(no box: skein cannot tell"]);
            passes(&fleet, a, &[], &["rmi", image]);
        }
    }

    /// **`docker compose down -v` removes a box's own stack with its data, and not another's**: also
    /// after a plain `down`, which leaves no container to tell whose the volume is, and for a volume
    /// made before skein labelled them. Two checkouts of one repo have the same project name, so the
    /// second `down -v` here is a slip a box can make.
    ///
    /// What would make it fail: the volume not labelled at `up`; made without compose's own labels,
    /// so compose warns of it; one made that no service mounts; `down -v` judged only by its containers; or a volume not noted
    /// before its last container goes.
    #[test]
    fn compose_down_with_volumes_keeps_to_the_boxs_own_data() {
        let (a, b) = (TwoBoxes::A, TwoBoxes::B);
        let fleet = TwoBoxes::new();
        let file = "services:\n  db:\n    image: postgres\n    volumes:\n      - type: volume\n        \
                    source: data\n      - type: volume\n        source: tuned\n\
                    volumes:\n  data:\n    name: stack_data\n  spare:\n    name: stack_spare\n  \
                    old:\n    name: stack_old\n  far:\n    name: far\n    external: true\n  tuned:\n    \
                    name: tuned\n    driver_opts:\n      type: nfs\n";
        fleet.write("fleet/web-a/tree/compose.yaml", file);
        let at = fleet.dir.join("fleet/web-a/tree/compose.yaml");
        let compose = |rest: &[&'static str]| -> Vec<String> {
            let named = ["compose", "-f", at.to_str().unwrap(), "-p", "stack"];
            named.iter().chain(rest).map(|s| s.to_string()).collect()
        };
        let run = |name: &str, rest: &[&'static str]| {
            let args = compose(rest);
            fleet.docker(
                name,
                ".",
                &[],
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        };
        // One from before, which only its container tells of, and one of nobody's outside the project.
        fleet.has("volumes", "stack_old||stack");
        fleet.has("volumes", "far||");
        fleet.has("uses", "stack-db-1|stack_old");
        let up = run(a, &["up", "-d"]);
        assert!(up.status.success() && up.stderr.is_empty(), "{up:?}");
        let made: Vec<String> = changes(&fleet);
        assert_eq!(
            made[0],
            "volume create --label skein.box=web-a --label com.docker.compose.project=stack \
             --label com.docker.compose.volume=data stack_data"
        );
        assert_eq!(made.len(), 2, "more than one volume was made: {made:?}");

        let down = run(a, &["down"]);
        assert!(down.status.success(), "{down:?}");
        fleet.reached();
        assert_eq!(fleet.labels().len(), 0, "the containers are gone");

        let args = compose(&["down", "-v"]);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        refused(
            &fleet,
            b,
            &args,
            &["stack_data (box web-a)", "stack_old (no box"],
        );
        refused(
            &fleet,
            b,
            &["compose", "-p", "stack", "down", "--volumes"],
            &["stack_data (box web-a)"],
        );
        passes(&fleet, a, &[], &args);
        passes(&fleet, a, &[], &["volume", "rm", "stack_old", "stack_data"]);
        // The external one was never the stack's.
        refused(&fleet, a, &["volume", "rm", "far"], &["far (no box"]);
    }

    /// **A prune reaches every box, so it asks first** (SKEIN-1520 (c)). Refused unless the caller
    /// filtered it to this box's label or the person agreed, and the refusal offers the filtered
    /// one.
    ///
    /// Fails if any prune passes unfiltered (the refused ones then reach the daemon), or if the
    /// filtered one is refused too.
    #[test]
    fn a_prune_reaches_every_box_so_it_asks_first() {
        let fleet = TwoBoxes::with_two_stacks();
        for args in [
            &["system", "prune", "-af"][..],
            &["container", "prune", "-f"][..],
            &["volume", "prune", "-a"][..],
            &["--context", "default", "image", "prune"][..],
            &["container", "prune", "--filter", "label=skein.box=web-a"][..],
        ] {
            let out = fleet.docker(TwoBoxes::B, ".", &[], args);
            let said = String::from_utf8_lossy(&out.stderr).to_string();
            assert!(!out.status.success(), "`docker {}` ran", args.join(" "));
            assert!(
                said.contains("docker container prune --filter label=skein.box=api-b"),
                "the refusal does not offer the prune of this box's own: {said}"
            );
            assert_eq!(
                fleet.reached(),
                Vec::<String>::new(),
                "`docker {}`",
                args.join(" ")
            );
        }
        for (env, args) in [
            (
                &[][..],
                &[
                    "container",
                    "prune",
                    "--filter",
                    "label=skein.box=api-b",
                    "-f",
                ][..],
            ),
            (
                &[][..],
                &["container", "prune", "--filter=label=skein.box=api-b"][..],
            ),
            (
                &[("SKEIN_DOCKER_ANY_BOX", "1")][..],
                &["system", "prune", "-af"][..],
            ),
        ] {
            let out = fleet.docker(TwoBoxes::B, ".", env, args);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(fleet.reached(), vec![args.join(" ")]);
        }
    }

    /// **A box's stop stops its containers and keeps them; destroying the box removes them** (the
    /// owner, 2026-12-15: "when box is removed, remove the docker/compose stack as well. But when
    /// box is stopped, just stop the docker/compose stack"). Run through the real stop and destroy
    /// scripts, against two boxes' compose stacks and a `docker run` container of box A's.
    ///
    /// What would make it fail: the stop going back to `rm -f` (A's containers are gone after the
    /// stop, not exited); the destroy given the stop's `docker stop` (they are still there after
    /// it); either aimed past the box's label (B's stack is touched); or the backstop dropped (the
    /// box's container cgroup is not written). And a restart has to find the stopped containers
    /// again: the next `compose up` and `docker start` run them, with no second copy made.
    #[test]
    fn a_stop_keeps_a_boxs_stacks_stopped_and_a_destroy_removes_them() {
        let fleet = TwoBoxes::with_two_stacks();
        fleet.holds("loose-1|web-a|||running");
        let mut pins = env_pins();
        pins.set("SKEIN_TEST_DOCKER", fleet.dir.join("docker.real"));
        pins.set("FAKE_DOCKER_STATE", fleet.dir.join("state"));
        pins.set("SKEIN_TEST_CGROUP_ROOT", fleet.dir.join("cgroup"));
        pins.set("SKEIN_FLEET_ROOT", fleet.dir.join("placed"));
        let kill = fleet.dir.join("cgroup/skein/containers/web-a/cgroup.kill");
        std::fs::create_dir_all(kill.parent().unwrap()).unwrap();
        std::fs::write(&kill, "").unwrap();
        let sock = fleet.dir.join("session.sock");
        std::fs::write(&sock, "").unwrap();
        let rec = crate::place::PlaceRecord {
            sock: sock.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let states = || -> std::collections::BTreeMap<String, String> {
            std::fs::read_to_string(fleet.dir.join("state/containers"))
                .unwrap()
                .lines()
                .filter_map(|l| {
                    Some((
                        l.split('|').next()?.to_string(),
                        l.rsplit('|').next()?.to_string(),
                    ))
                })
                .collect()
        };
        let all = |pairs: &[(&str, &str)]| -> std::collections::BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        // As root, with `sudo` made harmless: the stop's cgroup write is to the pinned scratch tree.
        let run_as_root = |script: &str| -> i32 {
            assert!(!script.contains("/sys/fs/cgroup"), "{script}");
            std::process::Command::new("bash")
                .arg("-c")
                .arg(format!("sudo() {{ \"$@\"; }}\n{script}\n"))
                .stdin(std::process::Stdio::null())
                .status()
                .unwrap()
                .code()
                .unwrap_or(-1)
        };

        assert_eq!(run_as_root(&crate::fleet::stop_script("web-a", &rec)), 0);
        assert_eq!(
            states(),
            all(&[
                ("deploy-db-1", "exited"),
                ("deploy-web-1", "exited"),
                ("loose-1", "exited"),
                ("stackb-cache-1", "running"),
            ]),
            "a stop of web-a did not leave exactly its own containers stopped and kept"
        );
        assert_eq!(
            std::fs::read_to_string(&kill).unwrap().trim(),
            "1",
            "the stop's backstop for a daemon that does not answer is gone"
        );

        // The restart: the same project and the same container, started again rather than made again.
        let up = fleet.docker(
            TwoBoxes::A,
            "fleet/web-a/tree/deploy/sub",
            &[],
            &["compose", "up", "-d"],
        );
        assert!(
            up.status.success(),
            "{}",
            String::from_utf8_lossy(&up.stderr)
        );
        let start = fleet.docker(TwoBoxes::A, ".", &[], &["start", "loose-1"]);
        assert!(
            start.status.success(),
            "{}",
            String::from_utf8_lossy(&start.stderr)
        );
        assert_eq!(
            states(),
            all(&[
                ("deploy-db-1", "running"),
                ("deploy-web-1", "running"),
                ("loose-1", "running"),
                ("stackb-cache-1", "running"),
            ])
        );

        let name = crate::util::Name::new("web-a").unwrap();
        assert_eq!(run_as_root(&crate::sandbox::destroy_script(&name, &rec)), 0);
        assert_eq!(
            states(),
            all(&[("stackb-cache-1", "running")]),
            "destroying web-a did not remove exactly its own containers"
        );
    }

    /// **A Docker that answers nothing holds up neither a stop nor a delete, and a container that is
    /// slow to stop is left to it** (SKEIN-2164). The real scripts, with each time limit cut to one
    /// second: one with no limit hangs here as it would in a fleet, and is ended as a failure.
    ///
    /// What would make it fail: a `docker` with no `timeout` before it (the script never ends); the
    /// kill of the box's containers not reached, or the box's files left, after a daemon said nothing;
    /// or the kill made while the daemon is still stopping a container that has its own time to do it.
    #[test]
    fn a_docker_that_hangs_holds_up_no_stop_and_a_slow_container_is_not_killed() {
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_TEST_DOCKER", dir.join("docker"));
        pins.set("SKEIN_TEST_CGROUP_ROOT", dir.join("cgroup"));
        pins.set("SKEIN_FLEET_ROOT", dir.join("placed"));
        let name = crate::util::Name::new("web-a").unwrap();
        let rec = crate::place::PlaceRecord {
            sock: dir.join("session.sock").to_string_lossy().into_owned(),
            ..Default::default()
        };
        let kill = dir.join("cgroup/skein/containers/web-a/cgroup.kill");
        std::fs::create_dir_all(kill.parent().unwrap()).unwrap();
        let root = dir.join("placed/web-a");
        let hangs = "case \"$1\" in ps|stop|rm) exec sleep 60 ;; *) not_told ;; esac";
        let slow = "case \"$1\" in ps) echo c1 ;; stop|rm) exec sleep 60 ;; *) not_told ;; esac";
        let stop = crate::fleet::stop_script("web-a", &rec);
        let delete = crate::sandbox::destroy_script(&name, &rec);
        for (case, docker, script, killed) in [
            ("a stop, Docker hung", hangs, &stop, true),
            ("a delete, Docker hung", hangs, &delete, true),
            ("a stop, a slow container", slow, &stop, false),
            ("a delete, a slow container", slow, &delete, true),
        ] {
            let _docker = crate::testutil::docker_stand_in(dir.join("docker"), docker);
            std::fs::write(&kill, "").unwrap();
            std::fs::create_dir_all(root.join("tree")).unwrap();
            assert!(!script.contains("/sys/fs/cgroup"), "{script}");
            let ended = std::process::Command::new("timeout")
                .args(["30", "bash", "-c"])
                .arg(format!(
                    "sudo() {{ \"$@\"; }}\n\
                     timeout() {{ [ \"$1\" = -k ] || return 99; shift 3; command timeout 1 \"$@\"; }}\n\
                     {script}\n"
                ))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert_eq!(ended.code(), Some(0), "{case}: it did not end by itself");
            assert_eq!(
                std::fs::read_to_string(&kill).unwrap().trim() == "1",
                killed,
                "{case}: whether the box's containers were killed"
            );
            assert_eq!(
                root.exists(),
                case.starts_with("a stop"),
                "{case}: the box's files"
            );
        }
    }

    /// **A test that has not named a docker is refused, and one that has gets that docker**
    /// (SKEIN-1408). The scripts and both direct callers take their program from here, so this is
    /// the one place a test can be kept off the machine's real daemon.
    ///
    /// What would make it fail: the guard answering `docker` when the variable is unset (the
    /// sabotage that was run: `refused` comes back `Ok("docker")`), or the scripts going back to a
    /// bare `docker`, which the second half catches in each of them.
    #[test]
    fn a_test_that_has_not_named_a_docker_is_refused_the_real_one() {
        let mut pins = env_pins();
        pins.set("SKEIN_TEST_DOCKER", "");
        let refused = std::panic::catch_unwind(docker_program);
        let said = refused
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<String>().cloned())
            .unwrap_or_default();
        assert!(
            refused.is_err() && said.contains("$SKEIN_TEST_DOCKER is unset"),
            "an unpinned test was handed a docker rather than refused: {refused:?}"
        );

        pins.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        pins.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        assert_eq!(docker_program(), "/dev/null/docker");
        for (what, script) in [
            ("the stop's stop", box_containers_stop("web-feat-x")),
            ("the destroy's removal", box_containers_remove("web-feat-x")),
            ("the stop's orphan report", unattributed_containers()),
        ] {
            let bare = script.replace("'/dev/null/docker'", "").contains("docker ");
            assert!(
                !bare,
                "{what} runs a `docker` other than the one the test named:\n{script}"
            );
        }
    }
    /// SKEIN-2020: the boxes go under agent's user manager only beside a rootless daemon, with the
    /// boxes' unit running, on a cgroup2 mount with `nsdelegate`, and from a process under that
    /// manager; any one missing keeps them in root's `skein`, with the reason. Fails if the
    /// `nsdelegate` check is dropped or reads another mount's options, if a missing unit or a
    /// login session's cgroup is not noticed, or if a rootful fleet (sbx) is moved.
    #[test]
    fn the_boxes_go_under_the_user_manager_only_on_a_mount_with_nsdelegate() {
        let root = tempdir();
        let root = root.to_string_lossy().into_owned();
        let with = format!(
            "proc /proc proc rw 0 0\ncgroup2 {root} cgroup2 rw,nosuid,nodev,noexec,relatime,nsdelegate,memory_recursiveprot 0 0\n"
        );
        let without = format!(
            "cgroup2 /elsewhere cgroup2 rw,nsdelegate 0 0\ncgroup2 {root} cgroup2 rw,nosuid,nodev,noexec,relatime 0 0\n"
        );
        let managed = format!(
            "0::/{}/app.slice/skein.service\n",
            user_manager_cgroup_rel()
        );
        let session = "0::/user.slice/user-1000.slice/session-3.scope\n";
        assert_eq!(
            boxes_tree_at(false, &root, &with, &managed),
            BoxesTree::Root
        );
        let missing = boxes_tree_at(true, &root, &with, &managed);
        assert!(
            matches!(&missing, BoxesTree::Kept(why) if why.contains(BOXES_UNIT)),
            "{missing:?}"
        );
        std::fs::create_dir_all(format!(
            "{root}/{}/{FLEET_SLICE}/{BOXES_UNIT}",
            user_manager_cgroup_rel()
        ))
        .unwrap();
        assert_eq!(
            boxes_tree_at(true, &root, &with, &managed),
            BoxesTree::UserManager
        );
        let outside = boxes_tree_at(true, &root, &with, session);
        assert!(
            matches!(&outside, BoxesTree::Kept(why) if why.contains("session-3.scope")),
            "{outside:?}"
        );
        let kept = boxes_tree_at(true, &root, &without, &managed);
        assert!(
            matches!(&kept, BoxesTree::Kept(why) if why.contains("nsdelegate")),
            "{kept:?}"
        );
        assert_eq!(boxes_cgroup_rel_for(&kept), "skein");
        assert_eq!(
            boxes_cgroup_rel_for(&BoxesTree::UserManager),
            format!(
                "{}/skein.slice/skein-boxes.service/boxes",
                user_manager_cgroup_rel()
            )
        );
    }
}
