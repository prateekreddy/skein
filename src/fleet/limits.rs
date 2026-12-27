//! Memory ceilings and guarantees: the plan, each box's and the fleet's cgroup limits, how
//! they are read back, and pressure as a rate.

use super::*;

/// How the sandbox's memory is divided, in MiB.
///
/// Three claims on one VM, and until this existed only the first was written down:
///
/// * **boxes** — the whole workload, and all of it under `/sys/fs/cgroup/skein`: everything the
///   agents and their builds run, *and* the containers they start, which dockerd is pointed at
///   [`CONTAINER_CGROUP`] so that they land inside the same parent rather than beside it;
/// * **plumbing** — the sandbox's own container: its init, the ssh-agent forwarder, dockerd and
///   containerd themselves;
/// * **reserve** — everything outside the workload: the kernel, and the VM-level services that
///   answer the host. Capped by nobody, because it is what everything else is measured against.
///
/// The workload is **one** share rather than a boxes half and a Docker half, and that is the whole
/// of what "bounded together" means here. Splitting it read like two protections and was one and a
/// half: only `skein` can actually be capped ([`fleet_limits`] says why `docker` cannot), so the
/// Docker half was never a ceiling on Docker — it was memory withheld from the boxes on Docker's
/// behalf. A fleet whose boxes wanted 20 GB with no container running was told no, and the third
/// held back for `docker build` protected nothing, because nothing was written on that cgroup.
///
/// So the pool is shared and taken first-come: a box may fill it when Docker is idle, and a build
/// may fill it when the boxes are. Sharing it does not mean giving up the bound. The containers are
/// nested *inside* the cgroup that carries the ceiling, so the two are held to the total between
/// them by the same one limit that holds the boxes — and an overshoot is an OOM in whichever of
/// them caused it, never in the sandbox's own processes. The reserve and plumbing shares, the ones
/// that keep the sandbox answering at all, are untouched by the merge.
///
/// The reserve is the point of the whole exercise. There is no swap in the sandbox, so reaching the
/// VM's memory is not a slowdown, it is the kernel's global OOM killer choosing a victim — and it
/// picks by badness, not by blame, so the process it kills is as likely to be what answers the host
/// as the build that caused it. A sandbox whose plumbing was killed is exactly a sandbox that
/// "stops responding" and only comes back when it is cycled. Keeping the shares' sum below the
/// total converts that into an OOM *inside* the offending cgroup, which kills a build.
pub struct MemoryPlan {
    pub boxes: u64,
    pub plumbing: u64,
    pub reserve: u64,
}

/// The division above, of the memory this sandbox has ([`sandbox_memory_mib`]), or `None` when
/// there is no number to divide.
///
/// **Measured, not configured** (the owner, 2026-09-27). [`Config::fleet_memory`] is what the next
/// create asks sbx for; the sandbox running now keeps the size it was made with, and a ceiling
/// divided from a size it does not have bounds nothing.
///
/// **The setting is the fallback, when nothing could be measured**: a sandbox that has not
/// answered yet, or a `/proc/meminfo` that printed nothing. That is still the size somebody
/// stated, and the launcher shrinks what it is handed to the `MemTotal` it finds
/// ([`fleet_limits`]), so a fallback larger than the machine is caught there rather than trusted.
/// No plan at all would leave every box uncapped, which is the failure this exists to prevent.
pub fn memory_plan() -> Option<MemoryPlan> {
    let total = sandbox_memory_mib().or_else(|| parse_mib(&load_config().fleet_memory))?;
    // A fixed gigabyte plus 2%, because what this covers is mostly *fixed*: the VM's own services
    // do not grow with the size of the VM, and only the kernel's own structures (page tables,
    // per-cpu areas, slab) scale at all. A flat percentage therefore reserves far too much of a big
    // fleet and, at 10%, was 4.6× what a live 26 GiB sandbox actually had outside both cgroups —
    // measured at 574 MiB, of which 191 MiB was unreclaimable kernel memory.
    //
    // It is not tighter than that because the failure it prevents is not graceful. With no swap,
    // overshooting is an instant kill rather than a slowdown, and the victim is chosen across the
    // whole VM — so the cost of being wrong is a dead sandbox, not a slow one. Never more than half
    // either, so a tiny configured total still leaves something to work in.
    let reserve = (1024 + total / 50).min(total / 2);
    // Small and flat: the sandbox's own container holds 70 MiB of anonymous memory on a live fleet.
    // The ~1.7 GiB beside it is page cache and dentry slab, which reclaims under pressure rather
    // than needing to be owned. This is headroom for dockerd and containerd growing with the number
    // of containers, not a share of the workload.
    let plumbing = 512.min(total / 8);
    // Everything left over is the workload's, in one share. A third of it used to be set aside for
    // Docker; see [`MemoryPlan`] for why holding it back protected nothing and cost the boxes a
    // third of the fleet whenever no container was running.
    let boxes = total.saturating_sub(reserve + plumbing);
    Some(MemoryPlan {
        boxes,
        plumbing,
        reserve,
    })
}

/// The per-box cgroup limits, as the `key=value,…` spec `box-session.sh` applies.
///
/// Memory only. **CPU is deliberately not capped**: `cpu.weight` is already equal for every box, so
/// they fair-share under contention and a lone box still gets every core — and capping it would
/// leave cores idle while a box waits, which is the exact waste the shared sandbox exists to end.
/// Memory is different because it is not reclaimable on demand: two boxes wanting 20 GB do not each
/// get 13 slowly, they hit the wall and the kernel starts killing things.
///
/// `max` is what stops one box taking the rest of the boxes down with it. `high` sits below it so
/// the kernel throttles and reclaims first — a box that briefly overshoots gets slower rather than
/// losing its turn.
///
/// Defaults are 70% and 55% **of the boxes' share** ([`memory_plan`]), not of the whole VM. They
/// were once fractions of the fleet total, which read like a protection and was not one: 70% of the
/// VM each, with nothing capping the sum, meant any two boxes could exhaust it between them. What
/// bounds the fleet is the ceiling on their shared parent; this bounds one box against the others.
///
/// `pids.max` is the fork-bomb guard; a runaway spawn loop in one box would otherwise exhaust the
/// VM's pid space and no box could start a process.
///
/// **A configured size that does not parse is never passed through** (SKEIN-1942). Handed to the
/// launcher as written, its write to `memory.max` failed quietly and the box still joined its
/// cgroup, so it was recorded `capped max=<that text>`: a box with no cap, read as capped. Such a
/// half gets skein's own share instead, as if the setting were empty, and [`box_memory_problem`]
/// says why: the settings refuse to save one, a start says so, and "apply now" applies nothing.
///
/// **`high` is never above `max`**, where it would never act and the box would be killed without
/// being slowed first: with the cap alone set it keeps the same distance below it as skein's own
/// shares have, and a throttle set above the cap acts at the cap.
///
/// **One that does parse is written as whole `M`, never as it was typed** (SKEIN-2090): `26gi` and
/// `26 g` are sizes here, and the kernel answers either with "Invalid argument".
pub fn box_limits() -> String {
    let config = load_config();
    let share = memory_plan().map(|plan| plan.boxes);
    let set = |value: &str| parse_mib(value).filter(|mib| *mib > 0);
    let of_share = |percent: u64| share.map(|boxes| (boxes * percent / 100).max(512));
    let cap = set(&config.box_memory_max);
    let max = cap.or(of_share(70));
    let high = set(&config.box_memory_high)
        .or_else(|| Some(of_share(55)?.min(cap.map_or(u64::MAX, |cap| cap * 55 / 70))))
        .map(|high| high.min(max.unwrap_or(u64::MAX)));
    let mut parts = Vec::new();
    if let Some(max) = max {
        parts.push(format!("max={max}M"));
    }
    if let Some(high) = high {
        parts.push(format!("high={high}M"));
    }
    parts.push("pids=8192".to_string());
    parts.join(",")
}

/// Whether the per-box throttle `high` is above the cap `max`, both of them sizes that were set.
pub fn throttle_is_above(max: &str, high: &str) -> bool {
    matches!((parse_mib(max), parse_mib(high)), (Some(max), Some(high)) if max > 0 && high > max)
}

/// Is `value` a size skein can read and the kernel can be handed: a whole number with `g`, `m` or
/// `k`, or bytes, above zero ([`parse_mib`]).
fn size_is_readable(value: &str) -> bool {
    parse_mib(value).is_some_and(|mib| mib > 0)
}

/// Why the per-box memory settings cannot be used as they are, in a sentence, or `None` when each
/// is empty or a size (SKEIN-1942). [`box_limits`] never passes such a value through.
pub fn box_memory_problem(max: &str, high: &str) -> Option<String> {
    [("Per-box memory cap", max), ("Per-box throttle", high)]
        .into_iter()
        .map(|(label, value)| (label, value.trim()))
        .find(|(_, value)| !value.is_empty() && !size_is_readable(value))
        .map(|(label, value)| {
            format!(
                "{label}: {value:?} is not a size. Write a whole number with g or m, like 18g, or \
                 leave it empty for skein's own share."
            )
        })
}

/// Why `value` cannot be saved as the fleet-wide size setting `key`, in a sentence, or `None` when
/// it can: the sandbox's memory, cores and disk, and the per-box disk share, which may also be `none`.
/// Empty is no size stated, and is fine for each; a key that is no such setting is not judged here.
pub fn fleet_size_problem(key: &str, value: &str) -> Option<String> {
    if key == "fleet_cpus" {
        let value = value.trim();
        let fine = value.is_empty() || value.parse::<u32>().is_ok_and(|n| n > 0);
        return (!fine).then(|| {
            format!(
                "CPUs: {value:?} is not a number of cores. Write a whole number, like 8, or leave \
                 it empty for every core of the host."
            )
        });
    }
    let (label, or) = match key {
        "fleet_memory" => ("Memory", "."),
        "fleet_disk" => ("Disk", "."),
        "box_disk_max" => ("Per-box disk share", ", or none for no limit."),
        _ => return None,
    };
    let value = value.trim();
    let fine = value.is_empty()
        || size_is_readable(value)
        || (key == "box_disk_max" && says_no_limit(value));
    (!fine).then(|| {
        format!("{label}: {value:?} is not a size. Write a whole number with g or m, like 20g{or}")
    })
}

/// The words for "no limit" where a disk size is asked for.
pub(super) fn says_no_limit(value: &str) -> bool {
    ["none", "unlimited"].contains(&value.trim().to_lowercase().as_str())
}

/// The fleet-wide per-box disk share in MiB, `None` for no limit: what every box without one of its
/// own gets. A stored value that is not a size is no limit nobody chose, so skein's own default
/// stands in for it, and [`default_box_disk_problem`] says so.
pub fn default_box_disk_mib() -> Option<u64> {
    let set = load_config().box_disk_max;
    if fleet_size_problem("box_disk_max", &set).is_some() {
        return parse_mib(&crate::state::settings::default_box_disk_max());
    }
    parse_mib(&set)
}

/// What is wrong with the stored fleet-wide per-box disk share, and what is used instead.
pub fn default_box_disk_problem() -> Option<String> {
    let why = fleet_size_problem("box_disk_max", &load_config().box_disk_max)?;
    Some(format!(
        "{why} skein uses {} until it is fixed, in Settings.",
        crate::state::settings::default_box_disk_max()
    ))
}

/// [`box_memory_problem`] of the settings as they are now.
pub fn box_limits_problem() -> Option<String> {
    let c = load_config();
    box_memory_problem(&c.box_memory_max, &c.box_memory_high)
}

/// The ceilings on the two cgroups that hold everything a box can cause, as the `<cgroup>=max/high`
/// spec `box-session.sh` applies. Empty when no fleet total is configured to divide.
///
/// `skein` is the parent of every box's cgroup, so it is the only place the boxes' *sum* can be
/// bounded — a per-box ceiling never could be. It is the one ceiling here, and it is a number.
///
/// `docker` is named too, but only to be handed `max/max` — an explicit *absence* of a ceiling.
/// Earlier versions capped it, on the reasoning that a box's `docker build` runs there and no
/// per-box limit reaches it. That reasoning was right about the hole and wrong about the patch,
/// because of what else lives in that cgroup: the sandbox's own container is a child of it, so
/// `/sys/fs/cgroup/docker` holds init, `socat`, dockerd and containerd — the machinery that answers
/// `sbx exec`. Adding the plumbing share to its ceiling was an attempt to leave that machinery
/// room, and it does not work, because the failure is not about the size of the number.
///
/// Measured on this fleet while it was wedged, with `memory.high` at 7.57 GiB and the cgroup at
/// 7.73 GiB of *anonymous* memory behind 73 MiB of page cache: `pgscan` 43,232 MiB against
/// `pgsteal` 45 MiB. The kernel scanned 43 GB to recover 45 MB — 1,695 throttle events a second,
/// ten of eleven cores, indefinitely. `memory.high` throttles by stalling the allocator until
/// reclaim catches up, which is humane when the overshoot is brief and there is cache to give back.
/// A linker holding 3.4 GB for ten minutes with no swap satisfies neither: there is nothing to
/// reclaim, so the stall never ends. And because init and `socat` share the cgroup, the stall lands
/// on the sandbox's own service path — new `sbx exec` calls hang while established streams, already
/// faulted in, keep flowing. The VM had 16 GB free throughout.
///
/// `memory.max` is no better placed. It kills rather than stalls, and the OOM it would trigger
/// picks its victim from a cgroup containing pid 1 — trading a stuck build for a dead sandbox.
///
/// So the containers are moved instead of the ceiling. [`install_docker_config`] points dockerd at
/// [`CONTAINER_CGROUP`] — `skein/containers`, a child of the boxes' own parent — and what stays
/// behind in `/docker` is the sandbox itself, which nothing caps and nothing should.
///
/// **A ceiling on `skein/containers` is not the reservation this argues against**, and the
/// difference is worth being exact about because the two look alike written down. A reservation is
/// memory *withheld from the boxes* so that Docker can have it — it idles real memory every hour no
/// container runs, which is why a third set aside for Docker was removed. A ceiling withholds
/// nothing: when no container is running the boxes have the whole share, and when one is running it
/// bounds what that one can take. What it buys is where an overshoot lands. Under one shared
/// ceiling a runaway container stalls every box — measured, `high 5551` on this fleet — and at the
/// hard limit the kill is chosen by badness across the whole workload, as readily a box's agent as
/// the container that caused it. Under its own, the container throttles itself and dies in its own
/// cgroup.
///
/// That is what makes `skein` the one ceiling *and* a real one. It is sized to the whole workload,
/// and once dockerd has been pointed inside it, the whole workload is what it actually holds:
/// boxes and containers under one limit, taken first-come, with an overshoot killed in whichever
/// of them caused it and never in the sandbox's own processes. [`MemoryPlan`] keeps no third back
/// for Docker, because a reservation is the opposite of a shared pool — it was memory withheld
/// from the boxes on behalf of a cgroup nothing was written on, buying no protection and idling
/// real memory every hour no container ran.
///
/// Until a fleet has cycled, its containers are still in `/docker` and outside this ceiling: the
/// setting only decides where the *next* dockerd puts them, and restarting dockerd to hurry it
/// would stop every running container. Uncapped for one more boot is the cheaper wrong.
///
/// Applied on every box start rather than once, because dockerd recreates `/sys/fs/cgroup/docker`
/// from scratch when the sandbox cycles, taking any limit written on it with it. That is also why
/// `max/max` is written rather than simply omitted: a fleet an older skein already capped keeps
/// that cap until something writes over it.
pub fn fleet_limits() -> String {
    let Some(plan) = memory_plan() else {
        return String::new();
    };
    // `high` below `max` for the same reason it is per box: past it the kernel reclaims and
    // throttles, so a fleet that briefly overshoots gets slower instead of losing a box.
    let ceiling = |mib: u64| format!("{mib}M/{}M", (mib * 9 / 10).max(512));
    // `total` is what these are a share OF, and it travels with them because only the sandbox can
    // check it. sbx fixes a sandbox's memory when it is created, so editing Fleet memory without
    // rebuilding leaves this describing a VM that does not exist — and a ceiling worked out for a
    // machine twice the real size is not a ceiling. The launcher scales by what it actually finds.
    // `skein/containers` is bounded as one more box-sized claimant, at the same fractions a box
    // gets. **This is a ceiling, not the reservation the plan argues against** — see [`MemoryPlan`]:
    // a reservation withholds memory from the boxes whether or not a container is running, while a
    // ceiling withholds nothing when containers are idle and bounds them when they are not. The
    // measurement that made the case: `skein`'s `memory.events` on the live fleet read `high 5551`,
    // which is one container's overshoot stalling every box, five and a half thousand times.
    //
    // The name carries the slash because the cgroup is nested; the launcher builds the path from it
    // and splits the *value* on `/`, so the two never meet.
    let containers = memory_plan()
        .map(|p| ceiling(p.boxes * 70 / 100))
        .unwrap_or_else(|| "max/max".into());
    format!(
        "total={}M,skein={},skein/containers={containers},docker=max/max",
        plan.boxes + plan.plumbing + plan.reserve,
        ceiling(plan.boxes),
    )
}

/// The cgroups worth reading back from the kernel, and what each one being uncapped MEANS.
///
/// Read back rather than reported from config, because a ceiling skein computed and failed to write
/// looks identical from the host until the sandbox stops answering.
///
/// The list carries `capped_is_the_goal` because it is not the same answer for all three, and
/// assuming it was is how `skein doctor` came to print a red ✗ for something [`fleet_limits`] writes
/// on purpose: `docker=max/max`, uncapped deliberately and for forty lines of measured reasons. That
/// ✗ was the only one in the fleet section and the only one anywhere with no fix under it — because
/// there is no fix, because nothing is wrong. A warning that fires on the ordinary case is one
/// nobody reads, and this one said the fleet was unsafe to depend on.
pub const CEILINGS: &[(&str, &str, bool)] = &[
    ("skein", "all boxes together", true),
    (
        "skein/containers",
        "the containers boxes start, inside the ceiling above",
        true,
    ),
    ("docker", "the sandbox's own init, socat and dockerd", false),
];

/// What one cgroup's `memory.max` means, in the words somebody reading `doctor` needs.
///
/// A function rather than a `match` inside the printer so it can be driven by a test: the wrong
/// version of this shipped and was read by a person deciding whether to trust their fleet.
pub enum Ceiling {
    /// As it should be. The string says what it is bounded to, or why being unbounded is right.
    Good(String),
    /// Wrong, and worth a red mark.
    Bad(String),
    /// Neither — there is no such cgroup to have an opinion about.
    Absent(String),
}

pub fn ceiling_reading(what: &str, capped_is_the_goal: bool, live: &str) -> Ceiling {
    match live.trim() {
        "" => Ceiling::Absent(format!("no such cgroup ({what})")),
        // `fleet_limits` writes this ceiling at every box start, and dockerd's cycling of the
        // sandbox is what clears it — so the step is a start, unless the sandbox will not let skein
        // make cgroups at all, which `skein doctor` says on its `ceilings` line (SKEIN-752).
        "max" if capped_is_the_goal => Ceiling::Bad(format!(
            "UNBOUNDED — {what} can reach the VM's memory, and with no swap that ends the sandbox \
             rather than the build. Starting any box writes this ceiling, unless the `ceilings` \
             line above says there is no cgroup delegation"
        )),
        // The designed state. Named as such rather than merely tolerated, because "uncapped" on its
        // own is the word somebody is scanning for when they are looking for what is wrong.
        "max" => Ceiling::Good(format!("uncapped by design ({what})")),
        bytes if !capped_is_the_goal => Ceiling::Bad(format!(
            "capped at {} — {what} must not be, and an OOM here picks its victim from a cgroup \
             holding pid 1. An older skein wrote this; starting any box rewrites it",
            gib(bytes)
        )),
        bytes => Ceiling::Good(format!("capped at {} ({what})", gib(bytes))),
    }
}

/// `memory.max`'s bytes as a person reads them, or the raw string when it is not a number.
fn gib(bytes: &str) -> String {
    bytes
        .parse::<u64>()
        .map(|b| format!("{:.1}G", b as f64 / 1024.0 / 1024.0 / 1024.0))
        .unwrap_or_else(|_| bytes.to_string())
}

/// How hard the fleet is being squeezed, as a rate rather than a total.
///
/// **A counter is not a number a person can act on.** Everything the kernel keeps here is monotonic
/// since boot: `memory.events`' `high` on this fleet read 5,551 one hour and 98,305 the next, and
/// shown raw it says the same enormous thing for ever while telling nobody whether it is happening
/// *now*. So two readings are kept and what is reported is the difference over the time between
/// them.
///
/// **The baseline is in memory, and lost on restart.** A file would survive it, and would then have
/// to distinguish a counter that went backwards because the sandbox rebooted from one that went
/// backwards because the file is stale — for a number that re-establishes itself within a minute of
/// asking twice. The cost is stated rather than paid: after a skein restart the first answer has no
/// rate, and says so.
///
/// It costs no subprocess: [`pressure`] reads `/sys/fs/cgroup` and `/proc/vmstat`, which are files,
/// in this process. It is off the board's tick all the same — `skein doctor` asks for it, and
/// `tests/board_cost.rs` measures the forks a tick makes.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Pressure {
    /// Times the whole workload was throttled at its ceiling, per minute, since the last reading.
    pub throttled_per_min: f64,
    /// The same for containers alone — which is a runaway container rather than a busy fleet.
    pub containers_throttled_per_min: f64,
    /// Anything the kernel killed for memory, anywhere in the VM, in the last hour that skein saw
    /// ([`KILL_SAID_FOR`]). Not a rate: one is already too many, and the number is what says how bad
    /// it got.
    pub killed: u64,
    /// How many times the watchdog has had to restart the Docker daemon.
    pub docker_restarts: u64,
    /// `false` on the first answer after a restart, when there is nothing to have changed since.
    pub rated: bool,
}

/// The previous reading, so a rate can be worked out from the next one.
static LAST_PRESSURE: std::sync::Mutex<Option<(std::time::Instant, serde_json::Value)>> =
    std::sync::Mutex::new(None);

/// How long a kill is said for: as long as the note a box is given of its own
/// (`resource_signal::OOM_NOTE_FOR`). Readings are seconds apart, so said until the next one it would
/// come and go unread.
const KILL_SAID_FOR: Duration = Duration::from_secs(60 * 60);

/// The kills each reading found, and when.
static KILLS: std::sync::Mutex<Vec<(std::time::Instant, u64)>> = std::sync::Mutex::new(Vec::new());

/// Keep `killed`, found at `now`, and count what was found within [`KILL_SAID_FOR`] of it.
fn killed_lately(
    kills: &mut Vec<(std::time::Instant, u64)>,
    now: std::time::Instant,
    killed: u64,
) -> u64 {
    if killed > 0 {
        kills.push((now, killed));
    }
    kills.retain(|(at, _)| now.duration_since(*at) < KILL_SAID_FOR);
    kills.iter().map(|(_, n)| n).sum()
}

/// How hard the fleet is being squeezed.
///
/// **Always an answer now, which is why there is no `Option`.** It used to be one HTTP call to the
/// in-sandbox agent, and `None` meant "no agent answered". The counters are files under
/// `/sys/fs/cgroup` and `/proc`, skein is in the sandbox that owns them, and
/// [`crate::dockerd::counters`] reads them directly (SKEIN-521) — so "could not be asked" has
/// stopped being a state. A cgroup that is not there contributes nothing rather than failing the
/// reading, which is the same tolerance the agent had.
pub fn pressure() -> Pressure {
    let now = crate::dockerd::reading(
        &crate::util::cgroup_root(),
        &fleet_cgroup_rel(),
        &containers_cgroup_rel(),
    );
    let mut held = LAST_PRESSURE.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = rate_between(
        held.as_ref()
            .map(|(when, before)| (when.elapsed(), before.clone())),
        &now,
    );
    let at = std::time::Instant::now();
    *held = Some((at, now));
    let mut kills = KILLS.lock().unwrap_or_else(|e| e.into_inner());
    out.killed = killed_lately(&mut kills, at, out.killed);
    out
}

/// How much a since-boot counter moved between two readings.
///
/// **A counter that went backwards is a sandbox that rebooted**, not a negative rate — and what it
/// reads now is, exactly, everything that has happened since skein last looked. Subtracting anyway
/// would report zero for a fleet that had just been killed and restarted, which is the one moment
/// the number matters most.
fn grew_by(then: u64, read: u64) -> u64 {
    match read < then {
        true => read,
        false => read - then,
    }
}

/// The arithmetic, with the clock and the agent taken out of it.
///
/// Its own function because the two cases that are not arithmetic — a first reading, and a counter
/// that went backwards — cannot be reached from a test that has to arrange a real sandbox reboot.
fn rate_between(
    before: Option<(Duration, serde_json::Value)>,
    now: &serde_json::Value,
) -> Pressure {
    let restarts = now["docker"]["restarts"].as_u64().unwrap_or(0);
    match before {
        None => Pressure {
            docker_restarts: restarts,
            ..Default::default()
        },
        Some((elapsed, before)) => {
            let minutes = (elapsed.as_secs_f64() / 60.0).max(1.0 / 60.0);
            let since = |what: &str, field: &str| -> u64 {
                let then = before["pressure"][what][field].as_u64().unwrap_or(0);
                let read = now["pressure"][what][field].as_u64().unwrap_or(0);
                grew_by(then, read)
            };
            Pressure {
                throttled_per_min: since("skein", "high") as f64 / minutes,
                containers_throttled_per_min: since("skein/containers", "high") as f64 / minutes,
                // **One counter, not four added together** (FLEET-9). `memory.events` in cgroup v2
                // is hierarchical — every field counts the subtree — so a container's OOM lands in
                // `skein/containers`, again in `skein`, and again in the VM-wide `/proc/vmstat`
                // that the agent also reads. Summing them reported one kill as three, and the
                // number is what the board shows a person deciding whether to raise a ceiling.
                //
                // `vmstat_oom_kill` is the one that needs no assumption about which cgroup a
                // process was in when the kernel took it: it is "anything the kernel killed in
                // this VM", which is exactly what `killed` claims to be. The per-cgroup split is
                // recoverable from the agent's own payload when somebody wants it — reading
                // `memory.events.local` there is the other half of this fix and is the agent's.
                killed: grew_by(
                    before["pressure"]["vmstat_oom_kill"].as_u64().unwrap_or(0),
                    now["pressure"]["vmstat_oom_kill"].as_u64().unwrap_or(0),
                ),
                docker_restarts: restarts,
                rated: true,
            }
        }
    }
}

/// What the sandbox's own plumbing is **guaranteed**, as the `key=value,…` spec the launcher applies
/// to `memory.min`.
///
/// **Uncapped and unprotected are different things, and only the first was a decision.** `/docker`
/// is deliberately without a ceiling — see [`MemoryPlan`], "what stays behind in `/docker` is the
/// sandbox itself, which nothing caps and nothing should". Nothing followed from that about
/// *protection*, so the kernel reclaims dockerd's working set like anywhere else, and when the VM
/// runs short — the boxes' ceiling plus an uncapped `/docker` is about the whole of a sandbox with
/// no swap — the global killer picks by badness, where a daemon holding many containers scores well.
///
/// `memory.min` is a hard guarantee: memory under it is never reclaimed, and a process in that
/// cgroup is not what the kernel reaches for first. **Half the plumbing share**, and the halving is
/// the point: `memory.min` is taken from everybody else, so a promise larger than the budget it
/// comes from turns this fix into the next problem. Measured on a live fleet, dockerd and containerd
/// hold 319 MiB of *anonymous* memory against a 512 MiB plumbing share — the rest is page cache and
/// slab, which is exactly what should still be reclaimable.
///
/// Its own variable rather than a third field on `docker=max/max`: that spec is `max/high`, split on
/// one `/`, and a launcher older than this skein reads whatever it is given. A ceiling it cannot
/// parse it skips loudly; a *grammar* it cannot parse it would misread as a ceiling. A new name is
/// invisible to an old launcher, which is the failure mode worth having.
pub fn fleet_guarantees() -> String {
    let Some(plan) = memory_plan() else {
        return String::new();
    };
    let mut pairs = Vec::new();
    // Nothing at all rather than a token guarantee: below this the promise is not worth the
    // arithmetic, and `memory.min` on a cgroup that cannot hold its own working set inside it is a
    // number that reads as protection and is not one.
    let min = plan.plumbing / 2;
    if min >= 128 {
        pairs.push(format!("docker={min}M"));
    }
    // The boxes' floors, as ONE budget the launcher divides between the box cgroups it finds.
    // Under `boxes`, which names no cgroup: a launcher older than this looks for
    // `/sys/fs/cgroup/boxes`, finds no directory and skips the pair without a word, which is the
    // failure mode the separate variable was chosen for.
    let floors = box_floor_budget();
    if floors > 0 {
        pairs.push(format!("boxes={floors}M"));
    }
    pairs.join(",")
}

/// How much memory every box's floor adds up to, in MiB, before the launcher divides it between
/// the boxes it finds. Zero when there is no plan, or no room for a floor.
///
/// **What a floor is for.** When one box bursts, the kernel reclaims from whatever sits under the
/// ceiling that box hit. If that is its own `memory.max`, it reclaims only from itself. If it is
/// the shared ceiling on `skein`, it reclaims from every box, and the quiet one somebody is
/// working in loses its working set to another box's build. `memory.min` on each box's cgroup is
/// what that box keeps through it. Reclaim that starts at `skein` measures each child against the
/// child's own `memory.min`, so `skein` needs no floor of its own for this, and has none: see
/// `a_guarantee_is_written_to_memory_min_and_scaled_like_a_ceiling`.
///
/// **Why the budget is the gap between two ceilings.** The shared ceiling throttles at `high`, 90%
/// of the boxes' share ([`fleet_limits`]). One box may use up to its own `max`, 70% of it by
/// default ([`box_limits`]). A box at its own `max` plus every floor still fits under the shared
/// `high` when the floors add up to no more than the difference:
///
/// ```text
///   floors ≤ skein high − one box's max = 90% − 70% = 20% of the boxes' share
/// ```
///
/// So the box that is bursting reaches its own ceiling, and reclaims from itself, before the
/// fleet's line is crossed. A bigger budget would do worse than nothing: with everything under
/// `skein` protected, a burst has nothing left to reclaim and meets the hard limit, where the
/// kernel picks a victim from the whole workload. The owner's answer was to throttle and never
/// kill (box-plugin.md, answer 3), and this floor kills nothing.
///
/// An explicit `box_memory_max` is taken as it is. If it reaches the shared `high` there is no gap,
/// and no floor. One that does not parse is skein's own share here, as it is in [`box_limits`].
pub fn box_floor_budget() -> u64 {
    let Some(plan) = memory_plan() else {
        return 0;
    };
    // Both ceilings from the arithmetic that writes them: `fleet_limits`' `ceiling` and
    // `box_limits`' `pick`.
    let skein_high = (plan.boxes * 9 / 10).max(512);
    let one_box_max = match load_config().box_memory_max.trim() {
        "" => (plan.boxes * 70 / 100).max(512),
        explicit => match parse_mib(explicit).filter(|mib| *mib > 0) {
            Some(mib) => mib,
            // Not passed to the launcher either: the box gets the share (`box_limits`).
            None => (plan.boxes * 70 / 100).max(512),
        },
    };
    skein_high.saturating_sub(one_box_max)
}

/// What the launcher said about `name`'s ceiling at its last start: `capped <limits>`, or
/// `uncapped <reason>`, or empty when it said nothing that can be read.
///
/// The spec decides the ceiling ([`BoxSpec::limits`]); whether the launcher's write took is the
/// one half skein cannot know before the start, so it is a result the launcher leaves in
/// `limits.state` (SKEIN-1518, slice 5). It used to be printed as a `SKEIN_LIMITS` line too, and
/// parsed back out of the start's output; the file is the one answer now.
///
/// In the box's **host state directory**, not its root, so a box cannot rewrite it to read as
/// capped; [`launcher_left`] says why and how it is read.
///
/// Empty, never `capped`, when the file is missing: an unknown ceiling is not a reassuring one.
pub fn ceiling_said(name: &Name) -> String {
    launcher_left(&crate::state::boxes::limits_state(
        &skein_home(),
        name.as_str(),
    ))
}

/// Why a box has no memory ceiling, or `None` when it has one or nothing said.
///
/// Read from the file `box-session.sh` leaves behind ([`ceiling_said`]) rather than from its
/// stderr: skein keeps a command's stdout and discards stderr on success, so a warning about a box
/// that started *fine* would be dropped exactly when nothing looked wrong.
pub fn uncapped_reason(name: &Name) -> Option<String> {
    let state = ceiling_said(name);
    let mut parts = state.split_whitespace();
    match parts.next()? {
        "uncapped" => Some(parts.next().unwrap_or("reason not recorded").to_string()),
        _ => None,
    }
}

/// The command that has the fleet's skein write the shared ceilings and stop (`skein box-cgroup
/// --ceilings`, `fleet::boxcgroup`), in the sandbox, for a server start ([`heal_fleet`]) and the
/// cockpit's "apply now" ([`apply_box_limits`]) alike.
///
/// It names the cgroup tree (`SKEIN_CGROUP_ROOT`, from [`crate::util::cgroup_root`]) because the
/// verb has no default and writes nothing without one (SKEIN-1842): a test's skein hands it the
/// test's own tree, never the machine's.
pub(super) fn ceilings_command() -> String {
    format!(
        "SKEIN_FLEET_LIMITS={} SKEIN_FLEET_GUARANTEES={} SKEIN_CGROUP_ROOT={} SKEIN_BOXES_CGROUP={} {} {} --ceilings",
        sh_quote(&fleet_limits()),
        sh_quote(&fleet_guarantees()),
        sh_quote(&crate::util::cgroup_root()),
        sh_quote(&boxes_cgroup_rel()),
        sh_quote(&super::boxstart::box_start_bin()),
        super::boxcgroup::VERB,
    )
}

/// Apply the current per-box ceilings to every box that is already running.
///
/// Unlike the fleet's own memory, a cgroup limit is **live**: writing `memory.max` changes the cap
/// on a running box immediately, with no restart and nothing to save or restore. So a tighter or
/// looser per-box ceiling is a setting you can simply change, and it would be wrong to make the user
/// rebuild the fleet for it — that is the expensive path, and this is not.
///
/// Returns the boxes whose limits could not be written, a box whose placement record could not be
/// read among them. Best-effort per box on purpose: one box missing its cgroup (started before
/// delegation existed, say) must not stop the others being corrected. `Err` when the boxes could not
/// be listed at all, since then none was.
pub fn apply_box_limits() -> Result<Vec<String>, String> {
    // A setting that does not parse applies nothing (SKEIN-1942): "apply now" is the person
    // asking for what they set, and what they set cannot be written.
    if let Some(why) = box_limits_problem() {
        return Err(format!("{why} Nothing was applied."));
    }
    let sandbox = fleet_sandbox();
    let limits = box_limits();
    let fleet = sandbox_itself(&sandbox);
    let mut failed = Vec::new();
    // **A census that failed is reported, not read as a fleet with nothing to adjust** (SKEIN-360):
    // an `Ok` with no failures would say every box had been corrected. Asked first, so a listing
    // that failed stops the run before anything is written. A record that could not be read is one
    // box whose ceilings were not written, named with why, so the person can fix the record and
    // press again.
    let placed = placed_boxes(&sandbox).map_err(|why| {
        format!(
            "skein could not list the boxes in {sandbox} ({why}), so nothing was adjusted — \
             not the shared ceilings and not any box's. Make that directory readable by skein, then apply the limits again."
        )
    })?;
    // The shared ceilings first, and reported under a name no box answers to. They are what keeps
    // the sandbox itself alive (see `fleet_limits`), so a run that fixed every box and silently
    // left these unwritten would have skipped the important half.
    //
    // Written by the fleet's skein in the sandbox rather than from here, because the half that
    // matters can only be done inside: these numbers are a share of the *configured* fleet size,
    // and the sandbox is the only thing that knows what it really got. The launcher is reinstalled
    // first, as before, so a box restarted after this starts from the current one.
    install_launcher(&sandbox)?;
    if fleet
        .exec(&ceilings_command(), Duration::from_secs(30))
        .is_err()
    {
        failed.push("the fleet's shared ceilings".to_string());
    }
    for unreadable in &placed.unreadable {
        failed.push(format!(
            "{} (its placement record could not be read: {})",
            unreadable.name, unreadable.why
        ));
    }
    for (name, _) in placed.boxes {
        let mut writes = Vec::new();
        let mut wanted = Vec::new();
        for kv in limits.split(',') {
            let Some((file, value)) = kv
                .split_once('=')
                .and_then(|(key, value)| Some((super::boxcgroup::limit_file(key)?, value)))
            else {
                continue;
            };
            wanted.push((file, value));
            // Both halves quoted. `value` always was; `name` was not, and this is the one place in
            // the crate where an unquoted box name reached a `sudo` pipeline — so it was the most
            // expensive of the nine sites `valid_name`'s allow-list now covers. Quoted here as well,
            // because the guard and the escaping must be able to fail independently.
            //
            // Directly first: a box under agent's user manager (SKEIN-2020) is agent's to write, and
            // the image's sudoers admits `tee` only for root's `/sys/fs/cgroup/skein`.
            //
            // And read back, each on a line of its own after the file's name: what the kernel then
            // holds is the answer, and not what any of the commands exited with.
            let (value, path) = (
                sh_quote(value),
                sh_quote(&format!("{}/{file}", box_cgroup(&name))),
            );
            writes.push(format!(
                "{{ printf '%s\\n' {value} > {path}; }} 2>/dev/null \
                 || printf '%s\\n' {value} | sudo tee {path} >/dev/null 2>&1; \
                 echo \"{file} $(cat {path} 2>/dev/null)\"",
            ));
        }
        // `test -d` first, so a box with no cgroup is reported rather than counted as adjusted.
        let script = format!(
            "test -d {} || exit 1; {}",
            sh_quote(&box_cgroup(&name)),
            writes.join("; ")
        );
        let Ok(said) = fleet.exec(&script, Duration::from_secs(30)) else {
            failed.push(name.to_string());
            continue;
        };
        let missing: Vec<&str> = wanted
            .iter()
            .filter(|(file, value)| {
                !said.lines().any(|l| {
                    l.strip_prefix(file)
                        .is_some_and(|got| super::boxcgroup::holds(value, got))
                })
            })
            .map(|(file, _)| *file)
            .collect();
        if !missing.is_empty() {
            failed.push(format!(
                "{name} ({} was not written)",
                missing.join(" and ")
            ));
        }
    }
    Ok(failed)
}

/// The cgroup one box's processes live in.
///
/// `box-session.sh` puts the *session shell* in it before exec'ing bwrap, so the tmux server, the
/// agent, and every compiler they fork start there and stay there — a process's children begin in
/// its cgroup and cannot leave by forking.
///
/// Under [`crate::util::cgroup_root`], which a test must pin (SKEIN-1840): every script that kills,
/// caps or measures a box by its cgroup gets the path from here.
pub fn box_cgroup(name: &str) -> String {
    format!("{}{}", crate::util::cgroup_root(), box_cgroup_rel(name))
}

/// [`box_cgroup`] below the mount, as `/proc/<pid>/cgroup` names it (`0::/skein/<box>`, or the
/// box's cgroup under agent's user manager, `fleet::boxes_tree`). Reading that line is parsing
/// text, not reaching a tree, so it needs no root and asks the guard nothing.
pub fn box_cgroup_rel(name: &str) -> String {
    format!("/{}/{name}", boxes_cgroup_rel())
}

/// Shell that ends every process in a box, reparented or not.
///
/// **`tmux kill-server` is not "stop the box".** It reaches the processes in the server's panes and
/// nothing else, so anything that double-forked away — an agent restarted under `setsid`, a daemon a
/// build left behind — survives a stop and goes on holding the box's memory and its cgroup. Seen on
/// a live fleet: a box the operator had closed still had `claude --name <box> --continue` running,
/// **with PPID 1**, which is the whole diagnosis. It had been reparented out of the tree the kill
/// walked.
///
/// Cgroup membership is exactly the property `kill-server` lacks, which is why the handle was
/// already there: `cgroup.kill` (v2) SIGKILLs every member, and membership is not something a
/// process can shed. It is write-only and root-owned, which is fine here — this runs in the sandbox,
/// where `sudo` works, the same place and for the same reason the ceiling is applied.
///
/// **Best-effort, and quiet about it.** A box that never got a cgroup — delegation missing, which
/// the launcher records as `uncapped no-cgroup-delegation` — must still stop exactly as it did
/// before, and the `kill-server` before this is that path. Failing loudly here would turn a box that
/// stops into a box that reports an error while stopping.
pub fn box_cgroup_kill(name: &str) -> String {
    // Directly first: a box under agent's user manager (`fleet::boxes_tree`) is agent's to end.
    let kill = sh_quote(&format!("{}/cgroup.kill", box_cgroup(name)));
    format!(
        "sh -c 'echo 1 > \"$1\"' _ {kill} 2>/dev/null || sudo sh -c 'echo 1 > \"$1\"' _ {kill} 2>/dev/null || true"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// **Applying the limits with `places` unlistable is an error, not "every box corrected"**
    /// (SKEIN-360). The listing used to flatten to no boxes, so the answer was `Ok` with nothing
    /// failed: a report that every box had its ceilings when none was asked. `places` as a plain
    /// file fails the listing for root and anyone else. The seam stands in for every crossing, so a
    /// regression here reaches no real cgroup.
    ///
    /// What would make it fail: reading a failed census as no boxes (`Ok` with the shared ceilings
    /// alone).
    #[test]
    fn applying_the_limits_with_places_unlistable_says_so_and_writes_nothing() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &fleet);
        std::fs::write(crate::state::places::dir(&home), b"not a directory").unwrap();
        let _seam = crate::place::seam::expecting(&[]);
        let why = apply_box_limits().expect_err("an unlistable places was read as no boxes");
        assert!(
            why.contains("could not list the boxes") && why.contains("nothing was adjusted"),
            "the error does not say the boxes could not be listed and nothing was written: {why}"
        );
    }

    /// **A limit is applied to a running box only when it reads back**, and the box is named with the
    /// one that does not. The box here has a `memory.max` nobody can write, and a `sudo` that
    /// refuses; the two limits after it are written, and one that could not be must not be hidden
    /// by them.
    ///
    /// What would make it fail: the box's script answering for the last write alone (nothing is
    /// reported), or the limits read as text, when a box whose every write took is named too.
    #[test]
    fn a_running_boxs_limit_that_does_not_read_back_is_said_with_its_name() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid cannot fail and touches no memory.
        assert_ne!(unsafe { libc::geteuid() }, 0, "root can write anything");
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", home.join("cgroup"));
        save_config(&Config {
            fleet_memory: "26g".into(),
            box_memory_max: "4g".into(),
            ..Config::default()
        })
        .unwrap();
        for name in ["web-main", "api-main"] {
            placed(name);
            std::fs::create_dir_all(box_cgroup(name)).unwrap();
        }
        let stuck = std::path::PathBuf::from(box_cgroup("web-main")).join("memory.max");
        std::fs::write(&stuck, "max\n").unwrap();
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o444)).unwrap();
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_executable(bin.join("sudo"), "#!/bin/sh\ncat >/dev/null\nexit 1\n");
        let _seam = crate::place::seam::install(Box::new(move |argv: &[String]| {
            // The boxes' own writes alone: the rest is the launcher's install and the shared
            // ceilings, which this is not about.
            let script = argv.last().filter(|s| s.contains("pids.max"));
            match script {
                Some(script) => Some(vec![
                    "sh".into(),
                    "-c".into(),
                    format!("PATH={}:$PATH\n{script}", sh_quote(&bin.to_string_lossy())),
                ]),
                None => crate::place::seam::nothing(
                    argv,
                    &[crate::testutil::crossings::INSTALL, &[" --ceilings"]],
                ),
            }
        }));
        assert_eq!(
            apply_box_limits(),
            Ok(vec!["web-main (memory.max was not written)".to_string()])
        );
        let pids = std::path::PathBuf::from(box_cgroup("web-main")).join("pids.max");
        assert_eq!(std::fs::read_to_string(pids).unwrap(), "8192\n");
    }

    /// The ceiling exists so ONE runaway box cannot take the fleet down with it. That means max sits
    /// below the fleet total (or it protects nothing) and high sits below max (or the kernel kills
    /// the box instead of throttling it, turning a slow build into a lost turn).
    #[test]
    fn a_boxs_ceiling_protects_the_fleet_and_throttles_before_it_kills() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        save_config(&Config {
            fleet_memory: "26g".into(),
            ..Config::default()
        })
        .unwrap();
        let spec = box_limits();
        let get = |k: &str| -> u64 {
            let raw = spec
                .split(',')
                .find_map(|p| p.strip_prefix(&format!("{k}=")))
                .unwrap_or_else(|| panic!("{k} missing from {spec}"));
            parse_mib(raw).unwrap()
        };
        let (max, high) = (get("max"), get("high"));
        let share = memory_plan().unwrap().boxes;
        assert!(
            max < share,
            "a cap at or above what all the boxes share protects nothing: {spec}"
        );
        assert!(high < max, "high must throttle before max kills: {spec}");
        assert!(
            max > share / 2,
            "a cap this tight makes a normal build fail; the point is one box CAN be big: {spec}"
        );
        assert!(
            spec.contains("pids="),
            "a fork bomb in one box starves every other: {spec}"
        );
        // CPU is deliberately absent — see box_limits.
        assert!(
            !spec.contains("cpu"),
            "capping CPU idles cores while a box waits, which is the waste this design ends: {spec}"
        );

        // An explicit value always wins over the derivation.
        save_config(&Config {
            fleet_memory: "26g".into(),
            box_memory_max: "4g".into(),
            ..Config::default()
        })
        .unwrap();
        // The throttle goes below it: 55/70 of 4096.
        assert_eq!(box_limits(), "max=4096M,high=3218M,pids=8192");
        // A throttle stored above the cap acts at the cap.
        save_config(&Config {
            fleet_memory: "26g".into(),
            box_memory_max: "4g".into(),
            box_memory_high: "8g".into(),
            ..Config::default()
        })
        .unwrap();
        assert_eq!(box_limits(), "max=4096M,high=4096M,pids=8192");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A configured per-box size that does not parse is never handed to the launcher, and
    /// every path that would use it says so** (SKEIN-1942). Passed through, its write to
    /// `memory.max` failed quietly and the box was still recorded `capped max=<the text>`.
    ///
    /// What would make it fail: `box_limits` passing a set value through without reading it
    /// (`lots` reaches the spec); `box_memory_problem` taking any text, or zero, as a size;
    /// `apply_box_limits` applying anyway; `BoxSpec::for_box` starting the box without a word.
    #[test]
    fn a_per_box_size_that_does_not_parse_is_never_passed_through() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/nonexistent/cgroup");
        for good in ["", "18g", " 18G ", "4096m", "26gi"] {
            assert_eq!(box_memory_problem(good, ""), None, "{good:?} was refused");
        }
        for bad in ["lots", "0g", "18 gigs", "18t", "-4g"] {
            let why = box_memory_problem(bad, "").expect(bad);
            assert!(
                why.contains("Per-box memory cap") && why.contains("not a size"),
                "{why}"
            );
            let why = box_memory_problem("", bad).expect(bad);
            assert!(why.contains("Per-box throttle"), "{why}");
        }

        save_config(&Config {
            fleet_memory: "26g".into(),
            box_memory_max: "lots".into(),
            ..Config::default()
        })
        .unwrap();
        let spec = box_limits();
        assert!(!spec.contains("lots"), "passed through: {spec}");
        let derived = format!(
            "max={}M",
            (memory_plan().unwrap().boxes * 70 / 100).max(512)
        );
        assert!(spec.contains(&derived), "not skein's share: {spec}");
        let why = apply_box_limits().expect_err("applied a size that does not parse");
        assert!(why.contains("Nothing was applied"), "{why}");
        let mut told = Vec::new();
        let _ = crate::fleet::BoxSpec::for_box(
            &crate::util::Name::new("web-main").unwrap(),
            &mut |w| told.push(w.to_string()),
        )
        .unwrap();
        assert!(
            told.iter().any(|w| w.contains("\"lots\" is not a size")
                && w.contains("web-main starts with skein's own share")),
            "the start said nothing of the setting it set aside: {told:?}"
        );
    }

    /// **Every size a person can save reaches the kernel as one it takes** (SKEIN-2090).
    ///
    /// The kernel reads digits, at most one of `K`, `M`, `G` in either case, and nothing after it
    /// (its page counters refuse whatever is left over). What would make it
    /// fail: `box_limits` passing a saved spelling on as typed, so `26gi` is refused by the kernel
    /// and the box starts with no limit; or a spelling written as another size than it says.
    #[test]
    fn every_size_that_can_be_saved_is_one_the_kernel_takes() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let kernel = |said: &str| -> Option<u64> {
            let digits = said.trim_end_matches(|c: char| !c.is_ascii_digit());
            let shift = match said[digits.len()..].to_lowercase().as_str() {
                "" => 0,
                "k" => 10,
                "m" => 20,
                "g" => 30,
                _ => return None,
            };
            Some(digits.parse::<u64>().ok()? << shift)
        };
        assert_eq!(kernel("26gi"), None, "the kernel's rule here takes 26gi");
        for (typed, mib) in [
            ("26g", 26 << 10),
            ("26G", 26 << 10),
            (" 26g ", 26 << 10),
            ("26gi", 26 << 10),
            ("26Gi", 26 << 10),
            ("26 g", 26 << 10),
            ("4096m", 4096),
            ("4096Mi", 4096),
            ("2097152k", 2048),
            ("2097152Ki", 2048),
            ("4294967296", 4096),
        ] {
            assert_eq!(box_memory_problem(typed, typed), None, "{typed:?}");
            save_config(&Config {
                fleet_memory: "40g".into(),
                box_memory_max: typed.into(),
                box_memory_high: typed.into(),
                ..Config::default()
            })
            .unwrap();
            let spec = box_limits();
            for key in ["max=", "high="] {
                let written = spec.split(',').find_map(|kv| kv.strip_prefix(key));
                assert_eq!(
                    written.and_then(kernel),
                    Some(mib << 20),
                    "{typed:?} was handed to the kernel as {written:?}"
                );
            }
        }
    }

    /// **Ceilings are shares of the memory the sandbox has, not of the next create's size** (the
    /// owner, 2026-09-27). A sandbox made at 40g, with Settings now saying 26g for the next one,
    /// divides 40g: the 26g sandbox does not exist yet.
    ///
    /// What would make it fail: `memory_plan` dividing `Config::fleet_memory` again, ignoring
    /// the measurement (`the plan divided the setting…`); or the fallback gone, so a sandbox that has
    /// not answered leaves every box uncapped (`nothing measured…`).
    #[test]
    fn ceilings_divide_the_memory_the_sandbox_has_not_the_next_creates_size() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        save_config(&Config {
            fleet_memory: "26g".into(),
            ..Config::default()
        })
        .unwrap();

        super::super::resources::MEASURED_MEMORY.with(|m| m.set(Some(40 * 1024)));
        let plan = memory_plan().expect("a plan");
        assert_eq!(
            plan.boxes + plan.plumbing + plan.reserve,
            40 * 1024,
            "the plan divided the setting (26g) and not the 40g this sandbox has"
        );
        assert!(
            fleet_limits().starts_with(&format!("total={}M,", 40 * 1024)),
            "the launcher is handed the measured total: {}",
            fleet_limits()
        );

        super::super::resources::MEASURED_MEMORY.with(|m| m.set(None));
        let plan = memory_plan().expect("nothing measured, and the setting still sizes the plan");
        assert_eq!(plan.boxes + plan.plumbing + plan.reserve, 26 * 1024);
    }

    /// The invariant a per-box ceiling never expressed and could not: what everything adds up to.
    ///
    /// Boxes were capped at 70% of the VM *each* with nothing capping their sum, and the sandbox's
    /// Docker daemon — where a box's `docker build` actually runs — was capped at nothing at all.
    /// Two busy boxes, or one docker-heavy one, could reach the VM's memory; with no swap that is
    /// the global OOM killer choosing a victim by badness rather than by blame, and what it kills
    /// is as readily the thing that answers the host as the build that caused it. That is the
    /// sandbox "not responding" until someone cycles it.
    #[test]
    fn every_claim_on_the_sandbox_together_leaves_it_room_to_answer() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        for total in ["4g", "8g", "26g", "64g"] {
            save_config(&Config {
                fleet_memory: total.into(),
                ..Config::default()
            })
            .unwrap();
            let total_mib = parse_mib(total).unwrap();
            let plan = memory_plan().unwrap();
            assert_eq!(
                plan.boxes + plan.plumbing + plan.reserve,
                total_mib,
                "the shares must account for the whole VM at {total}"
            );
            // Measured at 574 MiB outside both cgroups on a live 26 GiB fleet. A gigabyte is the
            // floor because what it covers barely scales with the size of the VM.
            assert!(
                plan.reserve >= (1024).min(total_mib / 2),
                "the VM's own services are what stop answering first at {total}"
            );

            // The spec the launcher applies has to name both cgroups, but it caps only one of them.
            let spec = fleet_limits();
            let pair = |cgroup: &str| -> &str {
                spec.split(',')
                    .find_map(|p| p.strip_prefix(&format!("{cgroup}=")))
                    .unwrap_or_else(|| panic!("{cgroup} missing from {spec}"))
            };
            let (boxes_max, boxes_high) = pair("skein").split_once('/').expect("max/high");
            let (boxes_max, boxes_high) = (
                parse_mib(boxes_max).unwrap(),
                parse_mib(boxes_high).unwrap(),
            );
            assert_eq!(boxes_max, plan.boxes);
            assert!(
                boxes_high < boxes_max,
                "throttle before killing, the same way a box does: {spec}"
            );
            // One ceiling over the whole workload — the boxes and the containers they start share a
            // pool now rather than each being handed a slice. What it must still leave untouched is
            // the plumbing and the reserve, because those are what answers the host: the merge is
            // between the two workload shares, never into the sandbox's own.
            assert!(
                boxes_max + plan.plumbing < total_mib,
                "the workload's ceiling has to leave the sandbox its own share: {spec}"
            );
            assert!(
                total_mib - boxes_max >= plan.reserve,
                "the reserve survives the merge, or the VM has nothing to answer with: {spec}"
            );
            // Docker is named in order to be left uncapped, and `max` is the only value that says
            // so — a number here throttles the sandbox's own init and socat, which share that
            // cgroup, and hangs `sbx exec` while established streams keep flowing. Withholding the
            // ceiling has to be written rather than omitted, or a fleet an older skein capped keeps
            // that cap for as long as it lives.
            assert_eq!(
                pair("docker"),
                "max/max",
                "a bounded docker cgroup throttles the machinery that answers sbx: {spec}"
            );
            // And what they are a share OF, so the sandbox can check the share against itself.
            assert!(
                spec.starts_with(&format!("total={total_mib}M,")),
                "without the total, a sandbox smaller than the config says gets ceilings that \
                 cannot bound it: {spec}"
            );
        }
        std::env::remove_var("SKEIN_HOME");
    }

    /// A counter is not a rate, and the difference is what a person can act on.
    ///
    /// Everything the kernel keeps here is monotonic since boot: this fleet's `high` read 5,551 one
    /// hour and 98,305 the next. Shown raw it says the same enormous thing for ever and never says
    /// whether it is happening *now*.
    ///
    /// Two readings and the time between them, with two cases that are not arithmetic: the **first**
    /// answer after a restart has nothing to have changed since and says so rather than reporting
    /// zero, and a counter that went **backwards** is a sandbox that rebooted rather than a negative
    /// rate — everything since its boot is what has happened since skein last looked.
    #[test]
    fn pressure_is_reported_as_a_rate_and_survives_a_sandbox_reboot() {
        // **One kill, counted by every counter that can see it** — which is what the fixture has to
        // look like, because `memory.events` in cgroup v2 is hierarchical: a container's OOM is in
        // `skein/containers`, in `skein` above it, in `docker`, and in the VM-wide vmstat. Adding
        // them up reported one kill as four (FLEET-9), and a fixture that put the count in one
        // field could not tell the sum from the truth.
        let reading = |high: u64, kills: u64, restarts: u64| {
            serde_json::json!({
                "docker": { "restarts": restarts },
                "pressure": {
                    "skein": { "high": high, "oom_kill": kills },
                    "skein/containers": { "high": 0, "oom_kill": kills },
                    "docker": { "oom_kill": kills },
                    "vmstat_oom_kill": kills,
                }
            })
        };
        // The first answer: nothing to compare against, and it does not pretend otherwise.
        let first = rate_between(None, &reading(5551, 0, 0));
        assert!(
            !first.rated,
            "a first reading reported a rate it could not have"
        );
        assert_eq!(first.throttled_per_min, 0.0);
        assert_eq!(
            first.docker_restarts, 0,
            "the count is a total, not a delta"
        );

        // A minute later, ninety thousand more throttles: about 1,500 a minute, not 98,305.
        let second = rate_between(
            Some((Duration::from_secs(60), reading(5551, 0, 0))),
            &reading(95_551, 0, 2),
        );
        assert!(second.rated);
        assert_eq!(second.throttled_per_min.round(), 90_000.0);
        assert_eq!(second.docker_restarts, 2);

        // The sandbox rebooted: the counter is lower than it was. Everything it now reads has
        // happened since skein last looked, which is the only honest reading of it.
        let after = rate_between(
            Some((Duration::from_secs(60), reading(95_551, 4, 2))),
            &reading(120, 1, 0),
        );
        assert_eq!(
            after.throttled_per_min.round(),
            120.0,
            "a reboot read as a negative rate"
        );
        assert_eq!(after.killed, 1, "the kills since the reboot were lost");

        // And one kill is one kill. Every counter above moved by four, and the answer is four —
        // not sixteen, which is what summing the hierarchy gives.
        let killed = rate_between(
            Some((Duration::from_secs(60), reading(0, 1, 0))),
            &reading(0, 5, 0),
        );
        assert_eq!(
            killed.killed, 4,
            "the same kill was counted once per cgroup that contains it"
        );
    }

    /// **A kill is still said by the readings after the one that found it, for an hour**
    /// (SKEIN-2170). What makes it fail: `killed_lately` answering only what this reading found.
    #[test]
    fn a_kill_is_said_for_an_hour_and_not_for_one_reading() {
        let start = std::time::Instant::now();
        let mut kills = Vec::new();
        let mut at = |secs: u64, killed: u64| {
            killed_lately(&mut kills, start + Duration::from_secs(secs), killed)
        };
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(2, 1), 1);
        assert_eq!(at(4, 0), 1, "gone at the next reading");
        assert_eq!(at(1800, 2), 3);
        assert_eq!(at(3700, 0), 2, "the first is over an hour old");
        assert_eq!(at(5500, 0), 0, "never cleared");
    }

    /// A runaway container throttles itself instead of every box.
    ///
    /// `skein/containers` had no ceiling of its own, so containers were bounded only by the shared
    /// one they sit inside — and the live fleet's `memory.events` read `high 5551`, which is one
    /// container's overshoot stalling every box, five and a half thousand times. Under its own
    /// ceiling the container throttles itself and, past the hard limit, dies in its own cgroup
    /// rather than handing the kernel a choice across the whole workload.
    ///
    /// **A ceiling is not the reservation `MemoryPlan` argues against.** A reservation withholds
    /// memory from the boxes whether or not a container is running; this withholds nothing when
    /// containers are idle, which is the assertion below.
    #[test]
    fn containers_are_bounded_as_one_more_box_sized_claimant() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        save_config(&Config {
            fleet_memory: "26g".into(),
            ..Default::default()
        })
        .unwrap();
        let plan = memory_plan().expect("a plan");
        let spec = fleet_limits();
        std::env::remove_var("SKEIN_HOME");

        let pair = spec
            .split(',')
            .find(|p| p.starts_with("skein/containers="))
            .unwrap_or_else(|| panic!("containers have no ceiling: {spec}"));
        let value = pair.trim_start_matches("skein/containers=");
        let (max, high) = value.split_once('/').expect("max/high");
        let max: u64 = max.trim_end_matches('M').parse().expect("a size");
        let high: u64 = high.trim_end_matches('M').parse().expect("a size");

        // The same fraction a box gets, because that is what "one more claimant" means.
        assert_eq!(
            max,
            plan.boxes * 70 / 100,
            "containers are not sized like a box"
        );
        // `high` below `max`, for the reason it is below per box: an overshoot should be slow
        // before it is fatal.
        assert!(
            high < max,
            "the soft limit is not below the hard one: {value}"
        );
        // **Nothing is withheld.** The boxes' own ceiling is untouched by the containers' one, which
        // is the whole difference between this and the reservation `MemoryPlan` removed.
        assert!(
            spec.contains(&format!("skein={}M/", plan.boxes)),
            "the boxes' share shrank to make room for the containers': {spec}"
        );
        // And the nesting travels in the NAME rather than the value, so the launcher's `max/high`
        // split still sees two halves.
        assert_eq!(
            value.matches('/').count(),
            1,
            "the value grew a third field: {value}"
        );
    }

    /// The plumbing is guaranteed memory the kernel may not reclaim, and the number comes from the
    /// plan rather than from a preference.
    ///
    /// `/docker` is uncapped **by decision** and was unprotected **by omission**, and the two are
    /// not the same thing. `memory.min` is what says "do not reclaim this and do not reach for it
    /// first" — which is the difference between a daemon that survives a container's overshoot and
    /// one the global killer picks because it is the biggest thing in sight.
    ///
    /// Half the plumbing share, and the halving is the assertion: `memory.min` is taken from
    /// everybody else, so a promise larger than the budget it comes from would turn this into the
    /// next problem.
    #[test]
    fn the_plumbing_is_guaranteed_half_of_what_the_plan_set_aside_for_it() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        save_config(&Config {
            fleet_memory: "26g".into(),
            ..Default::default()
        })
        .unwrap();
        let plan = memory_plan().expect("a plan");
        let said = fleet_guarantees();
        std::env::remove_var("SKEIN_HOME");
        assert_eq!(
            said.split(',').find(|p| p.starts_with("docker=")),
            Some(format!("docker={}M", plan.plumbing / 2).as_str()),
            "the guarantee is not half the plumbing share: {said}"
        );
    }

    /// Every box's floor together is the gap between one box's ceiling and the fleet's throttle
    /// line, so a box bursting to its own `max` never has to reclaim from another box's floor.
    ///
    /// What makes it fail: a budget taken as a plain share of the boxes' memory (a third, say)
    /// rather than as the gap. A box at its own `max` plus the floors then crosses the shared
    /// `high`, which is the first assertion. A budget that ignores an explicit `box_memory_max`
    /// fails the second half.
    #[test]
    fn the_boxes_floors_fit_between_one_box_at_its_ceiling_and_the_fleets_throttle() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        for total in ["4g", "8g", "26g", "64g"] {
            save_config(&Config {
                fleet_memory: total.into(),
                ..Config::default()
            })
            .unwrap();
            let plan = memory_plan().unwrap();
            let floors = box_floor_budget();
            let spec = fleet_limits();
            let skein_high = spec
                .split(',')
                .find_map(|p| p.strip_prefix("skein="))
                .and_then(|v| v.split_once('/'))
                .and_then(|(_, high)| parse_mib(high))
                .unwrap_or_else(|| panic!("no shared high in {spec}"));
            let one_box_max = box_limits()
                .split(',')
                .find_map(|p| p.strip_prefix("max="))
                .and_then(parse_mib)
                .unwrap_or_else(|| panic!("no box max in {}", box_limits()));
            assert!(floors > 0, "no floor at all at {total}");
            assert!(
                one_box_max + floors <= skein_high,
                "a box at its own ceiling plus every floor crosses the fleet's throttle at {total}: \
                 {one_box_max}M + {floors}M > {skein_high}M"
            );
            let docker_min = fleet_guarantees()
                .split(',')
                .find_map(|p| p.strip_prefix("docker="))
                .and_then(parse_mib)
                .unwrap_or(0);
            assert!(
                floors + docker_min <= plan.boxes,
                "the floors and the plumbing's guarantee add up to more than the workload's share \
                 at {total}"
            );
            assert!(
                fleet_guarantees().contains(&format!("boxes={floors}M")),
                "the launcher is never handed the budget: {}",
                fleet_guarantees()
            );
        }
        // One box allowed as much as the fleet's throttle line leaves no gap, and no floor.
        save_config(&Config {
            fleet_memory: "26g".into(),
            box_memory_max: "30g".into(),
            ..Config::default()
        })
        .unwrap();
        assert_eq!(box_floor_budget(), 0);
        assert!(
            !fleet_guarantees().contains("boxes="),
            "a floor with no room for it: {}",
            fleet_guarantees()
        );
    }

    /// Every box cgroup gets its share of the budget, and the shares add up to no more than it, on
    /// a made-up cgroup tree through `fleet::boxcgroup`.
    ///
    /// What makes it fail: skipping a box (the `box-a has no floor` assertion), writing the whole
    /// budget to each box instead of dividing it (the sum assertion), or counting `containers` as
    /// a box (its own assertion). The second pass adds a box, which is how a fleet grows. Every
    /// floor has to shrink so the sum still fits. A launcher that wrote only the new box fails
    /// the sum.
    #[test]
    fn every_box_gets_a_floor_and_the_floors_never_add_up_to_more_than_the_budget() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        save_config(&Config {
            fleet_memory: "26g".into(),
            ..Config::default()
        })
        .unwrap();
        let plan = memory_plan().unwrap();
        let (limits, guarantees, budget) = (fleet_limits(), fleet_guarantees(), box_floor_budget());
        drop(env);

        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        for cgroup in [
            "skein",
            "skein/containers",
            "skein/box-a",
            "skein/box-b",
            "skein/box-c",
            "docker",
        ] {
            std::fs::create_dir_all(root.join("cgroup").join(cgroup)).unwrap();
        }
        // Exactly the configured size, so nothing is scaled and the arithmetic below is exact.
        std::fs::write(
            root.join("meminfo"),
            format!("MemTotal:       {} kB\n", 26 * 1024 * 1024),
        )
        .unwrap();
        let floor = |cgroup: &str| -> Option<u64> {
            std::fs::read_to_string(root.join("cgroup").join(cgroup).join("memory.min"))
                .ok()
                .and_then(|s| parse_mib(s.trim()))
        };
        let docker_min = guarantees
            .split(',')
            .find_map(|p| p.strip_prefix("docker="))
            .and_then(parse_mib)
            .expect("the plumbing's guarantee");
        for boxes in [
            &["box-a", "box-b", "box-c"][..],
            &["box-a", "box-b", "box-c", "box-d"],
        ] {
            std::fs::create_dir_all(root.join("cgroup/skein").join(boxes[boxes.len() - 1]))
                .unwrap();
            let said = super::super::boxcgroup::testing::ceilings(root, &limits, &guarantees);
            let floors: Vec<u64> = boxes
                .iter()
                .map(|name| {
                    floor(&format!("skein/{name}"))
                        .unwrap_or_else(|| panic!("{name} has no floor: {said:?}"))
                })
                .collect();
            let sum: u64 = floors.iter().sum();
            assert!(
                sum <= budget && sum + docker_min <= plan.boxes,
                "{} boxes' floors add up to {sum}M against a budget of {budget}M",
                boxes.len()
            );
            assert!(
                floors.iter().all(|f| *f == budget / boxes.len() as u64),
                "the boxes did not get equal shares of the budget: {floors:?}"
            );
            assert_eq!(
                floor("skein/containers"),
                None,
                "the containers were counted as a box and given a floor"
            );
            assert_eq!(
                floor("skein"),
                None,
                "the workload's parent was given a floor"
            );
        }
    }

    /// Run a block of the launcher's shell, with the fixture as its working directory.
    ///
    /// **The `current_dir` is containment, not tidiness.** A stub that misreads its arguments
    /// writes a file named after whatever it took for the path, and a bash with no working
    /// directory of its own inherits the test process's — the repository root. Ten such files
    /// landed there (`128M`, `max`, `50`, `15975M`, …) when the stubs above were still positional,
    /// and because `tools/gates.sh` compares `git status --porcelain` across its run, the failing
    /// tests dirtied the very tree being measured: the runner refused its own results, and thirteen
    /// green gates described a tree that no longer existed.
    ///
    /// So it is applied here, to every harness, rather than in any one stub — a test that can write
    /// outside its fixture can spoil any gate run, not only the one that catches it, and the next
    /// harness must not be able to reopen that by bringing a stub of its own.
    fn run_harness(root: &std::path::Path, script: &str) -> std::process::Output {
        std::process::Command::new("bash")
            .arg("-c")
            .arg(script)
            .current_dir(root)
            .output()
            .expect("run a block of the launcher's shell")
    }

    /// A harness that writes where it should not leaves the working tree alone.
    ///
    /// This is the assertion that stops the litter coming back, and it is about `run_harness`
    /// rather than about any stub: the stubs were only the misfire that happened to be found. Any
    /// shell these tests run can write a relative path — a typo, a `>` with an unset variable, the
    /// next positional shim — and without a working directory of its own it lands in the
    /// repository root, where `tools/gates.sh` sees it as the tree changing under the run and
    /// refuses its own results. That refusal is correct and it is expensive: it makes thirteen
    /// green gates unquotable.
    ///
    /// What makes it fail: take `.current_dir(root)` off `run_harness`. The probe then lands in the
    /// test process's own directory, which is the repository root — so the check reads that
    /// location, **removes anything it finds there**, and only then asserts. A test that forbids
    /// dirtying the tree must not dirty the tree on its way to failing.
    #[test]
    fn a_harness_that_writes_where_it_should_not_cannot_dirty_the_working_tree() {
        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        // Named for this process, so two of these running at once cannot read each other's probe.
        let probe = format!("skein-containment-probe-{}", std::process::id());

        let out = run_harness(root, &format!("echo contained > {probe}"));
        assert!(
            out.status.success(),
            "the probe harness did not run at all: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        // Where it would have gone with no working directory of its own.
        let escape = std::env::current_dir()
            .expect("a working directory")
            .join(&probe);
        let escaped = escape.exists();
        if escaped {
            std::fs::remove_file(&escape).expect("clear the probe this test just leaked");
        }
        assert!(
            !escaped,
            "a harness wrote {probe} into {} — the working tree, which a gate run reads as the \
             tree changing underneath it",
            escape.parent().unwrap_or(&escape).display()
        );
        assert!(
            root.join(&probe).exists(),
            "the probe landed neither in the fixture nor in the working tree, so this test no \
             longer demonstrates anything about where a stray write goes"
        );
    }

    /// And the launcher writes it, on the same cgroup and under the same rules as a ceiling.
    #[test]
    fn a_guarantee_is_written_to_memory_min_and_scaled_like_a_ceiling() {
        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        for cgroup in ["skein", "docker"] {
            std::fs::create_dir_all(root.join("cgroup").join(cgroup)).unwrap();
        }
        // Half the size skein was configured for, so the scaling applies to the guarantee exactly as
        // it does to the ceilings — a promise worked out for a machine twice the real size is not a
        // promise, it is an over-commitment.
        std::fs::write(root.join("meminfo"), "MemTotal:       13631488 kB\n").unwrap();
        let said = super::super::boxcgroup::testing::ceilings(
            root,
            "total=26624M,skein=15975M/14377M,docker=max/max",
            "docker=256M",
        );
        let read = |cgroup: &str, file: &str| -> String {
            std::fs::read_to_string(root.join("cgroup").join(cgroup).join(file))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        assert_eq!(
            read("docker", "memory.min"),
            "128M",
            "half a sandbox gets half the guarantee: {said:?}"
        );
        // And nothing is promised to the workload: a guarantee there would be taken from the
        // plumbing it exists to protect.
        assert_eq!(
            read("skein", "memory.min"),
            "",
            "the boxes were promised memory nobody meant"
        );
    }

    /// The launcher writes the nested ceiling to the nested cgroup, not to one named after it.
    ///
    /// `skein/containers=…` carries a slash in the *name*, and the launcher builds a path from the
    /// name and splits the *value* on `/`. If those two ever met, the ceiling would land on a
    /// cgroup called `containers` at the root — a directory that does not exist, so the write would
    /// vanish and the containers would stay unbounded with nothing said.
    #[test]
    fn a_nested_ceiling_lands_on_the_nested_cgroup() {
        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        for cgroup in ["skein", "skein/containers", "docker"] {
            std::fs::create_dir_all(root.join("cgroup").join(cgroup)).unwrap();
        }
        std::fs::write(root.join("meminfo"), "MemTotal:       27262976 kB\n").unwrap();
        let said = super::super::boxcgroup::testing::ceilings(
            root,
            "total=26624M,skein=15975M/14377M,skein/containers=11182M/10063M,docker=max/max",
            "",
        );
        let read = |cgroup: &str, file: &str| -> String {
            std::fs::read_to_string(root.join("cgroup").join(cgroup).join(file))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        assert_eq!(
            read("skein/containers", "memory.max"),
            "11182M",
            "the containers' ceiling did not reach their cgroup: {said:?}"
        );
        assert_eq!(read("skein/containers", "memory.high"), "10063M");
        // And the CPU share, which is a weight rather than a cap: a cap would idle cores while a
        // container waits, and half a box is what it is worth when both want the machine.
        assert_eq!(
            read("skein/containers", "cpu.weight"),
            "50",
            "containers weigh the same as a box, so one can starve the daemon they depend on"
        );
        // The boxes' own ceiling is untouched by it.
        assert_eq!(read("skein", "memory.max"), "15975M");
        assert!(
            !root.join("cgroup/containers").exists(),
            "a cgroup was created at the root from the name's second half"
        );
    }

    /// The gap between what skein is *configured* for and what the sandbox actually got. sbx fixes
    /// a sandbox's memory when it is created, so editing Fleet memory without rebuilding leaves the
    /// config describing a VM that does not exist — and ceilings worked out for a machine twice the
    /// real size bound nothing at all. Run through `fleet::boxcgroup`, with a made-up cgroup tree
    /// and `/proc/meminfo`.
    #[test]
    fn ceilings_shrink_to_the_memory_the_sandbox_really_has() {
        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        for cgroup in ["skein", "docker"] {
            std::fs::create_dir_all(root.join("cgroup").join(cgroup)).unwrap();
        }
        // A sandbox with MORE than skein was told about keeps the ceilings as computed: the reserve
        // is deliberate, and a surplus nobody configured is not an invitation to spend it.
        std::fs::write(root.join("meminfo"), "MemTotal:       41943040 kB\n").unwrap();
        let run = || -> String {
            super::super::boxcgroup::testing::ceilings(
                root,
                "total=26624M,skein=15975M/14377M,docker=max/max",
                "",
            )
            .join("\n")
        };
        let read = |cgroup: &str, file: &str| -> String {
            std::fs::read_to_string(root.join("cgroup").join(cgroup).join(file))
                .unwrap_or_else(|e| panic!("{cgroup}/{file}: {e}"))
                .trim()
                .to_string()
        };
        let quiet = run();
        assert_eq!(read("skein", "memory.max"), "15975M");
        // Written, not left alone: this is how a fleet an older skein capped gets uncapped.
        assert_eq!(read("docker", "memory.max"), "max");
        assert_eq!(read("docker", "memory.high"), "max");
        assert!(
            !quiet.contains("scaling"),
            "nothing to scale, so nothing to say: {quiet}"
        );

        // Half the configured size — every ceiling comes out halved, and says so.
        std::fs::write(root.join("meminfo"), "MemTotal:       13631488 kB\n").unwrap();
        let noisy = run();
        assert_eq!(read("skein", "memory.max"), "7987M", "half of 15975");
        assert_eq!(read("skein", "memory.high"), "7188M");
        // Half of no ceiling is still no ceiling — scaling must not turn `max` into a number.
        assert_eq!(read("docker", "memory.max"), "max");
        assert!(
            noisy.contains("not the 26624M"),
            "a sandbox smaller than skein was told must say so, not silently differ: {noisy}"
        );
    }

    /// A ceiling this launcher cannot read costs the ceiling, not the box.
    ///
    /// The sandbox keeps whichever `box-session.sh` it was last given, so the launcher applying a
    /// spec is routinely OLDER than the skein that sent it. When that gap first opened it took the
    /// whole fleet down: skein began sending `docker=max/max`, the installed launcher fed `max` to
    /// `$(( ))`, and `set -u` aborted the shell before it reached tmux — so every box stopped
    /// starting and each reconnect reported `nsenter: cannot open /proc/<pid>/ns/user`, an error
    /// about namespaces for a fleet that needed a file copied.
    ///
    /// `heal_fleet` narrows that window; it cannot close it, because the next unfamiliar token will
    /// reach some sandbox before the launcher that understands it does. So the launcher has to
    /// degrade rather than die, and this asserts the three properties that means: an unreadable
    /// cgroup is skipped and says so, a readable one beside it is still applied, and neither half
    /// of an unreadable pair is written — a `high` with no `max` above it is the throttle-forever
    /// shape these two limits exist together to avoid.
    ///
    /// Through `fleet::boxcgroup` since SKEIN-1518, whose comparison with the launcher's blocks
    /// includes these specs.
    #[test]
    fn an_unreadable_ceiling_is_skipped_rather_than_fatal() {
        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        for cgroup in ["skein", "docker"] {
            std::fs::create_dir_all(root.join("cgroup").join(cgroup)).unwrap();
        }
        std::fs::write(root.join("meminfo"), "MemTotal:       27262976 kB\n").unwrap();
        let run = |spec: &str| -> String {
            let said = super::super::boxcgroup::testing::ceilings(
                root,
                &format!("total=26624M,skein=15975M/14377M,{spec}"),
                "",
            );
            said.join("\n")
        };
        let wrote = |cgroup: &str, file: &str| -> Option<String> {
            std::fs::read_to_string(root.join("cgroup").join(cgroup).join(file))
                .ok()
                .map(|s| s.trim().to_string())
        };

        // A word no launcher of this vintage knows — `max` was one of these once.
        let said = run("docker=somethingnew/somethingnew");
        assert!(
            said.contains("somethingnew"),
            "a skipped ceiling has to name itself, or the fleet runs unbounded and silently: {said}"
        );
        assert_eq!(
            wrote("docker", "memory.max"),
            None,
            "a ceiling that could not be read must leave the cgroup as it found it"
        );
        assert_eq!(
            wrote("skein", "memory.max").as_deref(),
            Some("15975M"),
            "one unreadable cgroup must not cost the others theirs — skein is the ceiling that \
             actually bounds the workload"
        );

        // Half-readable is the dangerous one: `high` alone throttles against a ceiling that is not
        // there, which is the wedge that started all of this.
        for cgroup in ["skein", "docker"] {
            for file in ["memory.max", "memory.high"] {
                let _ = std::fs::remove_file(root.join("cgroup").join(cgroup).join(file));
            }
        }
        run("docker=notasize/7188M");
        assert_eq!(
            wrote("docker", "memory.high"),
            None,
            "a `high` written without the `max` above it is the throttle-forever shape: both halves \
             are read before either is written"
        );
    }

    /// The launcher is the only thing that runs on every box start, which is what the Docker
    /// ceiling needs: dockerd rebuilds its cgroup from scratch when the sandbox cycles and takes
    /// any limit written on it along with it.
    #[test]
    fn the_launcher_is_handed_the_shared_ceilings_as_well_as_the_boxs_own() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        let mut env = env_pins();
        env.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        // A fixture fleet root: `util::fleet_root` refuses an unpinned test rather than answering
        // `/boxes`, which on any machine running skein is the live fleet (SKEIN-690). Nothing
        // asserted below carries the root, so a fixture is the whole of what this needs.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));
        save_config(&Config {
            fleet_memory: "26g".into(),
            ..Config::default()
        })
        .unwrap();
        let script = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(
            script.contains(&fleet_limits()),
            "the box would start under a ceiling nobody had applied: {script}"
        );
        assert!(
            script.contains(&box_limits()),
            "and its own ceiling still has to get there: {script}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// `doctor` does not call skein's own deliberate ceiling a failure.
    ///
    /// It did, and it was the only ✗ in the fleet section — the one line telling somebody their
    /// fleet was unsafe to depend on, for a value `fleet_limits` writes on purpose. Driven through
    /// the reading rather than by matching doctor's output, so the judgement is tested where it is
    /// made and the printer stays a printer.
    #[test]
    fn a_ceiling_reads_as_what_the_design_wanted_and_not_as_the_word_uncapped() {
        let says = |cgroup: &str, live: &str| {
            let (_, what, goal) = CEILINGS
                .iter()
                .find(|(name, _, _)| *name == cgroup)
                .unwrap_or_else(|| panic!("{cgroup} is not one of the ceilings doctor reads"));
            ceiling_reading(what, *goal, live)
        };

        // The one that shipped wrong. `fleet_limits` writes `docker=max/max`; doctor called it BAD.
        match says("docker", "max") {
            Ceiling::Good(said) => assert!(
                said.contains("by design"),
                "an uncapped `docker` is right, and has to READ as right: {said}"
            ),
            Ceiling::Bad(said) => panic!(
                "doctor calls skein's own `docker=max/max` a failure: {said}\n\
                 `fleet_limits` writes that value deliberately — capping the cgroup that holds init \
                 and socat stalls the sandbox's service path, and its OOM picks from a cgroup with \
                 pid 1 in it. The containers are moved instead, into `skein/containers`."
            ),
            Ceiling::Absent(said) => panic!("{said}"),
        }
        // And the value that IS wrong there — written by an older skein — says so, and says that
        // starting a box undoes it.
        assert!(
            matches!(says("docker", "8589934592"), Ceiling::Bad(said) if said.contains("older skein")),
            "a `docker` an older skein capped reads as fine, so nobody ever clears it"
        );

        // The real ceiling, both ways round.
        assert!(
            matches!(says("skein", "max"), Ceiling::Bad(said) if said.contains("UNBOUNDED")),
            "an uncapped `skein` is one runaway box taking every other box down, and must be loud"
        );
        // And it says what writes the ceiling (SKEIN-752). What would make it fail: the step
        // dropped, or naming something other than a box start as what writes it.
        match says("skein", "max") {
            Ceiling::Bad(said) => assert_eq!(
                said,
                "UNBOUNDED — all boxes together can reach the VM's memory, and with no swap that \
                 ends the sandbox rather than the build. Starting any box writes this ceiling, \
                 unless the `ceilings` line above says there is no cgroup delegation"
            ),
            _ => panic!("an uncapped `skein` is not a fault"),
        }
        assert!(
            matches!(says("skein", "25566023680"), Ceiling::Good(said) if said.contains("23.8G")),
            "a capped `skein` should read back the size it is capped to"
        );

        // Reported at all, which it was not: the whole argument for `docker=max/max` is that the
        // containers moved somewhere that IS capped, and doctor never showed that place.
        assert!(
            CEILINGS
                .iter()
                .any(|(name, _, _)| *name == "skein/containers"),
            "doctor does not report the cgroup the containers were moved INTO, so the reason the \
             one above it is uncapped cannot be checked from the report"
        );

        // Nothing there to have an opinion about is its own answer — not a failure, and not a pass.
        assert!(matches!(says("docker", ""), Ceiling::Absent(_)));
    }

    /// The value doctor reads back is the value skein writes.
    ///
    /// The two drifting apart is exactly what this pair of changes was about, and they live in
    /// different functions a hundred lines apart.
    #[test]
    fn every_ceiling_doctor_reads_is_one_the_fleet_actually_sets() {
        // `fleet_limits` works the plan out from the config, so it resolves `config::skein_home` —
        // which refuses an unpinned test rather than answering with the real `~/.skein` (SKEIN-626).
        // Unpinned it read the owner's live `~/.skein/config.json`; it only ever passed because a
        // neighbour in this process had left `$SKEIN_HOME` set. The default config is the right
        // fixture: what is compared is two lists of cgroup names, not a tuning.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        let written = fleet_limits();
        for (cgroup, _, _) in CEILINGS {
            assert!(
                written.contains(&format!("{cgroup}=")),
                "doctor reports `{cgroup}` and `fleet_limits` never sets it: {written}"
            );
        }
        std::env::remove_var("SKEIN_HOME");
    }

    /// A box start's cgroup work, `fleet::boxcgroup`'s, against a scratch cgroup tree, with no
    /// shared ceilings.
    ///
    /// The scratch directory's guard comes back with the answer, and that is not tidiness: dropping
    /// it removes the tree, so a helper that returned only the path handed the caller a directory
    /// that no longer existed and every assertion read an empty file.
    fn box_cgroup_block(limits: &str) -> (String, crate::testutil::TempDir) {
        let dir = crate::testutil::tempdir();
        let mount = dir.join("cgroup").to_string_lossy().into_owned();
        let (state, _) = super::super::boxcgroup::testing::place(&dir, Some(&mount), limits, "");
        (state, dir)
    }

    /// The gap: a box with no computed ceiling got no cgroup **either**.
    ///
    /// The cgroup does two jobs and only one is the ceiling — it is also the box's identity as a set
    /// of processes, which is what `cgroup.kill` needs at stop and what the fleet's accounting rests
    /// on. Gating the whole block on `$limits` gave the box that most needed containing neither, and
    /// `2>/dev/null || true` on the kill made that silent.
    #[test]
    fn a_box_with_no_ceiling_still_gets_a_cgroup_to_be_contained_by() {
        let (said, dir) = box_cgroup_block("");
        let cg = dir.join("cgroup/skein/demo");
        assert!(
            cg.join("box/cgroup.procs").is_file(),
            "the box joined no cgroup, so nothing at stop can reach what it started"
        );
        assert!(
            !cg.join("memory.max").exists(),
            "a ceiling was invented for a box skein computed none for"
        );
        assert_eq!(
            said, "uncapped no-limit-computed",
            "the box is contained but unbounded, and it did not say so"
        );
    }

    /// And the ordinary case still writes the ceiling it was given, and says it did.
    #[test]
    fn a_box_with_a_ceiling_reports_the_one_it_got() {
        let (said, dir) = box_cgroup_block("max=1G,high=800M,pids=512");
        let cg = dir.join("cgroup/skein/demo");
        let read = |f: &str| {
            std::fs::read_to_string(cg.join(f))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        assert_eq!(read("memory.max"), "1G");
        assert_eq!(read("memory.high"), "800M");
        assert_eq!(read("pids.max"), "512");
        assert_eq!(said, "capped max=1G,high=800M,pids=512");
    }

    /// **The box's own processes join a leaf under its cgroup, not the cgroup itself**, so a heavy
    /// job can have a cgroup of its own beside them (SKEIN-1419): cgroup v2 hands a controller to a
    /// cgroup's children only while the cgroup holds no processes. The ceiling stays on the box's
    /// cgroup, where it bounds the leaf and every job together.
    ///
    /// What would make it fail: the shell joining `$cg` rather than the leaf (the sabotage that was
    /// run: `demo/cgroup.procs` holds the pid and `demo/box/cgroup.procs` does not exist), the
    /// ceiling written on the leaf, where it would leave the jobs outside it, or the leaf's weight
    /// or floor not written.
    #[test]
    fn the_box_joins_a_leaf_and_its_ceiling_stays_on_the_box() {
        let (said, dir) = box_cgroup_block("max=1G,high=800M,pids=512");
        let cg = dir.join("cgroup/skein/demo");
        let read = |f: &str| {
            std::fs::read_to_string(cg.join(f))
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        assert!(
            read("box/cgroup.procs").parse::<u32>().is_ok(),
            "the session shell is not in the leaf: {:?}",
            read("box/cgroup.procs")
        );
        assert!(
            !cg.join("cgroup.procs").exists(),
            "the session shell joined the box's own cgroup, which then cannot have job cgroups"
        );
        assert_eq!(read("memory.max"), "1G");
        assert!(
            !cg.join("box/memory.max").exists(),
            "the ceiling went on the leaf"
        );
        assert_eq!(
            read("box/cpu.weight"),
            crate::jobs::cgroup::BOX_LEAF_WEIGHT.to_string()
        );
        assert_eq!(read("box/memory.min"), "max");
        // The fixture's files are overwritten by each `echo`, so the last controller handed on is
        // what is left: the point is that the writes went to the box's cgroup.
        assert_eq!(read("cgroup.subtree_control"), "+memory");
        assert_eq!(said, "capped max=1G,high=800M,pids=512");
    }

    // ---------------------------------------------------------------------------------------------
    // A box start writes cgroups only under the root it is handed (SKEIN-1842)
    // ---------------------------------------------------------------------------------------------

    /// Everything a box start does to cgroups, `fleet::boxcgroup`'s, over a tree root owns as
    /// sbx's is: every direct write is refused, so each one reaches a `sudo` that records what it
    /// was asked and runs nothing. A start that reached for the machine's own tree leaves a line
    /// naming it. Returns the state, what was said, and the recorded calls.
    fn launcher_cgroup_work(
        root: &std::path::Path,
        mount: Option<&str>,
    ) -> (String, String, String) {
        use super::super::boxcgroup::{testing, Named, Work};
        let log = root.join("sudo.log");
        let mut k = testing::kernel(root, 27_262_976, false);
        testing::program(
            &k.sudo,
            &format!(
                "printf '%s\\n' \"$*\" >> {}",
                sh_quote(&log.to_string_lossy())
            ),
        );
        if let Some(m) = mount {
            let _ = std::process::Command::new("chmod")
                .args(["-R", "a-w", m])
                .status();
        }
        let named = Named::new(
            mount.unwrap_or(""),
            "",
            "skein=1000M/900M,skein/containers=600M/500M,docker=max/max",
            "docker=256M,boxes=512M",
        );
        let mut work = Work::new(named, &mut k);
        let state = work.place("demo", "4242", "max=1G,high=800M,pids=512");
        let said = work.said.join("\n");
        if let Some(m) = mount {
            let _ = std::process::Command::new("chmod")
                .args(["-R", "u+w", m])
                .status();
        }
        (
            state,
            said,
            std::fs::read_to_string(&log).unwrap_or_default(),
        )
    }

    /// **Every cgroup path a box start hands `sudo` is under the root skein named** — the boxes'
    /// floors on every `skein/*/`, the shared ceilings, the containers' weight, the box's own.
    ///
    /// The launcher once spelled `/sys/fs/cgroup` itself, so a fleet test that started a box on a
    /// machine with passwordless `sudo` rewrote the live boxes' `memory.min` and the fleet's
    /// ceilings: the one cgroup reach `util::cgroup_root`'s guard (SKEIN-1840) could not see.
    ///
    /// What makes it fail: any path in `fleet::boxcgroup` spelled from a literal rather than the
    /// named mount — the write either names the literal or, where it is behind an `is_dir` on the
    /// machine's tree, goes missing from the fixture's.
    #[test]
    fn the_launcher_writes_cgroups_only_under_the_root_it_is_handed() {
        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        let cg = root.join("cgroup");
        for c in ["skein/containers", "skein/other-box", "docker"] {
            std::fs::create_dir_all(cg.join(c)).unwrap();
        }
        let cg = cg.to_string_lossy().into_owned();
        let (said, stderr, log) = launcher_cgroup_work(root, Some(&cg));
        for wanted in [
            format!("{cg}/skein/other-box/memory.min"),
            format!("{cg}/skein/memory.max"),
            format!("{cg}/skein/containers/cpu.weight"),
            format!("{cg}/docker/memory.min"),
            format!("{cg}/skein/demo/memory.max"),
            format!("{cg}/skein/demo/box/cgroup.procs"),
        ] {
            assert!(
                log.lines().any(|l| l.ends_with(&wanted)),
                "the start never wrote {wanted}, so it is writing somewhere other than the \
                 root it was handed. stderr: {stderr}\nsudo was asked:\n{log}"
            );
        }
        let strays: Vec<&str> = log
            .split_whitespace()
            .filter(|w| w.starts_with('/') && !w.starts_with(&format!("{cg}/")))
            .collect();
        assert!(
            strays.is_empty(),
            "the start handed sudo cgroup paths outside the root it was given: {strays:?}\n{log}"
        );
        // This `sudo` writes nothing, so no limit is there to read back.
        assert_eq!(said, "uncapped limit-not-written");
    }

    /// **The CPU controller is handed down to the cgroup whose weight is set, and the weight is
    /// half a box's** (docs/decisions/a-box-is-covered-not-enumerated.md).
    ///
    /// `cpu.weight` on a child exists only if its parent delegated the controller, and a write to
    /// a file that does not exist is silently nothing, so containers would weigh the default while
    /// skein looked like it had set them. Over a fixture tree, read what it holds afterwards.
    ///
    /// What would make it fail: `+cpu` dropped from the delegation at either level, or the
    /// containers' weight not written, or written as anything but 50.
    #[test]
    fn the_cpu_controller_reaches_the_cgroup_whose_weight_is_set() {
        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        let cg = root.join("cgroup");
        std::fs::create_dir_all(&cg).unwrap();
        std::fs::write(root.join("meminfo"), "MemTotal:       27262976 kB\n").unwrap();
        let said = super::super::boxcgroup::testing::ceilings(root, "skein=1000M/900M", "");
        for level in ["skein", "skein/containers"] {
            let handed = std::fs::read_to_string(cg.join(level).join("cgroup.subtree_control"))
                .unwrap_or_default();
            assert!(
                handed.split_whitespace().any(|c| c == "+cpu"),
                "{level} does not hand the cpu controller down ({handed:?}), so the containers' \
                 `cpu.weight` has nowhere to land: {said:?}"
            );
        }
        let weight =
            std::fs::read_to_string(cg.join("skein/containers/cpu.weight")).unwrap_or_default();
        assert_eq!(
            weight.trim(),
            "50",
            "nothing weighs the containers against the boxes"
        );
    }

    /// The launcher itself, run with a stand-in for the `skein` it execs: the environment it hands
    /// `box-cgroup`, and the one it hands the box's start after that. `named` is what skein put on
    /// its command line.
    fn launcher_hands(named: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
        let dir = tempdir();
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let launcher = dir.join("box-session.sh");
        std::fs::write(&launcher, BOX_SESSION_SH).unwrap();
        let skein = dir.join("skein");
        write_executable(
            &skein,
            format!(
                "#!/bin/sh\nenv > {}/\"$1\"\necho capped\n",
                sh_quote(&dir.to_string_lossy())
            ),
        );
        let out = std::process::Command::new("bash")
            .arg(&launcher)
            .args(["web-main", "/no/root", "/no/pidfile", "main"])
            .arg(&state)
            .args(["max=1G", "true"])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("SKEIN_BOX_EXEC", &skein)
            .envs(named.iter().copied())
            .output()
            .unwrap();
        let had = |verb: &str| -> Vec<String> {
            let env = std::fs::read_to_string(dir.join(verb))
                .unwrap_or_else(|e| panic!("the launcher never ran {verb} ({e}): {out:?}"));
            env.lines().map(str::to_string).collect()
        };
        (had("box-cgroup"), had("box-start"))
    }

    /// **With no root named, a box start writes no cgroup at all, and says so** — it does not fall
    /// back to the machine's mount, at a box start or for `--ceilings` — and the launcher hands
    /// the verb what it was given, with no default of its own, and the box none of it.
    ///
    /// What makes it fail: a default in the launcher's `SKEIN_CGROUP_ROOT=${SKEIN_CGROUP_ROOT-}`;
    /// a name left out of its `unset` (`boxcgroup::DIFFERENCES`, 5); or either guard on an empty
    /// mount removed from `fleet::boxcgroup`, at a start or in `apply_fleet_ceilings` (every `sudo`
    /// it then runs is recorded).
    #[test]
    fn with_no_cgroup_root_the_launcher_writes_no_cgroup_and_says_so() {
        let (verb, _) = launcher_hands(&[]);
        assert!(
            verb.iter().any(|l| l == "SKEIN_CGROUP_ROOT="),
            "the launcher gives the verb a cgroup root of its own when skein named none: {verb:?}"
        );
        let named = [
            ("SKEIN_CGROUP_ROOT", "/no/cgroup"),
            ("SKEIN_BOXES_CGROUP", "skein"),
            ("SKEIN_FLEET_GUARANTEES", "boxes=512M"),
            ("SKEIN_FLEET_LIMITS", "skein=1000M/900M"),
        ];
        let (verb, start) = launcher_hands(&named);
        for (name, value) in named {
            assert!(
                verb.contains(&format!("{name}={value}")),
                "the verb was not handed {name}: {verb:?}"
            );
            assert!(
                !start.iter().any(|l| l.starts_with(&format!("{name}="))),
                "the launcher leaves {name} in the box's environment: {start:?}"
            );
        }

        let dir = tempdir();
        let root = std::path::Path::new(&dir);
        let (said, stderr, log) = launcher_cgroup_work(root, None);
        assert_eq!(
            log, "",
            "a start told no cgroup root still ran sudo on cgroups: {log}"
        );
        assert_eq!(said, "uncapped no-cgroup-root");
        assert!(stderr.contains("no cgroup root was named"), "{stderr}");

        // `--ceilings`, with no tree named.
        use super::super::boxcgroup::{testing, Named, Work};
        let ceil = tempdir();
        let mut k = testing::kernel(&ceil, 27_262_976, false);
        let named = Named::new("", "", "skein=1000M/900M", "boxes=512M");
        let mut work = Work::new(named, &mut k);
        work.apply_fleet_ceilings();
        assert!(
            !ceil.join("sudo.log").exists() && !ceil.join("direct.log").exists(),
            "the shared ceilings were written with no cgroup root named"
        );
        assert!(
            work.said
                .iter()
                .any(|l| l.contains("no cgroup root was named")),
            "{:?}",
            work.said
        );
    }

    /// **Every launch skein builds names the cgroup root, and in a test it is the pinned one** —
    /// a box start and the two `--ceilings` calls alike.
    ///
    /// What makes it fail: `SKEIN_CGROUP_ROOT` dropped from `session_script` or from
    /// `ceilings_command`, or filled from anything but `util::cgroup_root`.
    #[test]
    fn every_launch_names_the_pinned_cgroup_root() {
        let _g = env_lock();
        let home = tempdir();
        let tree = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", &tree);
        let named = format!("SKEIN_CGROUP_ROOT={} ", sh_quote(&tree.to_string_lossy()));
        let start = session_script(
            &crate::util::Name::new("web-main").unwrap(),
            "skein-agent",
            "claude",
        );
        assert!(start.contains(&named), "a box start: {start}");
        let ceilings = ceilings_command();
        assert!(ceilings.contains(&named), "--ceilings: {ceilings}");
    }
}
