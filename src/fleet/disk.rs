//! Disk usage across the fleet, and the directories nothing accounts for: strays from departed
//! boxes, orphaned and stale build output. Reported and offered, never deleted here.

use super::*;
use crate::state::belongs::{self, Deleted};

/// How much disk each box is charged for, in MiB — every box at once, in one round trip: what is
/// under its directory, less the CI build output its repo's cap covers (`cibuild.rs`).
///
/// Measured rather than enforced, and that distinction is the honest part of this: the fleet's disk
/// is a single filesystem shared by every box, so nothing in the kernel stops one from filling it.
/// A limit here is a number skein checks and reports, not a wall the box hits — which is why it can
/// be changed while a box runs, and why it is worth having at all: the alternative is finding out
/// when some *other* box's build dies with ENOSPC and no indication of who took the space.
///
/// **Read from each box's project quota where the volume keeps one** (`quota::box_bytes`,
/// SKEIN-1521): one `statfs` per box, exact at the moment it is read. A box on a volume without
/// projects, every box on an sbx fleet among them, is walked as below.
///
/// `du -sxm`, one process for the lot: measured at 0.2s for a 3.2 GB tree, so a board tick can pay
/// for it. `-x` keeps it on the sandbox's own filesystem — a box's store is a host mount, and
/// walking virtiofs to count bytes that are not on this disk would be both slow and wrong.
pub fn fleet_disk_usage() -> std::collections::HashMap<String, u64> {
    fleet_disk_measured(None, &[])
        .map(|usage| {
            usage
                .into_iter()
                .map(|(name, (_, mb))| (name, mb))
                .collect()
        })
        .unwrap_or_default()
}

/// [`fleet_disk_usage`] with the moment each box's walk began, and two ways to ask for a figure
/// newer than the remembered one (SKEIN-1870).
///
/// **The moment is the walk's, not the caller's.** The gate hands back a remembered figure up to
/// five minutes old, and while it refreshes it hands back the old one, so a reader stamping the
/// figure with its own clock says a five-minute-old figure is new. The start of the walk rather than
/// its end, because a removal made while the walk runs may or may not be counted: everything
/// removed before this moment is.
///
/// `afresh` names the boxes a caller knows have changed: a box's resource tick passes each box that
/// removed something skein listed or asked to be measured again. **Each is walked on its own, here,
/// and the rest of the fleet is served from the gate.** One box's walk is its own entries; the
/// fleet's is every box's, about 2.1M entries and 5 to 10 s of a core on the owner's fleet, and a
/// box that builds removes an old incremental session most minutes, so forgetting the whole gate
/// for it walked the fleet on nearly every tick (SKEIN-2029). A box walked on its own keeps its
/// figure, stamped with its own walk, until a fleet walk that began later replaces it.
///
/// `not_before` forgets the gate itself, so the caller waits for a walk of the whole fleet. One
/// forget is enough: a walk already running behind another caller when this one forgets the gate
/// began under the old generation, so it does not re-arm the gate when it finishes after the forget
/// (SKEIN-1883). The walk this caller is handed therefore began after the forget, and so after
/// `not_before`, which the caller took before calling. A walk that fails keeps the remembered
/// figure, stamped with its own older moment.
pub fn fleet_disk_measured(
    not_before: Option<chrono::DateTime<chrono::Utc>>,
    afresh: &[&str],
) -> Option<DiskMeasured> {
    if not_before.is_some() {
        DISK_GATE.invalidate();
    }
    let walk = DISK_GATE.get(walk_fresh(), walk_the_fleet)?;
    Some(with_boxes_walked_alone(walk, afresh))
}

/// [`fleet_disk_measured`] for the board and the Inbox, **which never wait for a walk of the fleet
/// that is owed because a box was started or deleted** (SKEIN-2059): they get the last walk's
/// figures, each with its moment, less any box whose directory is gone, and the walk runs behind
/// them. A walk takes seconds on a warm fleet and minutes on a cold one, and every start owes one:
/// waited for here, each board read after one took as long as the walk, and the page went on showing
/// what its boxes were before. A box made since the last walk has no figure until the next.
pub fn fleet_disk_shown() -> Option<DiskMeasured> {
    let walk = DISK_GATE.get_last(walk_fresh(), walk_the_fleet)?;
    let mut shown = with_boxes_walked_alone(walk, &[]);
    let root = fleet_root();
    shown.retain(|name, _| std::path::Path::new(&root).join(name).is_dir());
    Some(shown)
}

/// How long one walk of the fleet stands.
fn walk_fresh() -> Duration {
    // No `fleet_sandbox()` call here at all: the measurement below is a local walk under
    // `fleet_root()` rather than anything addressed to a sandbox.
    //
    // Five minutes, not thirty seconds. The walk is a full recursive `stat` of every entry under
    // the fleet root, and `board::load_views` asks for it, which is what `/api/boxes` answers. What
    // it feeds is a per-box megabyte figure on a row and a warning near a disk limit, and a box
    // does not fill a disk between two board ticks. A box that knows it changed is walked alone,
    // above. Longer when the last walk was slow (`util::paced`): an hour at most, and the figure
    // carries its moment wherever it is shown.
    if cfg!(test) {
        Duration::ZERO
    } else {
        crate::util::paced(
            Duration::from_secs(300),
            Duration::from_millis(WALK_TOOK_MS.load(std::sync::atomic::Ordering::Relaxed)),
        )
    }
}

/// A fleet walk's figures, with those of the boxes walked on their own since, `afresh` among them,
/// over it.
fn with_boxes_walked_alone((at, usage): FleetWalk, afresh: &[&str]) -> DiskMeasured {
    use std::os::unix::fs::MetadataExt;
    let root = fleet_root();
    let mut alone = BOX_WALKS.lock().unwrap_or_else(|e| e.into_inner());
    // A fleet walk that began after a box's own walk counts everything that walk did.
    alone.retain(|_, (when, _)| *when > at);
    if !afresh.is_empty() {
        let began = chrono::Utc::now();
        let on_disk = std::fs::metadata(&root).map(|m| m.dev()).ok();
        let mut walked: std::collections::HashMap<String, u64> = afresh
            .iter()
            .filter_map(|name| Some((name.to_string(), box_mib(&root, name, on_disk)?)))
            .collect();
        charge_ci_builds(&mut walked);
        for (name, mb) in walked {
            alone.insert((root.clone(), name), (began, mb));
        }
    }
    let mut out: DiskMeasured = usage.into_iter().map(|(n, mb)| (n, (at, mb))).collect();
    for ((of, name), figure) in alone.iter() {
        if *of == root {
            out.insert(name.clone(), *figure);
        }
    }
    out
}

/// What each box is charged, in MiB, with when the walk that measured it began.
pub type DiskMeasured = std::collections::HashMap<String, (chrono::DateTime<chrono::Utc>, u64)>;

/// What the gate remembers: when the fleet walk began, and MiB per box.
type FleetWalk = (
    chrono::DateTime<chrono::Utc>,
    std::collections::HashMap<String, u64>,
);

/// Boxes walked on their own since the last fleet walk, by fleet root and name: when each walk
/// began, and MiB (`fleet_disk_measured`'s `afresh`). By root as well as name because a test pins a
/// fleet root of its own, and two tests' fleets both hold a `web-main`.
static BOX_WALKS: std::sync::Mutex<BoxWalks> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// [`BOX_WALKS`]' map: (fleet root, box) to (when the walk began, MiB).
type BoxWalks = std::collections::BTreeMap<(String, String), (chrono::DateTime<chrono::Utc>, u64)>;

/// How long the last [`walk_the_fleet`] took, which is what sets when the next is due.
static WALK_TOOK_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One walk of the fleet, the ask behind [`DISK_GATE`].
fn walk_the_fleet() -> Option<FleetWalk> {
    // In-fleet the fleet root is a local path, so the `du` is a walk and the `sbx exec`
    // around it was only ever transport (SKEIN-60). Still **one pass for the whole fleet**
    // — `local_disk_usage` lists the root once and walks what it finds, so this stays
    // `Scale::PerPass`. A walk per box, driven from the board's row loop, is the shape that
    // took the branch fallback to twelve forks a tick (SKEIN-49).
    // The walk, in this process. The `sbx exec du` beside it was the host's way of
    // reaching the same tree, and it is what made this signal cost a fork (SKEIN-576).
    //
    // Then each repo's declared CI build output comes off its box (SKEIN-1476), here, so
    // every reader of this map is told the one charged figure.
    let _name = crate::util::thread_named("fleet-walk");
    let at = chrono::Utc::now();
    let began = std::time::Instant::now();
    let mut usage = local_disk_usage(&fleet_root());
    charge_ci_builds(&mut usage);
    WALK_TOOK_MS.store(
        began.elapsed().as_millis() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    Some((at, usage))
}

/// [`disk_usage_script`] as a walk: what `du -sxm <root>/*/` answers, without a process.
///
/// Each rule here is one of `du`'s flags, kept rather than reimplemented loosely — a disk figure
/// that disagrees with the one the host-driven path produced would show up as boxes changing size
/// at the moment skein moved, which reads as a skein bug rather than a change of method:
///
///   * **`-x`** — stay on the fleet root's own filesystem. A box's store is a host mount, and
///     walking virtiofs to count bytes that are not on this disk is both slow and wrong. Compared
///     by device id, which is what `-x` compares.
///   * **`-m`** — MiB, rounded **up**, per box. `du` reports whole units and rounds up, so a box
///     holding one byte reads as 1 rather than 0.
///   * **blocks, not lengths** — `du` counts allocated blocks (512 bytes each), so a sparse file
///     costs what it occupies rather than what it claims. `len()` would over-report every one.
///   * **hardlinks once** — `du` counts an inode the first time it meets it. Tracked per box, which
///     is where `du -s` per box would also count them.
///   * **`2>/dev/null || true`** — an unreadable directory is skipped and the walk goes on. That is
///     not a rare case: boxes create unreadable directories in ordinary work, and one of them used
///     to throw away the disk figures for the entire fleet.
///
/// And one rule that is not a flag but the glob itself: **`<root>/*/` does not match a leading
/// dot.** `read_dir` does, so for as long as this walk kept every directory it named it answered
/// with a key `du` had never reported — `.skein`, which is the substrate and not a box (SKEIN-735).
/// That is not a tidiness point. `health::disk_verdict` takes the three biggest entries of
/// this map and offers `skein stop <box>` on each, and on 2026-09-05 the substrate held 19.2 GB of
/// build directories, so the fix line a full fleet would have printed named a box that does not
/// exist and a command that cannot work on it. What is actually in there is reported by
/// [`substrate_strays`], which can say the true thing about it.
fn local_disk_usage(root: &str) -> std::collections::HashMap<String, u64> {
    use std::os::unix::fs::MetadataExt;
    let mut out = std::collections::HashMap::new();
    // One listing of the root, then a walk per entry it names — the same single pass `du
    // <root>/*/` makes, and the reason this is not driven from the board's per-box loop.
    let Ok(entries) = std::fs::read_dir(root) else {
        return out; // no fleet root yet is an empty answer, exactly as a `du` that printed nothing
    };
    let on_disk = std::fs::metadata(root).map(|m| m.dev()).ok();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Some(mb) = box_mib(root, &name, on_disk) {
            out.insert(name, mb);
        }
    }
    out
}

/// What [`local_disk_usage`] charges the entry `name` under `root`, in MiB, or `None` for an entry
/// that is not a box's: one entry of the fleet walk, which `fleet_disk_measured` also takes alone
/// for a box that changed.
fn box_mib(root: &str, name: &str, on_disk: Option<u64>) -> Option<u64> {
    // The glob's own rule, and the reason this map is boxes only. Two things now say a dotted
    // entry is not a box, and it is worth knowing that they are independent: `du`'s glob never
    // reported one (which is why the walk must not), and `util::valid_name` refuses to make one.
    // The second of those was asserted here long before it was true — it rejected a leading `-`
    // and an all-dots name and nothing else about dots, so `valid_name(".skein")` was `true` until
    // SKEIN-742 measured it and made the rule real. [`live_box_names`] filters the same character
    // for both reasons.
    if name.starts_with('.') {
        return None;
    }
    // Nor a name no box can have: a volume of its own for `/boxes` holds ext4's `lost+found` at its
    // root, which `tests/disk_quota.rs` found charged as a box of 1 MiB (SKEIN-1521).
    if !crate::util::valid_name(name) {
        return None;
    }
    let path = std::path::Path::new(root).join(name);
    // `<root>/*/` is directories only — the glob does not match plain files.
    if !path.is_dir() {
        return None;
    }
    const MIB: u64 = 1024 * 1024;
    // The box's project quota when its filesystem keeps one, the walk otherwise (SKEIN-1521).
    let bytes = super::quota::box_bytes(&path).unwrap_or_else(|| tree_bytes(&path, on_disk));
    Some(bytes.div_ceil(MIB))
}

/// `du -s` over one directory, in bytes: every rule in [`local_disk_usage`]'s doc, applied once.
///
/// Its own function because [`substrate_strays`] has to size a directory too, and a second walk
/// written beside this one is a second set of answers to "how big is that" — the disagreement
/// `local_disk_usage`'s doc argues against, in the one place a reader compares two figures skein
/// printed on the same page.
///
/// `on_disk` is the device the walk must stay on (`du -x`); `None` skips that filter, for a caller
/// that could not stat its own root.
pub(super) fn tree_bytes(path: &std::path::Path, on_disk: Option<u64>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    // The directory's own blocks count too — `du -s <dir>` includes the directory it was pointed
    // at, not only what is under it. Verified against `du -sx --block-size=512` on a fixture tree;
    // without this every box reads one directory short.
    let mut bytes: u64 = 0;
    let mut seen: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    if let Ok(meta) = std::fs::metadata(path) {
        seen.insert((meta.dev(), meta.ino()));
        bytes += meta.blocks() * 512;
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // Unreadable is skipped, never fatal.
        let Ok(kids) = std::fs::read_dir(&dir) else {
            continue;
        };
        for kid in kids.flatten() {
            // `DirEntry::metadata` does not traverse a symlink, which is the behaviour wanted
            // here: `du` does not follow them either, and following one out of the tree would
            // count another box's bytes against this one.
            let Ok(meta) = kid.metadata() else {
                continue;
            };
            if on_disk.is_some_and(|dev| meta.dev() != dev) {
                continue; // `-x`
            }
            if !seen.insert((meta.dev(), meta.ino())) {
                continue; // a hardlink already counted
            }
            bytes += meta.blocks() * 512;
            if meta.is_dir() {
                stack.push(kid.path());
            }
        }
    }
    bytes
}

/// What removing the directory `path` would free, in bytes: [`tree_bytes`]' walk, except that a
/// file with more links than the walk finds inside `path` counts nothing.
///
/// Its own figure because the two questions differ once a file is linked from outside the item. A
/// worktree's `node_modules` is pnpm's store, hard linked (the store is the box's own, beside its
/// checkout, so that it can link): `tree_bytes` reads 0.85 GB there, and removing it frees almost
/// none of that, since every block is still held by the store's link. So a file counts only when
/// all of its links, as many as its `nlink` says, are inside `path`. A box's charged total is
/// still [`tree_bytes`] over the whole box directory, which holds the store too and so counts each
/// file once: right as it is.
pub(super) fn freed_bytes(path: &std::path::Path, on_disk: Option<u64>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut bytes: u64 = 0;
    // Each file with more than one link, by (device, inode): its blocks, its link count, and how
    // many of its links the walk has met.
    let mut shared: std::collections::HashMap<(u64, u64), (u64, u64, u64)> = Default::default();
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        bytes += meta.blocks() * 512;
    }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(kids) = std::fs::read_dir(&dir) else {
            continue;
        };
        for kid in kids.flatten() {
            let Ok(meta) = kid.metadata() else {
                continue;
            };
            if on_disk.is_some_and(|dev| meta.dev() != dev) {
                continue;
            }
            if meta.is_dir() {
                // A directory's link count is its subdirectories', not other names for it.
                bytes += meta.blocks() * 512;
                stack.push(kid.path());
            } else if meta.nlink() <= 1 {
                bytes += meta.blocks() * 512;
            } else {
                let at = shared.entry((meta.dev(), meta.ino())).or_insert((
                    meta.blocks() * 512,
                    meta.nlink(),
                    0,
                ));
                at.2 += 1;
            }
        }
    }
    bytes
        + shared
            .values()
            .filter(|(_, links, met)| met >= links)
            .map(|(b, _, _)| b)
            .sum::<u64>()
}

// ──────────── the substrate: what skein installs beside the boxes, and what nobody claims ────────
//
// `<fleet root>/.skein` is the one entry in the fleet root that is not a box, and on 2026-09-05 it
// held **19.2 GB of build directories nothing in skein had made and nothing in skein would remove**
// — `target-phase3-agent`, `target-wave2b-queues` and four more, four days old, on a filesystem at
// 88%. The owner found them by asking what was using the disk.
//
// **They were not left by destroyed boxes**, which is what they look like. Four registers say so:
// no such name is in any `sandboxes.json`, in any `history.jsonl`, in `$SKEIN_HOME/places/`, or in
// `$SKEIN_HOME/boxes/`. And no ordinary box could have written them in the first place —
// `src/box-session.sh` puts every non-privileged box behind a cover and binds `.skein`
// back **read-only**, so the only box in this fleet that can write here is the one workshop box.
// They were made by agent lanes running inside it, each told by its own brief to set
// `CARGO_TARGET_DIR` to a path under `.skein`. `grep -rn CARGO_TARGET_DIR src/` still returns
// nothing: this is a convention with no owner, and skein is not adopting it — `.skein` is
// unwritable from the boxes such a variable would be for, and skein has no opinion about cargo.
//
// So what skein can say truthfully is not "this belonged to a box I destroyed". It is: **I know
// what I install here, I know which boxes exist, and this directory is neither.** That is what the
// two derivations below are, and both of them refuse rather than answer when they come up empty.
//
// **Nothing here deletes.** Reporting is the whole of it, and the command is the reader's to run —
// "inform and offer, never perform", which is the same rule `HealthCheck::destroys` already carries
// for the fixes `skein doctor` will not drive.

/// `<fleet root>/.skein` — the one entry in the fleet root that is not a box.
///
/// `bootstrap.sh` calls it `skein_dir`, and this is that name, so an install's two halves are
/// searchable as one thing. Not [`crate::substrate::substrate_dir`], which is the package-request
/// queue *inside* it.
pub fn skein_dir() -> String {
    format!("{}/.skein", fleet_root())
}

/// The directories skein itself makes directly under [`skein_dir`], **by asking the functions that
/// place them** rather than by keeping a list of their names here.
///
/// A list would be the shape SKEIN-647 was bought with: it goes stale silently, and a rename would
/// turn one of skein's own directories into something this file offers to delete. Asked this way, a
/// rename moves the answer with it, because the function IS the definition.
///
/// **Directories only, and that is what makes the derivation complete rather than merely long.**
/// Every one of them is placed by a function above or in a module `fleet` already depends on;
/// every other name directly in `.skein` is a *file* (`box-session.sh`, `skein-server`,
/// `server.door`, `skein-home`), and `substrate_strays` never looks at files. A name under one of
/// them is not in this question at all — `server.tmux` stopped being asked about here when it
/// moved under `private/` (SKEIN-529), the same way the tokens already had. That matters for more
/// than tidiness: a
/// live fleet carries `.skein/fleet-agent.py` and `.skein/fleet-agent.token`, and offering to delete
/// a credential to save 64 bytes would be the worst version of this feature; the token is removed
/// at server start instead, by name (`remove_dead_agent_token`, SKEIN-2014). `substrate_names_the_code_spells_are_all_accounted_for` is the guard
/// that keeps the split honest when another directory is added.
fn installed_substrate_dirs() -> std::collections::BTreeSet<String> {
    let dirs = [
        fleet_private_dir(),
        skein_source_path(),
        skein_toolchain_path(),
        crate::substrate::substrate_dir(),
        // The fleet's Playwright browsers (SKEIN-1341).
        super::browsers::store_dir(),
        // The fleet's agent CLI and Rust toolchain versions (SKEIN-1372).
        super::depot::depot_dir(),
        crate::gitgate::gitgate_dir(),
        // Each build of skein, and the two links that name the current and previous one
        // (SKEIN-1557). The links resolve to directories, so they are listed here too: missed, a
        // sweep would offer to remove the link the doorway starts the cockpit through.
        releases_dir(),
        current_release_link(),
        previous_release_link(),
        // A box's questions for its owner (SKEIN-1061), the third request queue.
        crate::asks::asks_dir(),
        // Every box's outbox (SKEIN-1517).
        crate::outbox::outbox_dir(),
        // What every box reports about itself (SKEIN-1896).
        crate::reports::reports_dir(),
        // A box's heavy jobs (SKEIN-1388), the fourth request queue.
        crate::jobs::jobs_dir(),
        // A box's port claims (SKEIN-1880), the fifth.
        crate::ports::ports_dir(),
        // A box's claims on shared files (SKEIN-1873), the sixth.
        crate::claims::claims_dir(),
        // skein's box plugin, installed beside the launcher (SKEIN-1056), and its turn-state
        // variant (SKEIN-1062).
        crate::runtime::plugin_dir(),
        crate::runtime::turn_state_plugin_dir(),
        // `detached/<session>.sh` is a script named for a session, so the session is a placeholder
        // and only its parent is the directory skein makes.
        detached_script_path(&Name::new("any").expect("a placeholder session name"))
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_default(),
    ];
    dirs.iter()
        .filter_map(|p| p.rsplit('/').next())
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect()
}

/// Every name that could belong to a box right now, from **two** registers rather than one.
///
/// The fleet root's own directories are the first: a box's tree is `<root>/<name>`
/// ([`box_root`]), and `sandbox::destroy_script` removes it with `rm -rf`, so a directory here is a
/// box that has not been destroyed. `$SKEIN_HOME/places/` is the second: skein writes a placement
/// record when it starts a box and `forget_place` removes it when it destroys one.
///
/// Both, because the cost of the two failures is not the same. Missing a name means a directory
/// belonging to a live box is called unattributed and somebody is offered a command that would
/// delete work; carrying a name that is no longer a box means one stray goes unreported and 4 GB
/// stays on the disk. The first is the failure worth two reads.
///
/// **And `Err` when either register could not be read** (SKEIN-360), since a register that could not
/// be read is a list of names missing, which is the expensive failure above. Both used to flatten a
/// listing error to no entries. A placement record that is there and could not be parsed still
/// names its box, so it counts as one. An absent fleet root or `places` is no names from that half,
/// which is a fact rather than a failure.
///
/// **An empty directory is not a box** (SKEIN-1242), unless a start of that name is running now.
/// The launcher makes a box's root and its `tree` in one `mkdir -p`, and `destroy_script` removes
/// the root whole, so an empty `<root>/<name>` is neither a box nor one being made: it is what
/// something left after the box went. Counted as live, it pinned a departed name for good —
/// [`forget_departed_box`] refused it at every destroy, a create of the name was turned away as
/// taken, and the name's build output under `.skein` was credited to a box that was not there. The
/// start that is running is the one moment an empty root is a box on its way, so it keeps the name.
/// A root whose contents cannot be listed is counted, which is the cheap direction above.
pub(super) fn live_box_names() -> Result<std::collections::BTreeSet<String>, String> {
    let root = fleet_root();
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries.collect::<Result<Vec<_>, _>>(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
    .map_err(|e| format!("listing {root}: {e}"))?;
    let mut names: std::collections::BTreeSet<String> = entries
        .into_iter()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        // Only a name a box can have (`util::valid_name`): `.skein` is the substrate itself,
        // and a `/boxes` that is a volume of its own holds ext4's `lost+found`, which is root's
        // and unlistable, so `holds_a_box` below would call it live. Nothing dropped here can be
        // a box, and that is load-bearing: `substrate_strays` subtracts this list to decide what
        // under `.skein` is unattributed, and a live box missing from it gets its own build
        // output offered to the owner under an `rm -rf`.
        .filter(|name| crate::util::valid_name(name))
        .filter(|name| holds_a_box(&std::path::Path::new(&root).join(name), name))
        .collect();
    let placed = crate::place::placed_boxes(&fleet_sandbox())?;
    names.extend(placed.names().map(Name::to_string));
    Ok(names)
}

/// Whether a directory under the fleet root holds a box, for [`live_box_names`]: anything in it, or
/// a start of the name running now. One that cannot be listed holds one.
fn holds_a_box(dir: &std::path::Path, name: &str) -> bool {
    let empty = std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none());
    !empty || start_in_progress(name)
}

/// A directory in the substrate that skein does not install and no box accounts for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stray {
    pub name: String,
    /// What [`tree_bytes`] makes of it — the same walk the per-box figures come from.
    pub bytes: u64,
}

/// Directories in [`skein_dir`] that skein did not install and no live box accounts for.
///
/// **`Err` rather than an empty answer whenever a derivation came up empty**, and that is the whole
/// discipline of this function. A sweep that reports zero because it recognised nothing is
/// indistinguishable from a sweep that reports zero because there is nothing — that is SKEIN-647,
/// where a hardcoded alternation of fixture names answered `0` on a box carrying 195 matching
/// processes and nobody could tell. There are three ways to come up empty here and each says so:
/// no `.skein` at all, no installed directory recognised, no box name found.
///
/// A directory whose name *mentions* a live box is credited to it and left alone, mention being
/// deliberately loose: the convention that made the strays spells `target-<name>`, but matching
/// `target-` here would be the hardcoded list again, in the other direction and with a rename's
/// worth of silence behind it. A loose match errs towards saying nothing, and that is the safe
/// direction — an unreported stray costs 4 GB, while a live box's build in a `rm -rf` costs its
/// work.
///
/// Biggest first, because the only reason anybody runs this is that a disk is full.
pub fn substrate_strays() -> Result<Vec<Stray>, String> {
    let dir = skein_dir();
    let installed = installed_substrate_dirs();
    if installed.is_empty() {
        return Err(format!(
            "skein could not work out which directories under {dir} are its own, so it will not \
             guess which are not — refusing rather than reporting that nothing is stranded"
        ));
    }
    let live = live_box_names().map_err(|why| {
        format!(
            "skein could not read which boxes exist ({why}), so every directory under {dir} could \
             read as belonging to nobody. Refusing rather than reporting that as an answer"
        )
    })?;
    if live.is_empty() {
        return Err(format!(
            "skein can see no boxes at all — neither a directory in {root} nor a placement record \
             in {places} — so every directory under {dir} would read as belonging to nobody. \
             Refusing rather than reporting that as an answer",
            root = fleet_root(),
            places = crate::state::places::dir(&skein_home()).display(),
        ));
    }
    use std::os::unix::fs::MetadataExt;
    let entries = std::fs::read_dir(&dir)
        .map_err(|e| format!("{dir} could not be listed, so nothing can be said about it: {e}"))?;
    let on_disk = std::fs::metadata(&dir).map(|m| m.dev()).ok();
    let mut strays: Vec<Stray> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let mine = installed.contains(&name);
            let a_box = live.iter().any(|b| name.contains(b.as_str()));
            (!mine && !a_box).then(|| Stray {
                bytes: tree_bytes(&entry.path(), on_disk),
                name,
            })
        })
        .collect();
    strays.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    Ok(strays)
}

/// What skein keeps about one box **outside the box's own tree**, in the order it must be removed.
///
/// `sandbox::destroy_script` runs `rm -rf <fleet root>/<box>` and `sandbox::forget_box_files` drops
/// the box's live files in the store. Neither reaches any of these, because none of them is
/// under either path. They are the box's rows of [`crate::state::belongs`] that a delete takes, and
/// what each is:
///
/// * [`box_declared`] — `privileged`, `disk`, `identity`. **First on the list, and the
///   reason this function exists.** These are not bytes on a disk, they are skein's *decisions*
///   about a box, and a name is all that binds them to one: a box re-created under a destroyed
///   box's name read `privileged` and came up as the workshop box — every isolation bind skipped
///   and the fleet agent's token readable — because a file four directories away still said `1`.
///   It goes first so a drop-box that will not delete cannot leave it behind.
/// * the box's **`git-tokens/`** (SKEIN-1242): the credentials the host minted for it, one per
///   repository. Nothing reads them once the box is gone, and on the owner's fleet seven departed
///   boxes still held theirs — live tokens for repositories no box served.
/// * what the box was **told and given as its own** ([`answers_to_box`]).
/// * the box's **outbox** ([`crate::outbox::box_outbox_dir`]) and skein's copies of what it filed
///   there ([`crate::outbox::copies_dir`], SKEIN-1517): a box re-created under the name would
///   otherwise find the old box's waiting questions in front of the owner as its own.
/// * the jobs, ports and claims **drop-boxes**, `requests/<box>/`, made by `skein box-start` outside
///   the box's mount namespace at every start (`fleet::binds::make_drop_boxes`) and bound
///   read-write into that box alone, and the substrate and gitgate drop-boxes a box started before
///   its outbox was given. The asks drop-box is not here: skein reads none, and the server's start
///   removes every departed box's ([`sweep_departed_ask_drop_boxes`]).
/// * the box's **reports** ([`crate::reports::box_reports_dir`], SKEIN-1896), the one other
///   directory the launcher binds writable into it alone.
///
/// **The rest of [`crate::state::boxes::of_box`] is deliberately kept**: it holds the box's
/// conversation, and `sandbox::forget_box_files`' own doc says that must outlive the box.
fn box_side_state(name: &Name) -> Vec<std::path::PathBuf> {
    kept_of(name, |on_delete| {
        matches!(on_delete, Deleted::Goes | Deleted::Cleared)
    })
}

/// Where skein keeps what a box was told and given, which a later box of the name would take as its
/// own: what was answered to its requests (to push to a repository, for a package, and its
/// questions), the inbox those answers were put in, the owner's answers to its permission prompts,
/// the owner's record of its standing rules, and the connection it was set to claim work through.
///
/// A new box has a new home, so it has marked nothing in the inbox as read and would be handed all of
/// it. The rules for every box of its repo, and for every box, are copied in again as it starts
/// ([`crate::box_rules::catch_up`]).
fn answers_to_box(name: &Name) -> Vec<std::path::PathBuf> {
    kept_of(name, |on_delete| on_delete == Deleted::Cleared)
}

/// The paths of box `name` whose [`Deleted`] is one `which` takes, in the table's order.
fn kept_of(name: &Name, which: impl Fn(Deleted) -> bool) -> Vec<std::path::PathBuf> {
    let root = std::path::PathBuf::from(fleet_root());
    belongs::of(belongs::Whose::Box)
        .filter(|part| which(part.on_delete))
        .map(|part| crate::state::belongs::at(&skein_home(), &root, part, name))
        .collect()
}

/// Remove a file, or a directory and all in it; a link is removed and not followed.
fn remove_kept(at: &std::path::Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(at)?.is_dir() {
        true => std::fs::remove_dir_all(at),
        false => std::fs::remove_file(at),
    }
}

/// A box is being made under `name`, which no box has now: it begins with nothing an earlier box of
/// the name was told or given ([`answers_to_box`]), and with a making of its own, so no earlier grant
/// is its ([`crate::state::access::is_for_this_box`]). Whatever the destroy of the earlier one left.
/// The earlier one's conversation stays, which is kept past its box on purpose ([`box_side_state`]).
pub(super) fn begin_new_box(name: &Name) -> Result<(), String> {
    for dir in answers_to_box(name) {
        match remove_kept(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "an earlier box called {name} left {}, which could not be removed ({e}), so \
                     skein made no box. Remove it, or pick another name",
                    dir.display()
                ))
            }
            _ => {}
        }
    }
    // Nor put aside in the Inbox before it has finished once. One that cannot be forgotten hides at
    // most one finish, which is no reason to make no box.
    let _ = crate::seen::forget(name);
    crate::state::declared::mark_made(&skein_home(), name)
}

/// Forget what skein decided about a box that is gone, and the drop-boxes the launcher made for it.
///
/// Called by `sandbox::destroy_box_inner` once a teardown has succeeded. What it removes is
/// [`box_side_state`]; what it is *for* is the first entry of that list, and the property is worth
/// stating as the thing that can be checked: **a box created with a destroyed box's name inherits
/// none of the destroyed box's answers.** Removing the directories is only how that is achieved.
///
/// **Whether the box is gone is [`live_box_names`]'s answer, and not a second one written here.**
/// That function is the one [`substrate_strays`] already subtracts to decide what under `.skein`
/// belongs to nobody, it reads two registers rather than one, and it errs towards calling a box
/// live — which is the direction that matters here for the same reason it matters there. The two
/// failures are not the same size: refusing to sweep a box that is really gone leaves a stale
/// `privileged` for a name nothing is using yet, and sweeping a box that is really live silently
/// takes away its git scope, its disk allowance and who it commits as, in the middle of its work.
/// So a name the definition still accounts for is refused, said out loud, and left alone.
///
/// Every directory is attempted even when an earlier one fails, because they are independent and
/// the first is the one with teeth.
///
/// **The box's start records go too** (SKEIN-760): `starts/<box>.err`, `.step`, and a `.starting`
/// whose process is gone, through [`forget_failed_start`]. Only a start that worked cleared them
/// before this, so a box destroyed after a failed start handed that failure — its reason, its step
/// and its row on the board — to the next box created with its name. A start of the name running
/// now is a new box on its way, and its records are its own, so they are left alone.
///
/// **And its write grants**, out of the one file every box's are in. A file that cannot be read is
/// said with the rest and left as it is. **And that its owner put its finish aside in the Inbox**
/// (SKEIN-2103), which would hide a later box of the name that finished without a message.
pub fn forget_departed_box(name: &str) -> Result<Vec<String>, String> {
    let Some(checked) = Name::new(name) else {
        return Err(format!("unusable box name {name:?}"));
    };
    let live = live_box_names().map_err(|why| {
        format!(
            "skein could not read which boxes exist ({why}), so it cannot tell whether {name} is \
             gone. What it decided about {name} is left alone until it can."
        )
    })?;
    if live.contains(name) {
        return Err(format!(
            "{name} still reads as a live box — a directory under {root}, or a placement record in \
             {places} — so what skein has decided about it is left alone. A name that can still \
             come back has to keep its answers; one that cannot must not.",
            root = fleet_root(),
            places = crate::state::places::dir(&skein_home()).display(),
        ));
    }
    let mut gone = Vec::new();
    let mut trouble = Vec::new();
    for dir in box_side_state(&checked) {
        match remove_kept(&dir) {
            Ok(()) => gone.push(dir.display().to_string()),
            // Never made, or already swept. Both are the state this is trying to reach.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => trouble.push(format!("{} could not be removed: {e}", dir.display())),
        }
    }
    let grants = crate::state::access::grants_path(&skein_home());
    match crate::state::access::remove_grants(&grants, |given_to| given_to == name) {
        Ok(0) => {}
        Ok(n) => gone.push(format!("{n} write grant(s) in {}", grants.display())),
        Err(why) => trouble.push(format!(
            "its write grants in {} could not be removed: {why}",
            grants.display()
        )),
    }
    match crate::seen::forget(name) {
        Ok(false) => {}
        Ok(true) => gone.push("its place among the finished boxes put aside".into()),
        Err(why) => trouble.push(format!(
            "that it was put aside in the Inbox could not be forgotten: {why}"
        )),
    }
    if !start_in_progress(name) {
        if let Err(why) = forget_failed_start(name) {
            trouble.push(why);
        }
    }
    match trouble.is_empty() {
        true => Ok(gone),
        false => Err(trouble.join("; ")),
    }
}

/// [`substrate_strays`] as a line to put in front of a person, or `None` when there is nothing to
/// say.
///
/// The command is spelled out and **not run**. Every path in it is shell-quoted: the fleet root
/// comes from `$SKEIN_FLEET_ROOT`, an operator sets it, and this string is meant to be pasted into a
/// shell.
pub fn stray_advice(strays: &[Stray]) -> Option<String> {
    if strays.is_empty() {
        return None;
    }
    let dir = skein_dir();
    let gib = |bytes: u64| format!("{:.1}G", bytes as f64 / (1024.0 * 1024.0 * 1024.0));
    let named = strays
        .iter()
        .map(|s| format!("{} ({})", s.name, gib(s.bytes)))
        .collect::<Vec<_>>()
        .join(", ");
    let total: u64 = strays.iter().map(|s| s.bytes).sum();
    let paths = strays
        .iter()
        .map(|s| sh_quote(&format!("{dir}/{}", s.name)))
        .collect::<Vec<_>>()
        .join(" ");
    let subject = match strays.len() {
        1 => "1 directory".to_string(),
        n => format!("{n} directories"),
    };
    let verb = match strays.len() {
        1 => "is",
        _ => "are",
    };
    Some(format!(
        "{subject} in {dir} — {named}, {total} in all — {verb} neither skein's own nor any box's. \
         skein did not create them and does not remove them; if they are yours to delete:\n\
         \x20   rm -rf {paths}",
        total = gib(total),
    ))
}

// ──────── build output inside a live box, for a source tree that is no longer there ───────────
//
// [`substrate_strays`] above answers "what under `.skein` belongs to nobody", and on the fleet this
// was measured against it correctly answers **nothing**: the 19.2 GB it was written for was cleared
// by hand on 2026-09-09 and no box has put anything there since. The bytes moved rather than went
// away. 30.5 GiB of cargo build output now sits *inside* live boxes, under `<fleet root>/<box>/`,
// where `substrate_strays` never looks and where every existing figure counts it as the box's own
// and therefore as wanted.
//
// Most of it is wanted. The part that is not is build output for a **worktree that has been
// removed** — an agent lane makes `<box>/wt-1140`, points a build at `<box>/target-wt1140`, the
// lane ends and the worktree goes, and the build directory stays because nothing ever connected
// the two. One such directory was 5.88 GiB, twelve days old, on a filesystem that hit 100% three
// times in a day.
//
// **The connection nothing had is written down in the build output itself.** Cargo emits a `.d`
// file beside every artefact — ordinary `make` syntax, the outputs before the colon and every
// source file after it — and the sources are spelled as the absolute paths of the tree the build
// ran against. So a build directory *states* which tree it is for, and whether that tree is on
// disk is a question with an answer.
//
// That is the whole of the evidence, and it is deliberately not any of these:
//
// * **not the name.** `target-wt1140` and `target-private` sit side by side in one box, the same
//   twelve days old, one 5.88 GiB and dead and one 3.99 GiB and live. Nothing about either name
//   says which. A lane's cleanup deleted live fixtures by matching names on the day this was
//   written; matching `target-` here would be the same mistake with `rm -rf` behind it.
// * **not the age.** Both of those were last written on the same day.
// * **not cargo's `.fingerprint` directory**, which looks like a register of what the next build
//   will reuse and is not: cargo writes one per generation and removes none, so slate-One's 2,657
//   fingerprints cover 6,762 artefacts including every superseded one. Measured before it was
//   believed, which is why it is written down here rather than tried again.
//
// A build directory is found the same way — by asking cargo rather than by matching a name.
// `.rustc_info.json` is written by cargo into the root of a target directory and nowhere else, so
// a directory carrying one is a target directory whatever it is called, and a directory called
// `target-anything` without one is not examined at all.
//
// **Nothing here deletes**, the same as everything above it: the `rm -rf` is spelled out for a
// reader who can see the evidence beside it, and skein does not run it.

/// Cargo's own marker file, written into the root of a target directory and nowhere else.
///
/// Named once because it is the definition of "this is a build directory" that this file uses in
/// place of a name match.
pub(super) const CARGO_TARGET_MARKER: &str = ".rustc_info.json";

/// A build directory inside a live box, and the source tree its own dependency files name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrphanedBuild {
    /// The build directory itself, absolute.
    pub path: String,
    /// What [`tree_bytes`] makes of it — the same walk every other figure here comes from.
    pub bytes: u64,
    /// The source tree its `.d` files name, which is **not on disk**. This is the evidence, and it
    /// is carried rather than recomputed so that whatever prints the report prints the reason.
    pub built_from: String,
    /// How many of its dependency-file references name [`built_from`]…
    pub naming: usize,
    /// …out of this many that name anything inside the box at all. The rest name other trees that
    /// are gone too: a build directory that names a tree on disk is not reported.
    pub of: usize,
}

/// The most of one `.d` file that is read, far past any cargo writes: the box could write it.
pub(super) const DEP_FILE_CAP: u64 = 16 << 20;

/// The source trees a build directory's `.d` files name, and how many references each one has.
///
/// A `.d` file is `make` syntax — `<output>: <source> <source> …` — and the sources cargo writes
/// for a path-dependency are absolute. Only paths under `inside` are counted, because a reference
/// to the shared toolchain says nothing about which tree this build was for; and each is reduced to
/// its first component under `inside`, which is the worktree, not the file.
///
/// **A path inside the build directory itself is dropped**: an output, or a source a build script
/// wrote there. The tree the build directory lives in is counted like any other, and is there, so a
/// `<box>/tree/target` built from `<box>/tree` names a tree in use.
fn build_sources(
    build: &std::path::Path,
    inside: &std::path::Path,
) -> std::collections::BTreeMap<String, usize> {
    let mut counts: std::collections::BTreeMap<String, usize> = Default::default();
    let mut stack = vec![build.to_path_buf()];
    let prefix = format!("{}/", inside.display());
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for kid in entries.flatten() {
            let path = kid.path();
            // The kid's own type: the box writes this directory, and a link in it is not walked.
            if kid.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("d") {
                continue;
            }
            let Ok(text) = crate::boxfile::read_text(&path, DEP_FILE_CAP) else {
                continue;
            };
            for word in text.split([' ', '\t', '\n', '\r']) {
                let word = word.trim_end_matches(':');
                let Some(rest) = word.strip_prefix(&prefix) else {
                    continue;
                };
                if std::path::Path::new(word).starts_with(build) {
                    continue; // the build directory's own output
                }
                let Some(first) = rest.split('/').next().filter(|s| !s.is_empty()) else {
                    continue;
                };
                *counts.entry(format!("{prefix}{first}")).or_default() += 1;
            }
        }
    }
    counts
}

/// Build directories inside live boxes whose dependency files name source trees that are all gone.
/// One that also names a tree still on disk is that tree's build output too, and is not offered.
///
/// **`Err` rather than an empty answer whenever a derivation came up empty**, which is
/// [`substrate_strays`]'s discipline and is here for the same reason: a sweep that reports nothing
/// because it recognised nothing reads exactly like a sweep that reports nothing because there is
/// nothing (SKEIN-647). There is one way to come up empty here — no box at all — and it says so.
///
/// Note what is *not* a refusal: a box with no build directory, and a build directory whose `.d`
/// files name no tree, are both simply silent. Neither is a failed derivation — there is genuinely
/// nothing to say — and a build directory skein cannot explain is one it must not offer to delete.
///
/// Biggest first, because the only reason anybody runs this is that a disk is full.
pub fn orphaned_builds() -> Result<Vec<OrphanedBuild>, String> {
    let root = fleet_root();
    let live = live_box_names().map_err(|why| {
        format!(
            "skein could not read which boxes exist ({why}), so it cannot say whose build output \
             anything is. Refusing rather than offering any of it"
        )
    })?;
    if live.is_empty() {
        return Err(format!(
            "skein can see no boxes at all — neither a directory in {root} nor a placement record \
             in {places} — so it cannot say whose build output anything is. Refusing rather than \
             reporting that nothing is stranded",
            places = crate::state::places::dir(&skein_home()).display(),
        ));
    }
    use std::os::unix::fs::MetadataExt;
    let mut stranded = Vec::new();
    for name in &live {
        let box_dir = std::path::Path::new(&root).join(name);
        if !box_dir.is_dir() {
            continue; // a placement record for a box whose tree is not here
        }
        let on_disk = std::fs::metadata(&box_dir).map(|m| m.dev()).ok();
        // Bounded at four levels: a box holds whole checkouts of other people's repositories, and
        // this walk is on the path of a disk check, not of a build.
        let builds = on_disk.map_or_else(Vec::new, |dev| cargo_targets(&box_dir, dev, 4));
        for build in builds {
            let sources = build_sources(&build, &box_dir);
            let of: usize = sources.values().sum();
            // A tree skein cannot look at is not known to be gone.
            let gone = |tree: &String| matches!(std::path::Path::new(tree).try_exists(), Ok(false));
            if !sources.keys().all(gone) {
                continue;
            }
            let Some((tree, naming)) = sources.iter().max_by_key(|(_, naming)| **naming) else {
                continue;
            };
            stranded.push(OrphanedBuild {
                bytes: tree_bytes(&build, on_disk),
                path: build.display().to_string(),
                built_from: tree.clone(),
                naming: *naming,
                of,
            });
        }
    }
    stranded.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    Ok(stranded)
}

/// [`orphaned_builds`] as a line to put in front of a person, or `None` when there is nothing to
/// say.
///
/// The evidence is in the sentence and not only in the struct: a reader is told which tree the
/// build was for, that it is not on disk, and how much of the directory says so — because
/// `naming` short of `of` means the directory was built from other trees too, all of them gone.
///
/// The command is spelled out and **not run**, and every path in it is shell-quoted: the fleet
/// root comes from `$SKEIN_FLEET_ROOT`, an operator sets it, and this string is meant to be
/// pasted into a shell.
pub fn orphaned_build_advice(builds: &[OrphanedBuild]) -> Option<String> {
    if builds.is_empty() {
        return None;
    }
    let gib = |bytes: u64| format!("{:.1}G", bytes as f64 / (1024.0 * 1024.0 * 1024.0));
    let total: u64 = builds.iter().map(|b| b.bytes).sum();
    let lines = builds
        .iter()
        .map(|b| {
            format!(
                "\x20   {} ({}) was built from {}, which is not on disk — {} of its {} source \
                 references name it",
                b.path,
                gib(b.bytes),
                b.built_from,
                b.naming,
                b.of,
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let paths = builds
        .iter()
        .map(|b| sh_quote(&b.path))
        .collect::<Vec<_>>()
        .join(" ");
    let subject = match builds.len() {
        1 => "1 build directory".to_string(),
        n => format!("{n} build directories"),
    };
    let verb = match builds.len() {
        1 => "names a source tree",
        _ => "name source trees",
    };
    Some(format!(
        "{subject} in the fleet {verb} that is no longer there, {total} in all:\n{lines}\n\
         skein did not create them and does not remove them; if they are yours to delete:\n\
         \x20   rm -rf {paths}",
        total = gib(total),
    ))
}

// ─────────── compiler output cargo has superseded, where the only handle is its age ────────────
//
// The two sweeps above can each PROVE what they name is dead: a directory under `.skein` that is
// neither skein's own nor any live box's, and a build directory whose own dependency files name a
// tree that is not on disk. This one cannot, and saying so is half of what it is for.
//
// Cargo never garbage-collects. Rebuild a crate under a changed feature set or a new compiler and
// the old `.rlib`, `.rmeta` and binary stay beside the new ones under a different `-<16 hex>`
// metadata hash, for ever. Nothing in either file says which generation the next build will use.
// **Cargo's own `.fingerprint` register does not answer it either**, which the comment above
// records having measured rather than assumed: one fingerprint directory per generation and none
// removed, so every superseded artefact resolves to a live fingerprint and a derivation built on
// them reports nothing dead at all. A superseded generation is also genuinely reusable — check the
// old branch back out and cargo links it rather than rebuilding.
//
// So the only handle left is **how long since anything read or wrote the file**, which is what
// `cargo-sweep` uses and what every other rule in this module argues against — "a directory being
// old is not on its own evidence of death". It is admitted here, and only here, because of what
// being wrong costs: the artefact is regenerated from source nobody touched, so the price of
// deleting a generation that was still wanted is a **slower rebuild and never lost work**. That is
// the whole of the argument, and it does not transfer to anything else this module names.
//
// Two rules keep the admission narrow, and both are the lesson of the lanes that deleted live
// fixtures by matching names:
//
// * **Age only ever qualifies output cargo has already claimed.** The walk starts at a directory
//   carrying [`CARGO_TARGET_MARKER`] and never anywhere else, so a twelve-day-old directory called
//   `target-notes` that cargo did not make is not examined, not counted and not offered. Age is
//   never the thing that selects.
// * **Whole days, counted as `find -mtime +N` counts them.** The figure skein reports and the
//   command it prints have to name the same files, or a reader checks the second against the first
//   and finds skein wrong about its own offer.
//
// **Nothing here deletes**, the same as everything above it.

/// A build directory inside a live box, and how much of it nothing has touched lately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleBuild {
    /// The build directory itself, absolute.
    pub path: String,
    /// Bytes held by regular files older than the threshold — what the offer would reclaim, and
    /// **not** the directory's size. The two differ by everything a build has touched since.
    pub bytes: u64,
    /// How many such files.
    pub files: usize,
    /// What [`tree_bytes`] makes of the whole directory, carried so the report can say what share
    /// of a live build this is. A directory that is 99% stale and one that is 4% stale are
    /// different decisions and a reader should not have to go and measure to tell them apart.
    pub of: u64,
    /// The age of the oldest qualifying file, in whole days. The evidence, such as it is: `6` on a
    /// five-day threshold is a rounding, `12` is a fortnight nobody has been near.
    pub oldest_days: u64,
}

/// Build directories inside live boxes holding compiler output nothing has touched in
/// `older_than_days` whole days.
///
/// **`Err` rather than an empty answer whenever a derivation came up empty**, which is
/// [`substrate_strays`]' and [`orphaned_builds`]' discipline and is here for the same reason
/// (SKEIN-647). There are two ways to come up empty and each says so: no box at all, and a
/// threshold of zero — which would qualify every file skein can see, including the one cargo wrote
/// a second ago, and so is a refusal rather than an offer of everything.
///
/// Note what is *not* a refusal: a box with no build directory, and a build directory nothing is
/// old enough in, are both simply silent. There is genuinely nothing to say.
///
/// Biggest first, because the only reason anybody runs this is that a disk is full.
pub fn stale_builds(older_than_days: u32) -> Result<Vec<StaleBuild>, String> {
    let root = fleet_root();
    let live = live_box_names().map_err(|why| {
        format!(
            "skein could not read which boxes exist ({why}), so it cannot say whose build output \
             anything is. Refusing rather than offering any of it"
        )
    })?;
    if live.is_empty() {
        return Err(format!(
            "skein can see no boxes at all — neither a directory in {root} nor a placement record \
             in {places} — so it cannot say whose build output anything is. Refusing rather than \
             reporting that nothing is stale",
            places = crate::state::places::dir(&skein_home()).display(),
        ));
    }
    if older_than_days == 0 {
        return Err(
            "a threshold of zero days would qualify every compiler artefact in the fleet, \
             including the one cargo wrote a second ago. Refusing rather than offering the whole \
             of every build directory — set `stale_build_days` to the number of days you want, or \
             leave it at zero to have skein say nothing about age at all"
                .to_string(),
        );
    }
    use std::os::unix::fs::MetadataExt;
    let mut stale = Vec::new();
    for name in &live {
        let box_dir = std::path::Path::new(&root).join(name);
        if !box_dir.is_dir() {
            continue; // a placement record for a box whose tree is not here
        }
        let on_disk = std::fs::metadata(&box_dir).map(|m| m.dev()).ok();
        // Bounded at four levels: a box holds whole checkouts of other people's repositories, and
        // this walk is on the path of a disk check, not of a build.
        let builds = on_disk.map_or_else(Vec::new, |dev| cargo_targets(&box_dir, dev, 4));
        for build in builds {
            let (bytes, files, oldest_days) = untouched_for(&build, on_disk, older_than_days);
            if files == 0 {
                continue;
            }
            stale.push(StaleBuild {
                of: tree_bytes(&build, on_disk),
                path: build.display().to_string(),
                bytes,
                files,
                oldest_days,
            });
        }
    }
    stale.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    Ok(stale)
}

/// Bytes, count and greatest age of the regular files under `build` that nothing has written in
/// `days` whole days.
///
/// **Regular files only, because `find -type f -delete` is what the offer prints.** Counting a
/// directory's own blocks here would put bytes in the figure that the command would not reclaim,
/// and a reader who runs it and measures again would find skein had overstated the saving.
///
/// The walk is [`tree_bytes`]' — same device filter, same hardlink set, same silence on an
/// unreadable directory — because a second walk written beside it is a second answer to "how big
/// is that".
///
/// A file whose mtime is in the *future* is age zero rather than a negative one: a clock that went
/// backwards must not make every artefact in the fleet eligible for deletion.
fn untouched_for(build: &std::path::Path, on_disk: Option<u64>, days: u32) -> (u64, usize, u64) {
    use std::os::unix::fs::MetadataExt;
    let now = std::time::SystemTime::now();
    let mut bytes = 0u64;
    let mut files = 0usize;
    let mut oldest = 0u64;
    let mut seen: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    if let Ok(meta) = std::fs::metadata(build) {
        seen.insert((meta.dev(), meta.ino()));
    }
    let mut stack = vec![build.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(kids) = std::fs::read_dir(&dir) else {
            continue;
        };
        for kid in kids.flatten() {
            let Ok(meta) = kid.metadata() else {
                continue;
            };
            if on_disk.is_some_and(|dev| meta.dev() != dev) {
                continue; // `-x`
            }
            if !seen.insert((meta.dev(), meta.ino())) {
                continue; // a hardlink already counted
            }
            if meta.is_dir() {
                stack.push(kid.path());
                continue;
            }
            if !meta.is_file() {
                continue; // `-type f`
            }
            let Ok(age) = meta.modified().and_then(|m| {
                now.duration_since(m)
                    .or(Ok(std::time::Duration::from_secs(0)))
            }) else {
                continue;
            };
            // Whole days, truncated — `find -mtime +N` discards the fraction too, and the figure
            // and the command have to name one set of files.
            let whole = age.as_secs() / 86_400;
            if whole <= u64::from(days) {
                continue;
            }
            bytes += meta.blocks() * 512;
            files += 1;
            oldest = oldest.max(whole);
        }
    }
    (bytes, files, oldest)
}

/// [`stale_builds`] as a line to put in front of a person, or `None` when there is nothing to say.
///
/// **The sentence says out loud that this evidence is the weak one**, and that is a requirement
/// rather than a courtesy. [`orphaned_build_advice`] above can tell a reader *why* a directory is
/// dead and invite them to check it; this one can only say that nothing has been near these files,
/// which is a fact about attention and not about need. A reader who cannot tell the two offers
/// apart will weigh them the same, and the whole reason an age is admissible here is that its
/// failure mode is cheap — so the failure mode is in the sentence.
///
/// The command is spelled out and **not run**, every path in it is shell-quoted, and its `-mtime`
/// carries the same number the figures were derived from.
pub fn stale_build_advice(builds: &[StaleBuild], older_than_days: u32) -> Option<String> {
    if builds.is_empty() || older_than_days == 0 {
        return None;
    }
    let gib = |bytes: u64| format!("{:.1}G", bytes as f64 / (1024.0 * 1024.0 * 1024.0));
    let total: u64 = builds.iter().map(|b| b.bytes).sum();
    let lines = builds
        .iter()
        .map(|b| {
            format!(
                "\x20   {} — {} of its {} in {} files nothing has written in {} days, the oldest \
                 {} days",
                b.path,
                gib(b.bytes),
                gib(b.of),
                b.files,
                older_than_days,
                b.oldest_days,
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let paths = builds
        .iter()
        .map(|b| sh_quote(&b.path))
        .collect::<Vec<_>>()
        .join(" ");
    let subject = match builds.len() {
        1 => "1 build directory".to_string(),
        n => format!("{n} build directories"),
    };
    Some(format!(
        "{subject} in the fleet holds {total} of compiler output nothing has touched in \
         {older_than_days} days, which cargo will never remove by itself:\n{lines}\n\
         This is age-based evidence and it is the weaker kind — nothing in these files says a \
         generation is dead, only that nothing has read or written one for {older_than_days} days, \
         so being wrong here costs a slower rebuild and never work. The threshold is yours: \
         `stale_build_days` in Settings, and 0 turns this off. skein does not run this:\n\
         \x20   find {paths} -mindepth 1 -type f -mtime +{older_than_days} -delete",
        total = gib(total),
    ))
}

/// `du` over every box, and the `|| true` is the entire point of this being its own function.
///
/// `du` exits nonzero if it could not read so much as one directory anywhere in the tree, while
/// still printing correct totals for everything it *could* read. `exec` treats a nonzero exit as a
/// failed call, so without this a single unreadable directory — in any box, at any depth — threw
/// away the disk figures for the whole fleet and every box reported nothing.
///
/// That is not hypothetical and not rare: boxes create unreadable directories in the course of
/// ordinary work (a test asserting behaviour on an unreadable store leaves one behind), and one is
/// enough. The failure was invisible for a long time because the row chip stays silent below 80% of
/// a box's allowance, so "no disk figure" and "nothing worth saying" looked identical.
///
/// Partial output is the right answer here. A total is worth having even when one subtree could not
/// be walked, and a `du` that printed nothing at all still parses to an empty map.
///
/// The root is quoted and the glob is not, which is the whole of the shape (FLEET-7). `fleet_root`
/// reads `$SKEIN_FLEET_ROOT`, which an operator sets, so this file treats it as untrusted. Raw
/// here, it was one interpolation of that value in a file that quotes every other.
/// **Test-only now** (SKEIN-576): `local_disk_usage` is what production walks, and this shell
/// form is the oracle it is checked against — the same `du -sxm <root>/*/` question, asked the
/// way a host used to ask it, so a walk that drifts from `du` fails rather than redefining the
/// answer.
#[cfg(test)]
fn disk_usage_script(root: &str) -> String {
    format!("du -sxm {}/*/ 2>/dev/null || true", sh_quote(root))
}

/// Turn `du -sxm` output into MiB per box. Separate so it can be tested against the real thing.
/// **Test-only now** (SKEIN-576), with [`disk_usage_script`], as half of that oracle.
#[cfg(test)]
fn parse_disk_usage(out: &str) -> std::collections::HashMap<String, u64> {
    out.lines()
        .filter_map(|line| {
            let (mb, path) = line.trim().split_once(char::is_whitespace)?;
            let name = path.trim().trim_end_matches('/').rsplit('/').next()?;
            Some((name.to_string(), mb.trim().parse().ok()?))
        })
        .collect()
}

// ──────── space a departed box leaves behind (SKEIN-1242) ─────────────────────────────────────────
//
// What skein keeps under `$SKEIN_HOME/boxes` outlives the box on purpose — the conversation is in
// there — so nothing removes it, and nothing said how much of it there was: measured on the owner's
// fleet at 2.3 GB of records for eight boxes long gone, and 16.2 GB of copies a resize took and
// never let go of. These say what is there and spell out the commands. None of them removes
// anything: what to keep of a box's past is the person's call. The one exception is
// [`sweep_departed_tokens`], and it takes only `git-tokens/`, which is no part of a box's past.

/// What skein still keeps under [`crate::state::boxes::root`] for a box that is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepartedRecord {
    pub name: String,
    /// The whole record, as [`tree_bytes`] walks it.
    pub bytes: u64,
    /// Whether it still holds a `git-tokens/`: credentials minted for a box nothing will run again.
    pub tokens: bool,
}

/// Every record under [`crate::state::boxes::root`] whose name [`live_box_names`] does not account for.
///
/// **`Err` rather than an empty answer when the live set could not be read or came back empty**,
/// [`substrate_strays`]' discipline: with no live names every record reads as departed, and the
/// offer would name a running box's conversation under a `rm -rf`. An absent `boxes/` is no
/// records, which is a fact.
///
/// Biggest first, because the only reason anybody runs this is that a disk is full.
pub fn departed_box_records() -> Result<Vec<DepartedRecord>, String> {
    let state = crate::state::boxes::root(&crate::config::skein_home());
    use std::os::unix::fs::MetadataExt;
    let on_disk = std::fs::metadata(&state).map(|m| m.dev()).ok();
    let mut departed: Vec<DepartedRecord> = departed_record_dirs()?
        .into_iter()
        .map(|(name, dir)| DepartedRecord {
            bytes: tree_bytes(&dir, on_disk),
            tokens: crate::state::access::tokens_dir(&dir).exists(),
            name,
        })
        .collect();
    departed.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    Ok(departed)
}

/// **The one test of which records are departed**, by name and directory, for
/// [`departed_box_records`] (what `skein doctor` lists) and [`sweep_departed_tokens`] (what
/// skein-server removes at start), so the two can never disagree about a box (SKEIN-1879).
/// [`departed_box_records`]' doc says why each refusal is there.
fn departed_record_dirs() -> Result<Vec<(String, std::path::PathBuf)>, String> {
    let state = crate::state::boxes::root(&crate::config::skein_home())
        .display()
        .to_string();
    let entries = match std::fs::read_dir(&state) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{state} could not be listed: {e}")),
    };
    let live = live_box_names()
        .map_err(|why| format!("skein could not read which boxes exist ({why})"))?;
    if live.is_empty() {
        return Err(format!(
            "skein can see no boxes at all, so every record in {state} would read as departed"
        ));
    }
    Ok(entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            (!name.starts_with('.') && !live.contains(&name)).then(|| (name, entry.path()))
        })
        .collect())
}

/// The name of every box that is gone and still has a record, as [`departed_record_dirs`] decides it,
/// for the server's start to queue the tracker tokens they left (`tracking::queue_departed_tokens`).
pub fn departed_box_names() -> Result<Vec<String>, String> {
    let mut names: Vec<String> = departed_record_dirs()?
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    names.sort();
    Ok(names)
}

/// **Remove `git-tokens/` from every departed box's record, and nothing else in it** (SKEIN-1879).
///
/// skein-server runs this once as it starts. A destroy has removed a box's tokens since SKEIN-1242
/// ([`box_side_state`]); boxes destroyed before that left theirs behind, live credentials for
/// repositories no box serves. Which records are departed is [`departed_record_dirs`]' answer, the
/// same one `skein doctor` lists, and its refusals hold here too: a live set that cannot be read,
/// or reads as empty, is an `Err` and nothing is removed. The rest of the record is the box's
/// conversation, which outlives the box on purpose.
///
/// One line per box, for the server's log: what was removed, or why it could not be. A failure is
/// a line and the sweep goes on to the next box.
pub fn sweep_departed_tokens() -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    for (name, dir) in departed_record_dirs()? {
        let tokens = crate::state::access::tokens_dir(&dir);
        // Not followed: a `git-tokens` that is a link is removed as the link.
        let removed = match std::fs::symlink_metadata(&tokens) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => Err(e),
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&tokens),
            Ok(_) => std::fs::remove_file(&tokens),
        };
        said.push(match removed {
            Ok(()) => format!("removed the git tokens of departed box {name}"),
            Err(e) => format!(
                "the git tokens of departed box {name} could not be removed ({}: {e}); they are \
                 tried again at the next start",
                tokens.display()
            ),
        });
    }
    Ok(said)
}

/// **Remove every departed box's old question drop-box, `asks/requests/<box>/`** (SKEIN-1513).
///
/// skein-server runs this as it starts. skein reads none of these: a box's questions, permission
/// prompts and rule asks go into its outbox (SKEIN-1517), and only a box plugin from before that
/// still makes `rule/` and `permission/` here, at each session start. So a departed box's directory
/// is nothing but residue, and a live box's is left for the start after the box is gone, which is
/// why a destroy no longer removes it ([`box_side_state`]). Which boxes are live is
/// [`live_box_names`]' answer, with [`departed_record_dirs`]' refusals: a live set that cannot be
/// read, or reads as empty, is an `Err` and nothing is removed.
///
/// One line per directory, for the server's log: what was removed, or why it could not be.
pub fn sweep_departed_ask_drop_boxes() -> Result<Vec<String>, String> {
    let requests = std::path::PathBuf::from(crate::asks::requests_dir());
    let entries = match std::fs::read_dir(&requests) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("listing {}: {e}", requests.display())),
        Ok(entries) => entries,
    };
    let live = live_box_names()
        .map_err(|why| format!("skein could not read which boxes exist ({why})"))?;
    if live.is_empty() {
        return Err(format!(
            "skein can see no boxes at all, so every drop-box in {} would read as departed",
            requests.display()
        ));
    }
    let mut said = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') || live.contains(&name) {
            continue;
        }
        let path = entry.path();
        // Not followed: a name that is a link is removed as the link.
        let removed = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) => Err(e),
        };
        said.push(match removed {
            Ok(()) => format!("removed the old question drop-box of departed box {name}"),
            Err(e) => format!(
                "the old question drop-box of departed box {name} could not be removed ({}: {e}); \
                 it is tried again at the next start",
                path.display()
            ),
        });
    }
    said.sort();
    Ok(said)
}

/// **Remove the write grants and the answers of boxes that are gone.**
///
/// skein-server runs this as it starts, for the boxes destroyed before a destroy removed them;
/// after that there is nothing for it to find. What a box was given cannot be put back without
/// asking the person again, so gone is read more strictly here than [`live_box_names`] reads it: a
/// name is kept when anything of a box is left under it, being a directory under the fleet root even
/// if empty, a placement in any sandbox even if it cannot be read, skein's decisions about it, a
/// launch record, or a start running now. If either register cannot be read, or no box can be seen
/// at all, nothing is removed.
///
/// One line per box or file, for the server's log.
pub fn sweep_departed_answers() -> Result<Vec<String>, String> {
    use crate::state::access;
    let mut said = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    let grants = crate::state::access::grants_path(&skein_home());
    match access::read_grants(&grants) {
        Ok(all) => names.extend(all.into_iter().map(|g| g.box_name)),
        Err(why) => said.push(format!(
            "the write grants of boxes that are gone could not be looked for ({why}); they are \
             looked for again at the next start"
        )),
    }
    for kind in ["gitgate", "substrate", "asks"] {
        let dir = crate::state::home::decisions_of(&skein_home(), kind, "");
        match std::fs::read_dir(&dir) {
            Ok(entries) => names.extend(
                entries
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .filter_map(|e| e.file_name().into_string().ok()),
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => said.push(format!("{} could not be listed: {e}", dir.display())),
        }
    }
    if names.is_empty() {
        return Ok(said);
    }
    let mut kept = live_box_names()
        .map_err(|why| format!("skein could not read which boxes exist ({why})"))?;
    if kept.is_empty() {
        return Err("skein can see no boxes at all, so every box would read as gone".into());
    }
    kept.extend(
        crate::place::place_records()?
            .into_iter()
            .map(|(name, _)| name.to_string()),
    );
    let root = std::path::PathBuf::from(fleet_root());
    let gone: Vec<Name> = names
        .iter()
        .filter(|name| !kept.contains(*name))
        .filter_map(|name| Name::new(name))
        .filter(|name| {
            [
                root.join(name.as_str()),
                box_declared(name),
                crate::repos::launch_spec_path(name),
            ]
            .iter()
            .all(|left| matches!(left.try_exists(), Ok(false)))
                && !start_in_progress(name)
        })
        .collect();
    for name in &gone {
        for dir in answers_to_box(name) {
            match remove_kept(&dir) {
                Ok(()) => said.push(format!("removed {}: {name} is gone", dir.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => said.push(format!(
                    "{} could not be removed ({e}), and {name} is gone; it is tried again at the \
                     next start",
                    dir.display()
                )),
            }
        }
    }
    let is_gone = |given_to: &str| gone.iter().any(|name| name.as_str() == given_to);
    match access::remove_grants(&grants, is_gone) {
        Ok(0) => {}
        Ok(n) => said.push(format!("removed {n} write grant(s) of boxes that are gone")),
        // Unreadable is said above.
        Err(why) if !said.iter().any(|line| line.contains(&why)) => said.push(why),
        Err(_) => {}
    }
    Ok(said)
}

/// A copy of a box a resize took, still under the box's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResizeBackup {
    pub path: String,
    pub bytes: u64,
}

/// Every `resize-*.tar` under a **live** box's record, biggest first.
///
/// A resize copied every box out before the sandbox was rebuilt, and a box that is running again
/// came back from its copy, so the copy is a second one. A departed box's copy is left to
/// [`departed_box_records`], which counts it inside the record — for a box that never came back,
/// the copy may be the box. `save-*.tar` is never named: a save is a copy somebody asked for.
pub fn resize_backups() -> Result<Vec<ResizeBackup>, String> {
    let live = live_box_names()
        .map_err(|why| format!("skein could not read which boxes exist ({why})"))?;
    let state = crate::state::boxes::root(&crate::config::skein_home());
    let mut backups = Vec::new();
    for name in &live {
        let Ok(entries) = std::fs::read_dir(state.join(name)) else {
            continue; // a live box with no record yet
        };
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if !(file.starts_with("resize-") && file.ends_with(".tar")) {
                continue;
            }
            let Some(meta) = entry.metadata().ok().filter(|m| m.is_file()) else {
                continue;
            };
            backups.push(ResizeBackup {
                path: entry.path().display().to_string(),
                bytes: meta.len(),
            });
        }
    }
    backups.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    Ok(backups)
}

/// What `docker system df` says about volumes no container uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerVolumes {
    /// Docker's own figure, as it printed it: `19.45GB (55%)`.
    pub reclaimable: String,
    pub total: u64,
    pub active: u64,
}

/// Docker's reading of its volumes, through `docker system df`. `Ok(None)` when it reports none.
pub fn docker_volumes(docker: super::unowned::Docker) -> Result<Option<DockerVolumes>, String> {
    let out = docker(&["system", "df", "--format", "{{json .}}"])?;
    for line in out.lines().filter(|l| !l.trim().is_empty()) {
        let v: serde_json::Value = serde_json::from_str(line)
            .map_err(|e| format!("`docker system df` printed a line this cannot read ({e})"))?;
        if v.get("Type").and_then(|t| t.as_str()) != Some("Local Volumes") {
            continue;
        }
        let count = |key: &str| {
            v.get(key)
                .and_then(|n| n.as_str())
                .and_then(|n| n.trim().parse().ok())
                .unwrap_or(0)
        };
        let reclaimable = v
            .get("Reclaimable")
            .and_then(|r| r.as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        return Ok(Some(DockerVolumes {
            total: count("TotalCount"),
            active: count("Active"),
            reclaimable,
        }));
    }
    Ok(None)
}

/// The real `docker system df`, bounded, for `skein doctor`.
pub fn read_docker_volumes() -> Result<Option<DockerVolumes>, String> {
    docker_volumes(&mut |args: &[&str]| {
        let out = crate::util::output_with_timeout_why(
            std::process::Command::new(docker_program()).args(args),
            Duration::from_secs(30),
        )?;
        match out.status.success() {
            true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
            false => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        }
    })
}

/// What `skein doctor` says about space a departed box left behind: one line, then an offer per
/// kind, each ending in the command for the reader to run. Nothing here runs one.
///
/// A reading that could not be taken is said as such in the line, never as nothing to reclaim.
pub fn reclaimable_report(
    departed: Result<Vec<DepartedRecord>, String>,
    backups: Result<Vec<ResizeBackup>, String>,
    volumes: Result<Option<DockerVolumes>, String>,
) -> (String, Vec<String>) {
    // Under a GiB in MiB, rounded up: a record of a few megabytes is not `0.0G`.
    let gib = |bytes: u64| match bytes {
        b if b >= 1 << 30 => format!("{:.1}G", b as f64 / (1u64 << 30) as f64),
        b => format!("{}M", b.div_ceil(1 << 20)),
    };
    let state = crate::state::boxes::root(&crate::config::skein_home())
        .display()
        .to_string();
    let mut said = Vec::new();
    let mut offers = Vec::new();
    match &departed {
        Ok(records) if records.is_empty() => {}
        Ok(records) => {
            let total: u64 = records.iter().map(|r| r.bytes).sum();
            said.push(format!("{} of records for boxes that are gone", gib(total)));
            let named = records
                .iter()
                .map(|r| format!("{} ({})", r.name, gib(r.bytes)))
                .collect::<Vec<_>>()
                .join(", ");
            let mut offer = format!(
                "{state} still holds records for boxes that are gone: {named}. Most of a record \
                 is the box's conversation, which skein keeps after a box goes, so it removes \
                 none of this itself."
            );
            let tokens = records
                .iter()
                .filter(|r| r.tokens)
                .map(|r| {
                    sh_quote(
                        &crate::state::boxes::git_tokens(&skein_home(), &r.name)
                            .display()
                            .to_string(),
                    )
                })
                .collect::<Vec<_>>();
            if !tokens.is_empty() {
                offer.push_str(&format!(
                    "\nGit tokens are still in {} of them: credentials for boxes nothing will \
                     run again. Removing those loses nothing:\n\x20   rm -rf {}",
                    tokens.len(),
                    tokens.join(" ")
                ));
            }
            offer.push_str(&format!(
                "\nTo remove the records whole, conversations included:\n\x20   rm -rf {}",
                records
                    .iter()
                    .map(|r| {
                        sh_quote(
                            &crate::state::boxes::of_box(&skein_home(), &r.name)
                                .display()
                                .to_string(),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
            offers.push(offer);
        }
        Err(why) => said.push(format!("departed boxes' records not read: {why}")),
    }
    match &backups {
        Ok(backups) if backups.is_empty() => {}
        Ok(backups) => {
            let total: u64 = backups.iter().map(|b| b.bytes).sum();
            said.push(format!("{} of resize copies", gib(total)));
            offers.push(format!(
                "Copies of boxes a resize took are still under {state}: {n}, {total} in all. Every \
                 box they were taken of is running again, so each is a second copy. skein does \
                 not remove them; if you do not need them:\n\x20   rm -f {paths}",
                n = backups.len(),
                total = gib(total),
                paths = backups
                    .iter()
                    .map(|b| sh_quote(&b.path))
                    .collect::<Vec<_>>()
                    .join(" "),
            ));
        }
        Err(why) => said.push(format!("resize copies not read: {why}")),
    }
    match &volumes {
        Ok(Some(v)) if v.total > v.active => {
            said.push(format!("{} of unused Docker volumes", v.reclaimable));
            offers.push(format!(
                "Docker reports {} in {} volumes no container is using, of {} in all; volumes a \
                 removed box's containers left are among them. A named one can hold data a box \
                 expects back, such as a database, so look before removing any:\n\
                 \x20   docker volume ls -f dangling=true\n\
                 To remove every volume no container is using:\n\
                 \x20   docker volume prune -a",
                v.reclaimable,
                v.total - v.active,
                v.total,
            ));
        }
        Ok(_) => {}
        Err(why) => said.push(format!("Docker's volumes not read: {why}")),
    }
    let line = match said.is_empty() {
        true => "nothing left behind by boxes that are gone".to_string(),
        false => said.join("; "),
    };
    (line, offers)
}

/// See [`crate::util::Gate`]: remembered, asked by one caller at a time, and asked less often while the
/// sandbox is failing to answer — a `du` over every box is the most expensive question skein asks
/// on a tick, and the last thing a struggling sandbox should be handed more of.
pub(super) static DISK_GATE: crate::util::Gate<FleetWalk> = crate::util::Gate::new();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::testkit::walk;
    use crate::testutil::*;

    /// One unreadable directory must not blank the disk figures for the whole fleet.
    ///
    /// This is the bug as it actually happened, reproduced against real `du`. A box left a directory
    /// it could not read — an ordinary thing for a box to do — and `du` exited 1 while still
    /// printing correct totals for every other box. `exec` reads a nonzero exit as a failed call, so
    /// the totals were discarded and every box on the board reported no disk usage at all.
    ///
    /// It hid for a long time because the row chip stays silent below 80% of a box's allowance:
    /// "skein has no disk figure for this box" and "this box is nowhere near its limit" render
    /// identically. It only surfaced once the figure was shown unconditionally on hover.
    #[test]
    fn a_directory_it_cannot_read_does_not_erase_everyone_elses_disk_usage() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        for b in ["web-main", "api"] {
            std::fs::create_dir_all(root.join(b).join("tree")).unwrap();
            std::fs::write(root.join(b).join("tree/f"), vec![0u8; 4096]).unwrap();
        }
        // The shape that broke it: readable enough to be descended into, then a directory that is
        // not. `du` reports what it can and exits nonzero.
        let shut = root.join("web-main/secret");
        std::fs::create_dir_all(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();

        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(disk_usage_script(&root.display().to_string()))
            .output()
            .expect("sh to run the disk script");
        // Restored before any assertion can fail, or the temp dir cannot be cleaned up.
        let _ = std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755));

        assert!(
            out.status.success(),
            "a nonzero exit is read as a failed call, and the whole fleet's figures are dropped"
        );
        let got = parse_disk_usage(&String::from_utf8_lossy(&out.stdout));
        assert!(
            got.contains_key("api"),
            "the box with nothing wrong lost its figure too: {got:?}"
        );
        assert!(
            got.contains_key("web-main"),
            "the box with the unreadable directory still has a total: {got:?}"
        );
    }

    /// The walk answers what `du -sxm` answers, compared against the real `du` on the same tree.
    ///
    /// Derived rather than asserted, because "it does what du does" is the kind of claim that is
    /// true when written and false a year later. The tree carries the four cases where a loose
    /// reimplementation drifts, each of which was checked against real `du` output before this was
    /// written: a **sparse** file (du counts blocks, so `len()` over-reports it by a factor of
    /// thousands), a **hardlink** (du counts the inode once — `du --count-links` was 56 blocks
    /// against 48 without), a **symlink** pointing outside the tree (not followed, or another
    /// box's bytes land on this one), and the **box directory's own blocks**, which `du -s`
    /// includes and a walk of its children alone misses.
    ///
    /// A fifth case was added by SKEIN-735, and it is the one that had already drifted: a **dotted
    /// directory**. `du` is given a glob and a glob does not match a leading dot, while `read_dir`
    /// returns every entry — so `.skein`, the substrate, was a key in the walk's answer and never
    /// in `du`'s. The fixture planted no dotted directory, so the disagreement could not show
    /// here; planting one made this assertion fail before the walk was fixed.
    #[test]
    fn the_local_walk_answers_what_du_answers() {
        if std::process::Command::new("sh")
            .args(["-c", "command -v du"])
            .output()
            .map(|o| !o.status.success())
            .unwrap_or(true)
        {
            crate::testutil::skip("no `du` to compare against");
            return;
        }
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        for b in ["web-main", "api"] {
            std::fs::create_dir_all(root.join(b).join("tree/nested")).unwrap();
            std::fs::write(root.join(b).join("tree/f"), vec![7u8; 40_000]).unwrap();
            std::fs::write(root.join(b).join("tree/nested/g"), vec![9u8; 12_000]).unwrap();
        }
        // A sparse file: 8 MiB of apparent length occupying almost no blocks. This is the case
        // that separates counting blocks from counting lengths.
        let sparse = std::fs::File::create(root.join("web-main/tree/sparse")).unwrap();
        sparse.set_len(8 * 1024 * 1024).unwrap();
        drop(sparse);
        std::fs::hard_link(
            root.join("web-main/tree/f"),
            root.join("web-main/tree/linked"),
        )
        .unwrap();
        std::os::unix::fs::symlink("/etc/passwd", root.join("web-main/tree/out")).unwrap();
        // And the fifth case, which is not a flag but the glob: `.skein`, the substrate. `du` is
        // given `<root>/*/` and a shell glob does not match a leading dot, so this directory is
        // never in the oracle's answer and must not be in the walk's. Planted with bytes in it, so
        // a walk that keeps it disagrees by a whole entry rather than by a rounding.
        std::fs::create_dir_all(root.join(".skein/target-phase3-agent")).unwrap();
        std::fs::write(
            root.join(".skein/target-phase3-agent/o"),
            vec![3u8; 300_000],
        )
        .unwrap();

        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(disk_usage_script(&root.display().to_string()))
            .output()
            .expect("sh to run the disk script");
        let want = parse_disk_usage(&String::from_utf8_lossy(&out.stdout));
        let got = local_disk_usage(&root.display().to_string());

        assert!(!want.is_empty(), "the comparison has nothing in it");
        assert_eq!(
            got, want,
            "the in-fleet walk and `du -sxm` disagree. They are the same figure shown in the same \
             place, so a box that changed size the day skein moved inside reads as a skein bug \
             rather than a change of method.\n  walk: {got:?}\n  du:   {want:?}"
        );
    }

    /// The substrate is not a box, so it is not one of the names the disk map offers to stop.
    ///
    /// Its own test beside [`the_local_walk_answers_what_du_answers`] because that one begins by
    /// returning when there is no `du` to compare against, and a skip is indistinguishable from a
    /// pass in the report — this is the same property asked in a way no missing program can
    /// silence. It also asks it as the thing a person is hurt by, which is a name in the map,
    /// rather than as agreement between two maps.
    ///
    /// **What would make it fail**: dropping the `starts_with('.')` skip from `local_disk_usage`.
    /// Watched: `.skein` came back as a key and the first assertion went red.
    #[test]
    fn the_substrate_is_not_one_of_the_boxes_the_disk_map_names() {
        let dir = tempdir();
        let root = dir.as_ref() as &std::path::Path;
        std::fs::create_dir_all(root.join("web-main/tree")).unwrap();
        std::fs::write(root.join("web-main/tree/f"), vec![7u8; 40_000]).unwrap();
        // The substrate, holding the shape that cost 19.2 GB: a build directory no box owns. It
        // is bigger than the box, so a walk that keeps it does not merely include it — it puts it
        // first, which is the position `health::biggest_first` reads.
        std::fs::create_dir_all(root.join(".skein/target-phase3-agent")).unwrap();
        std::fs::write(
            root.join(".skein/target-phase3-agent/o"),
            vec![3u8; 4_000_000],
        )
        .unwrap();

        let got = local_disk_usage(&root.display().to_string());
        assert!(
            !got.contains_key(".skein"),
            "the substrate is a key in the per-box map, so the disk fix line can name `.skein` as \
             one of the largest boxes and offer `skein stop .skein`, which is not a box and not a \
             command that works: {got:?}"
        );
        assert_eq!(
            got.get("web-main").copied(),
            Some(1),
            "dropping the substrate dropped the box with it — 40 KB is one MiB once `du -m` has \
             rounded up, so this is the whole answer for that box: {got:?}"
        );
    }

    // ───────── the substrate sweep: `skein_dir`, `substrate_strays`, `stray_advice` ─────────

    /// What a real fleet's `.skein` holds, **stated by the fixture rather than asked of the code**.
    ///
    /// It was `installed_substrate_dirs()` for one draft, and that draft's own falsifier proved the
    /// mistake: dropping `skein_toolchain_path()` from that function dropped `toolchain` from the
    /// fixture too, so the test that exists to catch exactly that went green. A fixture derived
    /// from the thing under test cannot disagree with it. These six are read off the live fleet
    /// (`ls /boxes/.skein`, 2026-09-09), and
    /// `skeins_own_substrate_directories_are_never_offered_for_deletion` asserts the code still
    /// names the same set, so drift fails rather than hides.
    const SUBSTRATE_DIRS: &[&str] = &[
        "asks",
        // The fleet's Playwright browsers (SKEIN-1341).
        "browsers",
        // A box's claims on shared files (SKEIN-1873).
        "claims",
        // The link naming the build the doorway starts (SKEIN-1557).
        "current",
        // The fleet's agent CLI and Rust toolchain versions (SKEIN-1372).
        "depot",
        "detached",
        "gitgate",
        // A box's heavy jobs (SKEIN-1388).
        "jobs",
        // Every box's outbox (SKEIN-1517).
        "outbox",
        "plugin",
        "plugin-turn-state",
        // A box's port claims (SKEIN-1880).
        "ports",
        // The link naming the build before it, and each build's own directory (SKEIN-1557).
        "previous",
        "private",
        "releases",
        // What every box reports about itself (SKEIN-1896).
        "reports",
        "src",
        "substrate",
        "toolchain",
    ];

    /// A fleet root shaped like a real one: skein's own directories under `.skein`, the boxes
    /// named, and whatever else the test plants beside them.
    ///
    /// `extra` gets a file in it, so a stray has a size and "found nothing" cannot pass for
    /// "found something empty".
    fn plant_fleet(root: &std::path::Path, boxes: &[&str], extra: &[&str]) {
        for name in SUBSTRATE_DIRS {
            std::fs::create_dir_all(root.join(".skein").join(name)).unwrap();
        }
        for name in boxes {
            std::fs::create_dir_all(root.join(name).join("tree")).unwrap();
        }
        for name in extra {
            let dir = root.join(".skein").join(name).join("debug");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("libthing.rlib"), vec![7u8; 40_000]).unwrap();
        }
    }

    /// Box `name`'s drop-box in queue `queue`, spelled here as the launcher spells it
    /// (`fleet::binds`), so a wrong row in `state::belongs` does not match.
    fn drop_box(queue: &str, name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(format!("{}/.skein/{queue}/requests/{name}", fleet_root()))
    }

    /// Pin both variables at one fixture, and hand back the root.
    ///
    /// `$SKEIN_FLEET_ROOT` because `fleet_root()` refuses an unpinned test rather than answering
    /// `/boxes` — which on this machine is the owner's live fleet, and this sweep *reads whole
    /// directory trees and prints a `rm -rf` naming them* (SKEIN-530/685/690). `$SKEIN_HOME`
    /// because `live_box_names` reads `places/` through `config::skein_home`, which refuses for the
    /// same reason. `EnvPins` puts both back on the panicking path as well as the passing one.
    fn pinned_fleet(
        dir: &crate::testutil::TempDir,
    ) -> (std::path::PathBuf, crate::testutil::EnvPins) {
        let root = (dir.as_ref() as &std::path::Path).join("fleet");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all((dir.as_ref() as &std::path::Path).join("home")).unwrap();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", &root);
        pins.set(
            "SKEIN_HOME",
            (dir.as_ref() as &std::path::Path).join("home"),
        );
        (root, pins)
    }

    /// **A fleet root that is a volume of its own lists no `lost+found` as a box** (SKEIN-1521).
    ///
    /// The v0.3 image mounts `/boxes` from an ext4 volume, and mkfs makes `lost+found` at its top.
    /// Here it holds a file and a `tree`, so each listing's own test (anything inside, a checkout)
    /// would take it for a box; only the name rule turns it away.
    ///
    /// **What would make this fail**: dropping the `valid_name` filter from [`live_box_names`]
    /// (*"lost+found reads as a live box"*) or from `resize::checkouts_on_disk` (*"lost+found
    /// reads as a checkout"*).
    #[test]
    fn a_volumes_lost_and_found_is_not_a_box() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let lost = root.join("lost+found");
        std::fs::create_dir_all(lost.join("tree")).unwrap();
        std::fs::write(lost.join("#12"), b"an orphaned inode").unwrap();

        let live = live_box_names().unwrap();
        assert!(
            live.contains("web-main"),
            "the real box is missing: {live:?}"
        );
        assert!(
            !live.contains("lost+found"),
            "lost+found reads as a live box: {live:?}"
        );
        let checkouts = super::super::checkouts_on_disk().unwrap();
        assert!(
            checkouts.contains(&"web-main".to_string()),
            "the real checkout is missing: {checkouts:?}"
        );
        assert!(
            !checkouts.contains(&"lost+found".to_string()),
            "lost+found reads as a checkout: {checkouts:?}"
        );
    }

    /// A build directory nobody claims is named, with its size.
    ///
    /// **What would make this fail**: crediting an unrecognised directory to a live box, or
    /// skipping anything the installed set does not carry — either way `strays` comes back empty.
    /// Watched: with the `!mine && !a_box` filter inverted, this returned the six substrate
    /// directories and not `target-gone`.
    #[test]
    fn a_substrate_directory_no_box_accounts_for_is_named_with_its_size() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &["target-gone"]);

        let strays = substrate_strays().expect("a fleet with a box and a substrate is answerable");

        assert_eq!(
            strays.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            vec!["target-gone"],
            "the sweep did not name the one directory that belongs to nobody: {strays:?}"
        );
        assert!(
            strays[0].bytes >= 40_000,
            "the stray is reported at {} bytes, which cannot include the 40,000-byte file planted \
             in it — a size nobody can act on is not a report",
            strays[0].bytes
        );
    }

    /// A directory named for a box that is still here is left alone — **and the same directory is
    /// named the moment the box is gone**, which is what makes the first half an assertion rather
    /// than a coincidence.
    ///
    /// This is the direction a happy-path test never sees and the one that deletes somebody's work:
    /// `target-web-main` is 4 GB of a live box's build, and calling it an orphan puts it in a
    /// `rm -rf` a person is invited to paste.
    ///
    /// **What would make this fail**: dropping the live-box credit — the first assertion goes red
    /// immediately. Watched, by removing `let a_box = …` and passing `false`: `target-web-main` was
    /// named while `web-main` was still standing.
    #[test]
    fn a_directory_named_for_a_live_box_is_left_alone_until_that_box_is_gone() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &["target-web-main"]);

        let while_live = substrate_strays().expect("a fleet with a box is answerable");
        assert!(
            while_live.is_empty(),
            "`target-web-main` was called an orphan while `web-main` is a directory in the fleet \
             root — this is the report that would have somebody delete a running box's build: \
             {while_live:?}"
        );

        // The box goes, exactly as `destroy_script`'s `rm -rf <box root>` takes it. Nothing else
        // changes, so what follows is about the box's absence and nothing else.
        std::fs::remove_dir_all(root.join("web-main")).unwrap();
        // With a tree: an empty directory is not a box (SKEIN-1242), and this one has to be.
        std::fs::create_dir_all(root.join("other-main").join("tree")).unwrap();

        let once_gone = substrate_strays().expect("a fleet with a box is answerable");
        assert_eq!(
            once_gone
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["target-web-main"],
            "the same directory is still unnamed after the box it was named for was destroyed, so \
             the silence above proved nothing: {once_gone:?}"
        );
    }

    /// skein's own directories are never offered for deletion, beside a stray that is.
    ///
    /// Both halves in one test on purpose: "nothing was named" would pass if the sweep were broken
    /// altogether, so the stray is here to prove the sweep ran.
    ///
    /// **What would make this fail**: a directory skein installs dropping out of
    /// `installed_substrate_dirs` — say a rename that this file's derivation stops following.
    /// Watched, by removing `skein_toolchain_path()` from the list: `toolchain` was offered for
    /// deletion, which is the fleet's compiler.
    #[test]
    fn skeins_own_substrate_directories_are_never_offered_for_deletion() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &["target-gone"]);

        let installed = installed_substrate_dirs();
        assert!(
            !installed.is_empty(),
            "nothing was derived as skein's own, so every directory in the substrate would read as \
             unattributed"
        );
        assert_eq!(
            installed.iter().map(String::as_str).collect::<Vec<_>>(),
            SUBSTRATE_DIRS,
            "the code and the fixture no longer agree about which directories skein installs. \
             Whichever moved, the other has to follow — a fixture that asked the code would have \
             gone green here while the sweep offered one of skein's own directories for deletion"
        );
        let strays = substrate_strays().expect("a fleet with a box is answerable");
        for name in &installed {
            assert!(
                !strays.iter().any(|s| &s.name == name),
                "{name} is a directory skein installs and the sweep offered it for deletion: \
                 {strays:?}"
            );
        }
        assert_eq!(strays.len(), 1, "the sweep did not run at all: {strays:?}");
    }

    /// **Refuse rather than report zero**, in all three ways there are to come up empty.
    ///
    /// SKEIN-647's lesson, applied to an answer instead of a pattern: a sweep that says "nothing is
    /// stranded" because it recognised nothing looks exactly like one that says it because nothing
    /// is. The only way to tell them apart is for the second not to be sayable.
    ///
    /// **What would make this fail**: any of the three refusals becoming an ordinary answer.
    /// Watched on the no-boxes arm, by making its guard unreachable: it returned
    /// `[Stray { name: "target-gone", .. }]` — an answer that reads exactly like a good one and was
    /// produced by a derivation that had found no box at all. On a fleet where that derivation is
    /// what broke, every live box's build directory is in that list.
    #[test]
    fn the_sweep_refuses_rather_than_saying_nothing_is_stranded() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);

        // A substrate, and not one box anywhere: every directory in it would read as nobody's.
        plant_fleet(&root, &[], &["target-gone"]);
        let why = substrate_strays().expect_err("no box means no answer");
        assert!(
            why.contains("Refusing") && why.contains("places"),
            "the refusal does not say what could not be derived, so nobody can fix it: {why}"
        );

        // A box, and no substrate at all — not a fleet root skein has installed into. The box has
        // its `tree`, because an empty directory is not a box (SKEIN-1242): without it the refusal
        // that answered was the no-boxes one above, whose text also names `.skein`, so this passed
        // on a refusal it was not about (SKEIN-1903).
        let bare = (dir.as_ref() as &std::path::Path).join("bare");
        std::fs::create_dir_all(bare.join("web-main").join("tree")).unwrap();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", &bare);
        let why = substrate_strays().expect_err("no substrate means no answer");
        assert!(
            why.contains(&format!(
                "{} could not be listed",
                bare.join(".skein").display()
            )),
            "the refusal does not name the directory it could not read: {why}"
        );
    }

    /// **The sweep asks [`live_box_names`] whether the box is gone, and that is the only place the
    /// question is answered** (SKEIN-736).
    ///
    /// Both directions in one test, because either alone is worth little. A sweep that removed
    /// nothing would pass the first assertion; a sweep with no guard at all would pass the second.
    /// The interesting half is the first: the two failures are not the same size. Refusing to
    /// sweep a box that is really gone leaves a stale `privileged` under a name nothing is using
    /// yet; sweeping a box that is really live takes its git scope, its disk allowance and who it
    /// commits as away in the middle of its work.
    ///
    /// **What would make this fail**: deleting the `live.contains(name)` guard from
    /// [`forget_departed_box`]. Watched, by making that condition unreachable — the call came back
    /// `Ok` naming both of a live box's directories — *"a box with a tree in the fleet root was
    /// swept as departed"*, followed by its `declared/web-main` and its
    /// `.skein/substrate/requests/web-main`.
    #[test]
    fn what_skein_decided_about_a_box_survives_exactly_as_long_as_the_box_does() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        set_box_privileged(&crate::util::Name::new("web-main").unwrap(), true).unwrap();
        std::fs::create_dir_all(drop_box("substrate", "web-main")).unwrap();

        let why = forget_departed_box("web-main")
            .expect_err("a box with a tree in the fleet root was swept as departed");
        assert!(
            why.contains("still reads as a live box"),
            "the refusal does not say why it refused, so nobody can tell it from a failure: {why}"
        );
        assert!(
            box_is_privileged(&crate::util::Name::new("web-main").unwrap()),
            "a LIVE box lost the decisions skein had made about it, which is the direction that \
             costs somebody their work rather than some bytes"
        );

        // The box goes, exactly as `sandbox::destroy_script`'s `rm -rf <box root>` takes it.
        // Nothing else changes, so what follows is about its absence and nothing else.
        std::fs::remove_dir_all(root.join("web-main")).unwrap();
        let gone = forget_departed_box("web-main").expect("a box that is gone is answerable");
        assert!(
            !box_is_privileged(&crate::util::Name::new("web-main").unwrap()),
            "the same call that refused a live box also refuses one that is gone, so the refusal \
             above proved nothing"
        );
        assert_eq!(
            gone.len(),
            2,
            "the sweep did not remove both the declared answers and the drop-box that existed: \
             {gone:?}"
        );
        assert!(
            !drop_box("substrate", "web-main").exists(),
            "the destroyed box's substrate drop-box outlived it"
        );
    }

    /// **An empty directory under the fleet root does not keep a departed name live** (SKEIN-1242),
    /// and a start of the name that is running now does.
    ///
    /// Measured on the owner's fleet: two departed boxes each had an empty `/boxes/<name>`, so
    /// [`forget_departed_box`] refused them at every try and their records stayed for good. The
    /// start half is the other direction: the one moment an empty root is a box, on its way, and
    /// a sweep then would take a starting box's answers away.
    ///
    /// **What would make this fail**: dropping the `holds_a_box` filter from [`live_box_names`] —
    /// *"an empty directory still pins a departed name"*. Or dropping its `start_in_progress`
    /// half — *"a box whose start is running was swept"*.
    #[test]
    fn an_empty_directory_does_not_keep_a_departed_name_live_but_a_running_start_does() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        let name = crate::util::Name::new("web-main").unwrap();
        std::fs::create_dir_all(root.join("web-main")).unwrap();
        set_box_privileged(&name, true).unwrap();

        // A start of the name is running: this process, written now.
        let starts = crate::state::starts::dir(&skein_home());
        std::fs::create_dir_all(&starts).unwrap();
        let record = starts.join("web-main.starting");
        std::fs::write(&record, crate::state::starts::Starting::here().render()).unwrap();
        assert!(
            start_in_progress("web-main"),
            "the fixture start does not read as running"
        );
        assert!(
            forget_departed_box("web-main").is_err() && box_is_privileged(&name),
            "a box whose start is running was swept, because its root is still empty"
        );

        std::fs::remove_file(&record).unwrap();
        assert!(
            !super::super::name_taken("web-main").unwrap(),
            "an empty directory still pins a departed name: a create of it is turned away as taken"
        );
        forget_departed_box("web-main")
            .expect("an empty directory still pins a departed name, so the sweep refused it");
        assert!(
            !box_is_privileged(&name),
            "the sweep answered Ok but what skein decided about the departed name is still there"
        );
        assert!(
            live_box_names().unwrap().contains("web-other"),
            "a box with a tree stopped reading as live"
        );
    }

    /// **A departed box's `git-tokens/` goes with it, and its conversation stays** (SKEIN-1242).
    ///
    /// The tokens are planted and asserted present first, since an absence that was never a
    /// presence proves nothing; the transcript beside them is the half that must survive.
    ///
    /// **What would make this fail**: `git-tokens/` missing from [`box_side_state`] — *"a departed
    /// box's git tokens outlived it"*. Or the whole of [`crate::state::boxes::of_box`] in that list — *"the departed
    /// box's conversation went with its tokens"*.
    #[test]
    fn a_departed_boxs_git_tokens_are_removed_and_its_conversation_kept() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        let state = crate::state::boxes::of_box(&crate::config::skein_home(), "web-main");
        let tokens = crate::state::access::tokens_dir(&state);
        std::fs::create_dir_all(tokens.join("read")).unwrap();
        std::fs::write(tokens.join("o%2Fweb"), "skein-test-token").unwrap();
        std::fs::create_dir_all(state.join("projects")).unwrap();
        std::fs::write(state.join("projects").join("talk.jsonl"), "{}").unwrap();
        assert!(
            tokens.join("o%2Fweb").exists(),
            "the fixture token was never planted"
        );

        let gone = forget_departed_box("web-main").expect("a box that is gone is answerable");
        assert!(
            !tokens.exists(),
            "a departed box's git tokens outlived it: {gone:?}"
        );
        assert!(
            state.join("projects").join("talk.jsonl").exists(),
            "the departed box's conversation went with its tokens"
        );
    }

    /// Grants for `boxes`, and an answer of each kind to each, as skein keeps them.
    fn given(boxes: &[&str]) {
        let grants = crate::state::access::grants_path(&crate::config::skein_home());
        crate::state::access::update_grants(&grants, |all| {
            all.extend(boxes.iter().map(|name| crate::state::access::Grant {
                box_name: name.to_string(),
                repo: "o/other".into(),
                ..Default::default()
            }));
            Ok(())
        })
        .unwrap();
        for name in boxes {
            for dir in answers_to_box(&Name::new(name).unwrap()) {
                match dir.extension().is_some() || dir.ends_with("tracking") {
                    true => {
                        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
                        std::fs::write(&dir, "{}").unwrap();
                    }
                    false => {
                        std::fs::create_dir_all(&dir).unwrap();
                        std::fs::write(dir.join("1.json"), "{}").unwrap();
                    }
                }
            }
        }
    }

    /// Which of `boxes` still hold a grant, and which still hold everything they were told and given.
    fn holds(boxes: &[&str]) -> (Vec<String>, Vec<String>) {
        let grants = crate::gitgate::grants();
        let answered = |name: &&&str| {
            let dirs = answers_to_box(&Name::new(name).unwrap());
            let there = dirs.iter().filter(|d| d.exists()).count();
            assert!(
                there == 0 || there == dirs.len(),
                "{name} kept {there} of its answers"
            );
            there == dirs.len()
        };
        (
            grants.into_iter().map(|g| g.box_name).collect(),
            boxes
                .iter()
                .filter(answered)
                .map(|n| n.to_string())
                .collect(),
        )
    }

    /// **A destroyed box's write grants and answers go with it, and no other box's do.**
    ///
    /// What would make it fail: the grants or an [`answers_to_box`] directory left out of
    /// [`forget_departed_box`], or the grants of every box taken with one's.
    #[test]
    fn a_departed_boxs_grants_and_answers_are_removed() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        let both = ["web-main", "web-other"];
        given(&both);
        assert_eq!(holds(&both).0.len(), 2, "the fixture grants do not read");

        forget_departed_box("web-main").expect("a box that is gone is answerable");
        let other = vec!["web-other".to_string()];
        assert_eq!(holds(&both), (other.clone(), other));
    }

    /// **A box put aside in the Inbox is forgotten when it goes, and when one is made under its
    /// name**, and no other box is (SKEIN-2103).
    ///
    /// What would make it fail: [`forget_departed_box`] or [`begin_new_box`] leaving it, so that a
    /// new box of the name whose first turn ends without a message is hidden; or every box's taken.
    #[test]
    fn a_departed_box_is_no_longer_put_aside_in_the_inbox() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        let aside = || {
            let of = |name| crate::seen::Finish {
                name,
                finish: "",
                working: false,
            };
            let mut hidden: Vec<String> = crate::seen::aside(&[of("web-main"), of("web-other")])
                .into_iter()
                .collect();
            hidden.sort();
            hidden
        };
        for forget in [
            (|| forget_departed_box("web-main").map(|_| ())) as fn() -> Result<(), String>,
            || begin_new_box(&Name::new("web-main").unwrap()),
        ] {
            for name in ["web-main", "web-other"] {
                crate::seen::put_aside(name, "").unwrap();
            }
            assert_eq!(aside(), ["web-main", "web-other"]);
            forget().unwrap();
            assert_eq!(aside(), ["web-other"]);
        }
    }

    /// **A grants file that cannot be read is said by the destroy and left as it is**, and what else
    /// skein decided about the box still goes.
    ///
    /// What would make it fail: the file skipped, or written over.
    #[test]
    fn a_grants_file_that_cannot_be_read_is_said_when_a_box_goes() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        given(&["web-main"]);
        let grants = crate::state::access::grants_path(&crate::config::skein_home());
        std::fs::write(&grants, "[{").unwrap();

        let why = forget_departed_box("web-main").expect_err("an unreadable file was passed over");
        assert!(why.contains("git-grants.json"), "{why}");
        assert_eq!(std::fs::read_to_string(&grants).unwrap(), "[{");
        assert!(holds(&["web-main"]).1.is_empty(), "its answers stayed");
    }

    /// **A box made under an earlier box's name has none of its grants or answers**, whatever the
    /// earlier one's destroy left, and a grant given to it is its own.
    ///
    /// What would make it fail: [`begin_new_box`] not marking the making or not removing the
    /// answers, or a grant recorded without the making it is for.
    #[test]
    fn a_new_box_has_no_grant_an_earlier_one_of_its_name_was_given() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (_root, _pins) = pinned_fleet(&dir);
        let (name, both) = (Name::new("web-main").unwrap(), ["web-main", "web-other"]);
        given(&both);
        begin_new_box(&name).unwrap();
        let other = vec!["web-other".to_string()];
        assert_eq!(holds(&both), (other.clone(), other));

        let its_own = crate::state::access::Grant {
            box_name: name.to_string(),
            made: crate::state::declared::made(&crate::config::skein_home(), &name),
            ..Default::default()
        };
        let is_its_own =
            || crate::state::access::is_for_this_box(&crate::config::skein_home(), &its_own);
        assert!(is_its_own());
        begin_new_box(&name).unwrap();
        assert!(!is_its_own(), "two makings read as one");
    }

    /// **A box made under an earlier box's name is told nothing the earlier one was, and keeps none of
    /// its rules, while the earlier one's conversation stays**, whether or not the destroy of the
    /// earlier one cleared anything.
    ///
    /// What would make it fail: the inbox, the permission answers, the owner's record of its rules or
    /// its tracking choice left out of [`answers_to_box`]; or the whole state directory put in it.
    #[test]
    fn a_new_box_is_told_nothing_an_earlier_one_of_its_name_was() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        let name = Name::new("web-main").unwrap();
        let talk = crate::state::boxes::projects(&crate::config::skein_home(), "web-main")
            .join("talk.jsonl");
        type Clear = fn(&Name);
        let ways: [(&str, Clear); 2] = [
            ("destroyed", |name| {
                forget_departed_box(name).expect("a box that is gone is answerable");
            }),
            ("made again", |name| begin_new_box(name).unwrap()),
        ];
        for (what, clear) in ways {
            std::fs::create_dir_all(talk.parent().unwrap()).unwrap();
            std::fs::write(&talk, "{}").unwrap();
            crate::mailbox::write_answer(
                &name,
                &crate::box_rules::QUEUE,
                &crate::mailbox::answers_to("rule", "p-1", "denied"),
                "2026-12-10T12:00:00Z",
            )
            .unwrap();
            let permission =
                crate::state::boxes::permission(&crate::config::skein_home(), "web-main");
            std::fs::create_dir_all(&permission).unwrap();
            std::fs::write(permission.join("1.json"), "{}").unwrap();
            crate::box_rules::change_box_rules(
                &name,
                &crate::box_rules::Change {
                    action: "add".into(),
                    text: "only for the earlier box".into(),
                    ..Default::default()
                },
            )
            .unwrap();
            crate::tracking::set_box_tracking(&name, Some("")).unwrap();
            assert_eq!(crate::mailbox::answers_in(&name).len(), 1, "{what}");

            clear(&name);
            assert!(
                crate::mailbox::answers_in(&name).is_empty(),
                "{what}: the earlier box's answers are in the new one's inbox"
            );
            assert!(
                !permission.exists(),
                "{what}: its permission answers stayed"
            );
            let rules = crate::box_rules::read_box_rules(&name).unwrap().rules;
            assert!(rules.is_empty(), "{what}: {rules:?}");
            assert_eq!(crate::tracking::box_tracking(&name), None, "{what}");
            assert!(talk.exists(), "{what}: the conversation went with them");
        }
    }

    /// **At server start, only the grants and answers of a box with nothing left of it go.**
    ///
    /// Each other box here is one skein cannot call gone: a tree, an empty directory, a placement
    /// that does not parse, one in another sandbox, or only skein's decisions about it.
    ///
    /// What would make it fail: any of those read as gone, or nothing removed at all.
    #[test]
    fn at_start_only_a_box_with_nothing_left_loses_its_grants_and_answers() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        let kept = ["web-a", "web-b", "web-c", "web-d", "web-e"];
        let all = ["web-a", "web-b", "web-c", "web-d", "web-e", "web-gone"];
        given(&all);

        let why = sweep_departed_answers().expect_err("no box at all was read as every box gone");
        assert!(why.contains("no boxes at all"), "{why}");
        assert_eq!(holds(&all).0.len(), all.len());

        plant_fleet(&root, &["web-a"], &[]);
        std::fs::create_dir_all(root.join("web-b")).unwrap();
        let places = crate::state::places::dir(&crate::config::skein_home());
        std::fs::create_dir_all(&places).unwrap();
        std::fs::write(places.join("web-c.json"), "{").unwrap();
        crate::testutil::placed("web-d");
        let at = places.join("web-d.json");
        let mut record: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&at).unwrap()).unwrap();
        record["sandbox"] = "another-sandbox".into();
        std::fs::write(&at, record.to_string()).unwrap();
        assert!(!live_box_names().unwrap().contains("web-d"), "the premise");
        set_box_privileged(&Name::new("web-e").unwrap(), false).unwrap();
        std::fs::create_dir_all(box_declared(&Name::new("web-e").unwrap())).unwrap();

        let said = sweep_departed_answers().expect("both registers read");
        let removed = answers_to_box(&Name::new("web-gone").unwrap()).len();
        assert_eq!(said.len(), removed + 1, "{said:?}");
        let kept: Vec<String> = kept.iter().map(|n| n.to_string()).collect();
        assert_eq!(holds(&all), (kept.clone(), kept));
        assert_eq!(sweep_departed_answers(), Ok(Vec::new()), "a second pass");
    }

    /// **At server start, only a departed box's `git-tokens/` goes** (SKEIN-1879).
    ///
    /// Two departed records, one holding tokens and one not, and a live box holding its own. The
    /// tokens are asserted present first, since an absence that was never a presence proves
    /// nothing.
    ///
    /// **What would make this fail**: [`departed_record_dirs`] not subtracting [`live_box_names`] —
    /// *"a live box's git tokens were swept"*; [`sweep_departed_tokens`] removing the record rather
    /// than its `git-tokens/` — *"the departed box's conversation went with its tokens"*.
    #[test]
    fn at_start_only_a_departed_boxs_git_tokens_are_swept() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let state = crate::state::boxes::root(&crate::config::skein_home());
        for name in ["web-main", "web-gone"] {
            std::fs::create_dir_all(state.join(name).join("git-tokens")).unwrap();
            std::fs::write(
                state.join(name).join("git-tokens/o%2Fweb"),
                "skein-test-token",
            )
            .unwrap();
            std::fs::create_dir_all(state.join(name).join("projects")).unwrap();
            std::fs::write(state.join(name).join("projects/talk.jsonl"), "{}").unwrap();
        }
        std::fs::create_dir_all(state.join("web-old/projects")).unwrap();
        std::fs::write(state.join("web-old/projects/talk.jsonl"), "{}").unwrap();
        assert!(
            state.join("web-gone/git-tokens/o%2Fweb").exists()
                && state.join("web-main/git-tokens/o%2Fweb").exists(),
            "the fixture tokens were never planted"
        );

        let said = sweep_departed_tokens().expect("the live set is readable");
        assert_eq!(
            said,
            ["removed the git tokens of departed box web-gone"],
            "the log is not one line for the one departed box that held tokens"
        );
        assert!(
            !state.join("web-gone/git-tokens").exists(),
            "a departed box's git tokens outlived the sweep"
        );
        assert!(
            state.join("web-gone/projects/talk.jsonl").exists(),
            "the departed box's conversation went with its tokens"
        );
        assert!(
            state.join("web-old/projects/talk.jsonl").exists(),
            "a departed record with no tokens lost its conversation"
        );
        assert!(
            state.join("web-main/git-tokens/o%2Fweb").exists()
                && state.join("web-main/projects/talk.jsonl").exists(),
            "a live box's git tokens were swept"
        );
        assert!(
            departed_box_records()
                .expect("the live set is readable")
                .iter()
                .all(|r| !r.tokens),
            "doctor still lists a departed box as holding tokens"
        );
    }

    /// **At server start, a departed box's old question drop-box goes and a live box's stays, and a
    /// second start removes nothing** (SKEIN-1513).
    ///
    /// **What would make this fail**: [`sweep_departed_ask_drop_boxes`] not subtracting
    /// [`live_box_names`] — *"a live box's drop-box was removed"*; or not removing at all —
    /// *"a departed box's drop-box outlived the start"*.
    #[test]
    fn at_start_only_a_departed_boxs_old_question_drop_box_is_removed() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let requests = std::path::PathBuf::from(crate::asks::requests_dir());
        for name in ["web-main", "web-gone"] {
            for kind in ["rule", "permission"] {
                std::fs::create_dir_all(requests.join(name).join(kind)).unwrap();
            }
            std::fs::write(requests.join(name).join("rule/r-1.json"), "{}").unwrap();
        }

        let said = sweep_departed_ask_drop_boxes().expect("the live set is readable");
        assert_eq!(
            said,
            ["removed the old question drop-box of departed box web-gone"],
            "the log is not one line for the one departed box"
        );
        assert!(
            !requests.join("web-gone").exists(),
            "a departed box's drop-box outlived the start"
        );
        assert!(
            requests.join("web-main/rule/r-1.json").exists()
                && requests.join("web-main/permission").is_dir(),
            "a live box's drop-box was removed"
        );
        assert_eq!(
            sweep_departed_ask_drop_boxes().expect("the live set is readable"),
            Vec::<String>::new(),
            "a second start removed something"
        );
        assert!(requests.join("web-main/rule/r-1.json").exists());
    }

    /// **A destroyed box's port claims go with it, and a live box's stay** (SKEIN-1880).
    ///
    /// A claim outliving its box costs another box the next port up for an hour, and a box
    /// re-created under the name would read the old claims as its own.
    ///
    /// **What would make this fail**: the row of `.skein/ports/requests/` missing from
    /// `state::belongs` — *"a destroyed box's port claims outlived it"*.
    #[test]
    fn a_destroyed_boxs_port_claims_go_with_it_and_a_live_boxs_stay() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        let gone_claims = drop_box("ports", "web-main");
        let live_claims = drop_box("ports", "web-other");
        for claims in [&gone_claims, &live_claims] {
            std::fs::create_dir_all(claims).unwrap();
            std::fs::write(claims.join("4173"), "{}").unwrap();
        }
        assert!(
            gone_claims.join("4173").exists() && gone_claims.starts_with(root.join(".skein/ports")),
            "the fixture claim was never planted in the ports queue: {}",
            gone_claims.display()
        );

        let gone = forget_departed_box("web-main").expect("a box that is gone is answerable");
        assert!(
            !gone_claims.exists(),
            "a destroyed box's port claims outlived it: {gone:?}"
        );
        assert!(
            live_claims.join("4173").exists(),
            "destroying one box took another box's port claims"
        );
    }

    /// **The port queue, with claims in it, is never offered as a stray** (SKEIN-1880).
    ///
    /// **What would make this fail**: [`crate::ports::ports_dir`] missing from
    /// `installed_substrate_dirs` — *"the stray sweep offered the port queue for deletion"*.
    #[test]
    fn the_port_queue_is_not_offered_as_a_stray() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &["target-gone"]);
        let claims = drop_box("ports", "web-main");
        std::fs::create_dir_all(&claims).unwrap();
        std::fs::write(claims.join("4173"), "{}").unwrap();

        let strays = substrate_strays().expect("a fleet with a box is answerable");
        assert!(
            strays.iter().any(|s| s.name == "target-gone"),
            "the sweep did not run at all: {strays:?}"
        );
        assert!(
            !strays.iter().any(|s| s.name == "ports"),
            "the stray sweep offered the port queue for deletion: {strays:?}"
        );
    }

    /// **A destroyed box's file claims go with it, and a live box's stay** (SKEIN-1873).
    ///
    /// A claim outliving its box tells every other box for up to an hour that a shared file is
    /// being edited by nobody, and a box re-created under the name would read the old claims as its
    /// own.
    ///
    /// **What would make this fail**: the row of `.skein/claims/requests/` missing from
    /// `state::belongs` — *"a destroyed box's file claims outlived it"*.
    #[test]
    fn a_destroyed_boxs_file_claims_go_with_it_and_a_live_boxs_stay() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-other"], &[]);
        let gone_claims = drop_box("claims", "web-main");
        let live_claims = drop_box("claims", "web-other");
        for claims in [&gone_claims, &live_claims] {
            std::fs::create_dir_all(claims).unwrap();
            std::fs::write(claims.join("0123abcd"), "{}").unwrap();
        }
        assert!(
            gone_claims.join("0123abcd").exists()
                && gone_claims.starts_with(root.join(".skein/claims")),
            "the fixture claim was never planted in the claims queue: {}",
            gone_claims.display()
        );

        let gone = forget_departed_box("web-main").expect("a box that is gone is answerable");
        assert!(
            !gone_claims.exists(),
            "a destroyed box's file claims outlived it: {gone:?}"
        );
        assert!(
            live_claims.join("0123abcd").exists(),
            "destroying one box took another box's file claims"
        );
    }

    /// **The claims queue, with claims in it, is never offered as a stray** (SKEIN-1873).
    ///
    /// **What would make this fail**: [`crate::claims::claims_dir`] missing from
    /// `installed_substrate_dirs` — *"the stray sweep offered the claims queue for deletion"*.
    #[test]
    fn the_claims_queue_is_not_offered_as_a_stray() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &["target-gone"]);
        let claims = drop_box("claims", "web-main");
        std::fs::create_dir_all(&claims).unwrap();
        std::fs::write(claims.join("0123abcd"), "{}").unwrap();

        let strays = substrate_strays().expect("a fleet with a box is answerable");
        assert!(
            strays.iter().any(|s| s.name == "target-gone"),
            "the sweep did not run at all: {strays:?}"
        );
        assert!(
            !strays.iter().any(|s| s.name == "claims"),
            "the stray sweep offered the claims queue for deletion: {strays:?}"
        );
    }

    /// **What a departed box left behind is named with its cost and a command, and nothing is
    /// removed** (SKEIN-1242).
    ///
    /// The fixture is the owner's fleet in small: a live box with a record and a resize copy, a
    /// departed box with a record and git tokens, and a `save-` copy that somebody asked for.
    ///
    /// **What would make this fail**: [`departed_box_records`] not subtracting [`live_box_names`] —
    /// *"a live box's record is offered as departed"*; [`resize_backups`] taking a `save-` copy —
    /// *"a save somebody asked for is offered as a resize copy"*; the report removing what it
    /// names — *"the report removed"*.
    #[test]
    fn space_a_departed_box_left_is_named_with_the_command_and_nothing_is_removed() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let state = crate::state::boxes::root(&crate::config::skein_home());
        std::fs::create_dir_all(state.join("web-main")).unwrap();
        std::fs::write(
            state.join("web-main/resize-20260805T1.tar"),
            vec![0u8; 3000],
        )
        .unwrap();
        std::fs::write(state.join("web-main/save-20260901T1.tar"), vec![0u8; 3000]).unwrap();
        std::fs::create_dir_all(state.join("web-gone/git-tokens")).unwrap();
        std::fs::write(
            state.join("web-gone/git-tokens/o%2Fweb"),
            "skein-test-token",
        )
        .unwrap();
        std::fs::create_dir_all(state.join("web-gone/projects")).unwrap();
        std::fs::write(state.join("web-gone/projects/talk.jsonl"), vec![1u8; 5000]).unwrap();

        let departed = departed_box_records().expect("the live set is readable");
        assert_eq!(
            departed.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["web-gone"],
            "a live box's record is offered as departed, or the departed one is missed"
        );
        assert!(
            departed[0].tokens,
            "the departed box's git tokens were not noticed"
        );
        let backups = resize_backups().expect("the live set is readable");
        assert_eq!(
            backups.iter().map(|b| b.path.as_str()).collect::<Vec<_>>(),
            [state
                .join("web-main/resize-20260805T1.tar")
                .to_str()
                .unwrap()],
            "a save somebody asked for is offered as a resize copy, or the resize copy is missed"
        );

        let mut docker = |args: &[&str]| -> Result<String, String> {
            assert_eq!(args, ["system", "df", "--format", "{{json .}}"]);
            Ok(concat!(
                r#"{"Active":"3","Reclaimable":"1GB (50%)","Size":"2GB","TotalCount":"4","Type":"Images"}"#,
                "\n",
                r#"{"Active":"82","Reclaimable":"19.45GB (55%)","Size":"35GB","TotalCount":"167","Type":"Local Volumes"}"#,
                "\n"
            )
            .to_string())
        };
        let volumes = docker_volumes(&mut docker);
        let (line, offers) = reclaimable_report(Ok(departed), Ok(backups), volumes);
        assert!(
            line.contains("19.45GB (55%)") && line.contains("resize"),
            "the line does not say each kind: {line}"
        );
        let all = offers.join("\n");
        for command in [
            format!(
                "rm -rf {}",
                sh_quote(state.join("web-gone/git-tokens").to_str().unwrap())
            ),
            format!(
                "rm -rf {}",
                sh_quote(state.join("web-gone").to_str().unwrap())
            ),
            format!(
                "rm -f {}",
                sh_quote(
                    state
                        .join("web-main/resize-20260805T1.tar")
                        .to_str()
                        .unwrap()
                )
            ),
            "docker volume prune -a".to_string(),
        ] {
            assert!(
                all.contains(&command),
                "no `{command}` in the offers:\n{all}"
            );
        }
        assert!(
            all.contains("85 volumes"),
            "the unused count is not total less active:\n{all}"
        );
        for kept in [
            "web-gone/git-tokens/o%2Fweb",
            "web-gone/projects/talk.jsonl",
            "web-main/resize-20260805T1.tar",
        ] {
            assert!(state.join(kept).exists(), "the report removed {kept}");
        }
    }

    /// **No live box at all is a refusal, not an offer of every record** (SKEIN-1242), and a
    /// reading that could not be taken is said rather than read as nothing to reclaim.
    ///
    /// **What would make this fail**: dropping the `live.is_empty()` refusal from
    /// [`departed_box_records`] — *"with no box visible, a record was offered"*; or
    /// [`reclaimable_report`] dropping an `Err` — *"an unread reading reads as nothing"*.
    #[test]
    fn with_no_box_visible_no_record_is_offered_and_the_line_says_why() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (_root, _pins) = pinned_fleet(&dir);
        let state = crate::state::boxes::root(&crate::config::skein_home());
        std::fs::create_dir_all(state.join("web-main/projects")).unwrap();
        let departed = departed_box_records();
        assert!(
            departed.is_err(),
            "with no box visible, a record was offered: {departed:?}"
        );
        let (line, offers) =
            reclaimable_report(departed, Ok(vec![]), Err("docker: not found".to_string()));
        assert!(offers.is_empty(), "something was offered: {offers:?}");
        assert!(
            line.contains("not read") && line.contains("docker: not found"),
            "an unread reading reads as nothing: {line}"
        );
    }

    /// **A destroyed box's failed start is not the next box's** (SKEIN-760).
    ///
    /// The box failed a start, so `starts/web-main.err` and `.step` say why and where. It is
    /// destroyed — its tree goes, as `destroy_script` takes it, and the sweep runs — and a box is
    /// created again under the same name. That new box must read as having no failure at all: not
    /// the reason, not the step, and not a row on the board kept for a failed create.
    ///
    /// The failure is asserted present before the destroy, since an absence that was never a
    /// presence proves nothing.
    ///
    /// **What would make this fail**: [`forget_departed_box`] not clearing the start records —
    /// every assertion after the recreate goes red, the first being *"the new web-main reports the
    /// destroyed one's failure"*.
    #[test]
    fn a_destroyed_boxs_failed_start_is_not_reported_for_a_new_box_of_its_name() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        remember_start_failure("web-main", "the clone timed out");
        std::fs::write(
            crate::state::starts::step(&skein_home(), "web-main"),
            "clone",
        )
        .unwrap();
        assert_eq!(
            start_failure_now("web-main").as_deref(),
            Some("the clone timed out"),
            "the failure was never recorded, so its absence below would prove nothing"
        );
        assert_eq!(last_failed_step("web-main").map(|s| s.key), Some("clone"));

        std::fs::remove_dir_all(root.join("web-main")).unwrap();
        forget_departed_box("web-main").expect("a box that is gone is answerable");
        plant_fleet(&root, &["web-main"], &[]);

        assert_eq!(
            start_failure_now("web-main"),
            None,
            "the new web-main reports the destroyed one's failure"
        );
        assert_eq!(
            failed_start_step("web-main").map(|v| v.step),
            None,
            "the new web-main reports the step the destroyed one failed at"
        );
        assert!(
            boxes_with_start_records().is_empty(),
            "the board keeps a failed-create row for a name whose box was destroyed"
        );
    }

    /// The offer is a line and a command, and **running it is the reader's move**.
    ///
    /// The property is not about the wording: it is that the directory is still there afterwards.
    /// "Inform and offer, never perform" is only checkable as an absence of the performing.
    ///
    /// **What would make this fail**: `stray_advice` (or the sweep) removing what it found — the
    /// existence assertion goes red. Watched, with a `remove_dir_all` added to `stray_advice`.
    #[test]
    fn the_offer_hands_over_a_command_and_deletes_nothing_itself() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &["target-gone"]);

        assert_eq!(
            stray_advice(&[]),
            None,
            "there is nothing to say about nothing"
        );

        let strays = substrate_strays().expect("a fleet with a box is answerable");
        let offer = stray_advice(&strays).expect("a stray was found, so there is something to say");
        let path = root.join(".skein/target-gone");
        assert!(
            offer.contains(&path.display().to_string()),
            "the command does not name the directory it is about, so it cannot be pasted: {offer}"
        );
        assert!(
            offer.contains("rm -rf"),
            "the offer names a problem and no way out of it: {offer}"
        );
        // One stray, and the sentence has to read like it. A count is the first thing anybody
        // looks at on a line about a full disk, and "1 directories ... are" reads as a bug in the
        // thing reporting the bug.
        assert!(
            offer.starts_with("1 directory ") && offer.contains(" is neither"),
            "the offer does not agree with itself about how many it found: {offer}"
        );
        assert!(
            path.is_dir(),
            "{} was removed by a report — the one thing this must never do",
            path.display()
        );
    }

    // ───── build output for a tree that is gone: `orphaned_builds`, `orphaned_build_advice` ─────

    /// A cargo build directory inside a live box, built from `tree` under that box.
    ///
    /// The marker file is what makes it a build directory as far as [`cargo_targets`] is
    /// concerned, and the `.d` file is written the way cargo writes one — `make` syntax, outputs
    /// before the colon, absolute source paths after it. Both halves are the fixture because both
    /// halves are the derivation.
    fn plant_build(box_dir: &std::path::Path, build: &str, built_from: &str, refs: usize) {
        let dir = box_dir.join(build);
        let deps = dir.join("debug/deps");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(dir.join(CARGO_TARGET_MARKER), "{}").unwrap();
        std::fs::write(deps.join("libthing.rlib"), vec![7u8; 40_000]).unwrap();
        let src = box_dir.join(built_from);
        let sources = (0..refs)
            .map(|i| format!("{}/src/f{i}.rs", src.display()))
            .collect::<Vec<_>>()
            .join(" ");
        std::fs::write(
            deps.join("thing-0123456789abcdef.d"),
            format!("/target/debug/deps/libthing.rlib: {sources}\n"),
        )
        .unwrap();
    }

    /// A build directory whose sources are not on disk is named, with the tree that is missing.
    ///
    /// **What would make this fail**: dropping the `!Path::exists(tree)` filter in
    /// `orphaned_builds`, so that no tree is ever "gone" and the sweep has nothing to report.
    /// Watched — see the report; the assertion below failed with `[]`.
    #[test]
    fn a_build_directory_whose_source_tree_is_gone_is_named_with_that_tree() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        // `wt-1140` is never created, which is the whole of what makes this build output dead.
        plant_build(&root.join("web-main"), "target-wt1140", "wt-1140", 9);

        let found = orphaned_builds().expect("a fleet with a box is answerable");

        assert_eq!(
            found
                .iter()
                .map(|b| b.built_from.as_str())
                .collect::<Vec<_>>(),
            vec![root.join("web-main/wt-1140").display().to_string()],
            "the sweep did not name the build output of a worktree that is gone, so nothing would \
             ever reclaim it: {found:?}"
        );
        assert!(
            found[0].bytes >= 40_000,
            "the build directory is reported at {} bytes, which cannot include the 40,000-byte \
             artefact planted in it — a size nobody can act on is not a report",
            found[0].bytes
        );
        assert_eq!(
            (found[0].naming, found[0].of),
            (9, 9),
            "the count of references that name the missing tree is wrong, and that count is what a \
             reader weighs a `rm -rf` against: {found:?}"
        );
    }

    /// A build directory whose tree is still there is left alone — **and the same directory is
    /// named the moment that tree goes**, which is what makes the first half an assertion rather
    /// than a coincidence.
    ///
    /// This is the direction that deletes somebody's work. On the fleet this was measured against,
    /// one box held `target-wt1140` (5.9 GiB, dead) and `target-private` (4.0 GiB, live) side by
    /// side, written on the same day, and neither the name nor the age tells them apart.
    ///
    /// **What would make this fail**: inverting that existence filter to report trees that *are*
    /// on disk. Watched — see the report; the first assertion named the live directory.
    #[test]
    fn a_build_directory_whose_source_tree_is_still_there_is_left_alone_until_it_goes() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        // `plant_fleet` made `web-main/tree`, so this build directory's sources are all present.
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        plant_build(&box_dir, "target-private", "tree", 9);

        let while_live = orphaned_builds().expect("a fleet with a box is answerable");
        assert!(
            while_live.is_empty(),
            "a build directory was called orphaned while the tree it names is on disk — this is \
             the report that puts a live box's work in a `rm -rf` a person is invited to paste: \
             {while_live:?}"
        );

        std::fs::remove_dir_all(box_dir.join("tree")).unwrap();

        let once_gone = orphaned_builds().expect("a fleet with a box is answerable");
        assert_eq!(
            once_gone
                .iter()
                .map(|b| b.path.as_str())
                .collect::<Vec<_>>(),
            vec![box_dir.join("target-private").display().to_string()],
            "the same directory is still unnamed after the tree it was built from was removed, so \
             the silence above proved nothing: {once_gone:?}"
        );
    }

    /// **A build directory that names a tree in use is not offered, whatever else it names**
    /// (SKEIN-2082): one built from two trees, and one that lives in the tree it is built from.
    /// Each is named once no tree of it is left.
    ///
    /// **What would make this fail**: `orphaned_builds` calling a build directory dead at the first
    /// tree of it that is gone, or `build_sources` leaving out the tree the directory lives in.
    #[test]
    fn a_build_directory_with_one_tree_still_in_use_is_not_offered() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        let second = |build: &str, tree: &str| {
            let source = box_dir.join(tree).join("src/lib.rs");
            std::fs::write(
                box_dir
                    .join(build)
                    .join("debug/deps/other-0123456789abcdef.d"),
                format!("out: {}\n", source.display()),
            )
            .unwrap();
        };
        std::fs::create_dir_all(box_dir.join("wt-live/src")).unwrap();
        plant_build(&box_dir, "target-shared", "wt-gone", 9);
        second("target-shared", "wt-live");
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        plant_build(&box_dir, "tree/target", "wt-gone", 9);
        second("tree/target", "tree");

        let offered = || -> Vec<(String, usize, usize)> {
            let mut found: Vec<_> = orphaned_builds()
                .expect("a fleet with a box is answerable")
                .into_iter()
                .map(|b| (b.path, b.naming, b.of))
                .collect();
            found.sort();
            found
        };
        assert_eq!(
            offered(),
            [],
            "a build directory was offered for `rm -rf` while a tree it is built from is on disk"
        );

        std::fs::remove_dir_all(box_dir.join("wt-live")).unwrap();
        second("tree/target", "wt-gone");
        let at = |build: &str| box_dir.join(build).display().to_string();
        assert_eq!(
            offered(),
            [(at("target-shared"), 9, 10), (at("tree/target"), 10, 10)],
            "with every tree gone the same directories are still unnamed, so the silence above \
             proved nothing"
        );
    }

    /// A directory that merely *looks* like build output is never examined, and never offered.
    ///
    /// The point of the test is the thing it refuses to do. `target-keepme` here is named exactly
    /// like the real strays, is exactly as old, and names a tree that does not exist — everything a
    /// name match or an age check would fire on. It carries no [`CARGO_TARGET_MARKER`], so cargo
    /// never made it, so skein says nothing about it.
    ///
    /// **What would make this fail**: finding build directories by a `target` name prefix instead
    /// of by cargo's marker. Watched — see the report; `target-keepme` was named for deletion.
    #[test]
    fn a_directory_that_only_looks_like_build_output_is_never_offered() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        // Real build output, so a sweep that found nothing at all cannot pass this test.
        plant_build(&box_dir, "target-wt1140", "wt-1140", 9);
        // Somebody's notes, under a name that matches every stray on the fleet.
        let decoy = box_dir.join("target-keepme");
        std::fs::create_dir_all(decoy.join("debug/deps")).unwrap();
        std::fs::write(
            decoy.join("debug/deps/thing-0123456789abcdef.d"),
            format!("out: {}/wt-gone/src/f.rs\n", box_dir.display()),
        )
        .unwrap();

        let found = orphaned_builds().expect("a fleet with a box is answerable");

        assert_eq!(
            found.iter().map(|b| b.path.as_str()).collect::<Vec<_>>(),
            vec![box_dir.join("target-wt1140").display().to_string()],
            "a directory cargo never made was offered for deletion because its name looked like \
             one that cargo did — which is the failure that cost another lane its fixtures: \
             {found:?}"
        );
        assert!(
            decoy.is_dir(),
            "{} was removed by a report — the one thing this must never do",
            decoy.display()
        );
    }

    /// No boxes at all is a refusal, not an empty sweep.
    ///
    /// Same discipline as `the_sweep_refuses_rather_than_saying_nothing_is_stranded` above and for
    /// the same reason: with no box names derived, "nothing is stranded" would be indistinguishable
    /// from "I could not tell", and the second is the truth (SKEIN-647).
    ///
    /// **What would make this fail**: returning `Ok(vec![])` when `live_box_names` is empty.
    /// Watched — see the report; `expect_err` panicked on an `Ok([])`.
    #[test]
    fn a_fleet_with_no_boxes_refuses_rather_than_reporting_nothing_stranded() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        // A build directory whose tree is gone, and no box anywhere. The bytes are real and the
        // sweep still must not answer, because it cannot say whose they are.
        std::fs::create_dir_all(root.join(".skein")).unwrap();
        let why = orphaned_builds()
            .expect_err("no box means the sweep cannot say whose build output anything is");
        assert!(
            why.contains("no boxes at all") && why.contains("Refusing"),
            "the refusal does not say what could not be derived, so a reader cannot tell it from \
             a clean fleet: {why}"
        );
    }

    /// The offer hands over a command, carries the evidence, and deletes nothing itself.
    ///
    /// **What would make this fail**: dropping `built_from` from the sentence
    /// `orphaned_build_advice` builds, leaving a reader a `rm -rf` over 5.9 GiB and no reason.
    /// Watched — see the report; the "names the tree" assertion failed.
    #[test]
    fn the_build_offer_carries_its_evidence_and_deletes_nothing() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        plant_build(&box_dir, "target-wt1140", "wt-1140", 9);

        assert_eq!(
            orphaned_build_advice(&[]),
            None,
            "there is nothing to say about nothing"
        );

        let found = orphaned_builds().expect("a fleet with a box is answerable");
        let offer =
            orphaned_build_advice(&found).expect("one was found, so there is something to say");
        let gone = box_dir.join("wt-1140");
        assert!(
            offer.contains(&gone.display().to_string()),
            "the offer does not name the tree that is missing, so it asserts a directory is dead \
             without saying why: {offer}"
        );
        assert!(
            offer.contains("which is not on disk") && offer.contains("9 of its 9"),
            "the offer states no evidence a reader can check before pasting a `rm -rf`: {offer}"
        );
        assert!(
            offer.contains("rm -rf"),
            "the offer names a problem and no way out of it: {offer}"
        );
        assert!(
            offer.starts_with("1 build directory ") && offer.contains(" names a source tree"),
            "the offer does not agree with itself about how many it found: {offer}"
        );
        assert!(
            box_dir.join("target-wt1140").is_dir(),
            "the build directory was removed by a report — the one thing this must never do"
        );
    }

    // ───── compiler output nothing has touched: `stale_builds`, `stale_build_advice` ─────

    /// Push every regular file under `dir` back by `days` whole days and an hour.
    ///
    /// The extra hour is not slack, it is the arithmetic: [`untouched_for`] truncates to whole days
    /// exactly as `find -mtime` does, so a file aged by precisely `days * 86_400` is `days` old and
    /// a threshold of `days` does **not** match it. Aging by a little more makes the fixture's age
    /// the number the test names, whatever the clock does between the two calls.
    fn age_by(dir: &std::path::Path, days: u64) {
        let when =
            std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400 + 3_600);
        let times = std::fs::FileTimes::new()
            .set_modified(when)
            .set_accessed(when);
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for kid in std::fs::read_dir(&d).unwrap().flatten() {
                let path = kid.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_times(times)
                    .unwrap();
            }
        }
    }

    /// Compiler output nothing has written in a long time is named — and a build directory a lane
    /// is still using is not, **by the same call that named the first**.
    ///
    /// The two halves are one test on purpose. A sweep that reports nothing is indistinguishable
    /// from a sweep that cannot see anything (SKEIN-647), so the silence is only worth asserting
    /// beside a fixture the same call *does* name.
    ///
    /// **What would make each fail**: dropping the `whole <= days` filter in `untouched_for`, so
    /// every file in the fleet qualifies and the fresh directory is offered too; and inverting it,
    /// so nothing old ever is. Watched — see the report.
    #[test]
    fn compiler_output_nothing_has_touched_is_named_and_a_live_build_directory_is_not() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        // `plant_fleet` made `web-main/tree`, so neither of these is an orphan: the question here
        // is age and only age.
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        plant_build(&box_dir, "target-fresh", "tree", 9);

        let nothing_old = stale_builds(5).expect("a fleet with a box is answerable");
        assert!(
            nothing_old.is_empty(),
            "a build directory a lane wrote a moment ago was offered for deletion on the strength \
             of its age — which is the offer that costs somebody their afternoon: {nothing_old:?}"
        );

        plant_build(&box_dir, "target-private", "tree", 9);
        age_by(&box_dir.join("target-private"), 12);

        let found = stale_builds(5).expect("a fleet with a box is answerable");
        assert_eq!(
            found.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
            vec![box_dir.join("target-private").display().to_string()],
            "the sweep named the wrong set: the silence above proves nothing unless this call, \
             which differs only by a directory nobody has touched in twelve days, names it and \
             nothing else: {found:?}"
        );
        assert!(
            found[0].bytes >= 40_000 && found[0].files >= 2,
            "the reclaimable figure is {} bytes in {} files, which cannot include the \
             40,000-byte artefact planted in it — a size nobody can act on is not a report",
            found[0].bytes,
            found[0].files
        );
        assert_eq!(
            found[0].oldest_days, 12,
            "the age skein reports is not the age the fixture has, so the evidence in the offer is \
             not about these files: {found:?}"
        );
        assert!(
            found[0].of >= found[0].bytes,
            "the directory is reported as smaller than the part of it being offered: {found:?}"
        );
    }

    /// A build directory reached through a link out of the box is neither stale nor orphaned
    /// output of that box, and the doctor never prints a command that deletes it.
    ///
    /// The box holds a link, `tree/elsewhere`, to a directory outside the fleet that holds a cargo
    /// target nothing has written in twelve days, built from a tree of the box that is gone. Beside
    /// it, inside the box, is a real target of the same age, so the silence about the linked one is
    /// asserted next to a call that does name something (SKEIN-647).
    ///
    /// **What would make this fail**: searching as `disk.rs` did before [`cargo_targets`], with
    /// `Path::is_dir` and the marker tested through the link. Watched, one sweep at a time: with
    /// that search put back in `stale_builds`, the first assertion failed naming
    /// `tree/elsewhere/target-out`; put back in `orphaned_builds`, the second did.
    #[test]
    fn a_build_reached_through_a_link_out_of_the_box_is_not_offered() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        plant_build(&box_dir, "target-private", "tree", 9);
        age_by(&box_dir.join("target-private"), 12);

        let outside = (dir.as_ref() as &std::path::Path).join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        plant_build(&outside, "target-out", "gone", 9);
        // Its sources name a tree inside the box that is not on disk, which is what makes a build
        // directory the box's orphan, so the orphan sweep would name it if it searched through the
        // link (`build_sources` counts only sources under the box).
        let sources = (0..9)
            .map(|i| format!("{}/src/f{i}.rs", box_dir.join("gone").display()))
            .collect::<Vec<_>>()
            .join(" ");
        std::fs::write(
            outside.join("target-out/debug/deps/thing-0123456789abcdef.d"),
            format!("/target/debug/deps/libthing.rlib: {sources}\n"),
        )
        .unwrap();
        age_by(&outside.join("target-out"), 12);
        std::os::unix::fs::symlink(&outside, box_dir.join("tree/elsewhere")).unwrap();

        let stale = stale_builds(5).expect("a fleet with a box is answerable");
        assert_eq!(
            stale.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
            vec![box_dir.join("target-private").display().to_string()],
            "the stale sweep named a build directory outside the box, reached through the box's \
             own link, and would print a `find … -delete` over it under this box's name: {stale:?}"
        );
        let orphaned = orphaned_builds().expect("a fleet with a box is answerable");
        assert!(
            orphaned.iter().all(|o| !o.path.contains("elsewhere")),
            "the orphan sweep named a build directory outside the box, reached through the box's \
             own link: {orphaned:?}"
        );
    }

    /// **What a build was made from is read off its own files** (SKEIN-2039): a link in it, to a
    /// file or to a directory, adds nothing, and a FIFO is not waited on.
    ///
    /// **What would make it fail**: `Path::is_dir`, which follows a link, or a plain read.
    #[test]
    fn a_builds_sources_are_read_only_from_its_own_files() {
        let dir = crate::testutil::tempdir();
        let (own, beside) = (dir.join("box"), dir.join("beside"));
        let build = own.join("target");
        for at in [&build, &beside] {
            std::fs::create_dir_all(at).unwrap();
        }
        let names = |tree: &str| format!("out: {}\n", own.join(tree).join("a.rs").display());
        std::fs::write(build.join("own.d"), names("mine")).unwrap();
        std::fs::write(beside.join("theirs.d"), names("theirs")).unwrap();
        std::os::unix::fs::symlink(beside.join("theirs.d"), build.join("file.d")).unwrap();
        std::os::unix::fs::symlink(&beside, build.join("dir")).unwrap();
        let fifo = build.join("fifo.d");
        crate::boxfile::plant_fifo(&fifo);
        let found = crate::boxfile::within(&fifo, "the sweep", {
            let (build, own) = (build.clone(), own.clone());
            move || build_sources(&build, &own)
        });
        let mine = own.join("mine").display().to_string();
        assert_eq!(found, [(mine, 1)].into_iter().collect());
    }

    /// **The threshold is the owner's, and setting it two ways gives two answers.**
    ///
    /// This is the whole of SKEIN-974's "it must be configurable": not that a field exists, but
    /// that what skein offers follows it. Driven through `config::load_config` and a real
    /// `config.json` rather than by passing a literal, because a constant somebody edits and
    /// rebuilds would pass an assertion written against the argument alone.
    ///
    /// **What would make this fail**: `stale_builds` ignoring its argument for a hardcoded 5 — the
    /// thirty-day assertion then names the directory anyway. Watched — see the report.
    #[test]
    fn the_age_threshold_is_a_setting_and_changing_it_changes_what_is_offered() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        plant_build(&box_dir, "target-private", "tree", 9);
        age_by(&box_dir.join("target-private"), 12);

        let offered = |days: u32| {
            std::fs::write(
                crate::state::home::config(&crate::config::skein_home()),
                format!(r#"{{"stale_build_days":{days}}}"#),
            )
            .unwrap();
            let setting = crate::config::load_config().stale_build_days;
            assert_eq!(
                setting, days,
                "the file said {days} and settings read {setting}"
            );
            stale_builds(setting)
                .expect("a fleet with a box is answerable")
                .len()
        };

        assert_eq!(
            offered(1),
            1,
            "a threshold of one day does not reach output twelve days untouched, so the setting \
             is not what decides"
        );
        assert_eq!(
            offered(30),
            0,
            "a threshold of thirty days still offers output twelve days untouched — the same \
             fleet, the same files, and the only thing that changed was the setting"
        );
        // And the default is the owner's number rather than whatever the last case wrote.
        std::fs::remove_file(crate::state::home::config(&crate::config::skein_home())).unwrap();
        assert_eq!(
            crate::config::load_config().stale_build_days,
            5,
            "a fleet with no config.json does not get the five days SKEIN-974 settled on"
        );
    }

    /// A directory that merely *looks* like build output is never examined, **however old it is**.
    ///
    /// The companion to `a_directory_that_only_looks_like_build_output_is_never_offered`, and the
    /// one that matters most for this sweep: age is the loosest evidence in this module, so the
    /// thing it is allowed to qualify has to be pinned by something else. `notes` here is twelve
    /// days old and full of files, which is everything an age check on its own would fire on. It
    /// carries no [`CARGO_TARGET_MARKER`], so cargo never made it, so skein says nothing about it.
    ///
    /// **What would make this fail**: walking every directory in a box rather than starting from
    /// cargo's marker. Watched — see the report; `notes` was named for deletion.
    #[test]
    fn age_never_selects_a_directory_cargo_did_not_make() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        // Real, old build output, so a sweep that found nothing at all cannot pass this test.
        plant_build(&box_dir, "target-private", "tree", 9);
        // Somebody's twelve-day-old working notes, which no build would ever regenerate.
        let keep = box_dir.join("notes");
        std::fs::create_dir_all(keep.join("debug/deps")).unwrap();
        std::fs::write(keep.join("debug/deps/draft.rlib"), vec![7u8; 40_000]).unwrap();
        age_by(&box_dir, 12);

        let found = stale_builds(5).expect("a fleet with a box is answerable");

        assert_eq!(
            found.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
            vec![box_dir.join("target-private").display().to_string()],
            "an old directory cargo never made was offered for deletion, which is the failure \
             every rule in this module exists to prevent — and here the only evidence was its \
             age: {found:?}"
        );
        assert!(
            keep.join("debug/deps/draft.rlib").is_file(),
            "a report removed somebody's file — the one thing this must never do"
        );
    }

    /// The two ways this sweep can come up empty are refusals, not answers.
    ///
    /// No box is [`orphaned_builds`]' refusal and the same one. A threshold of zero is this
    /// sweep's own: it would qualify every artefact in the fleet, so offering "everything" is the
    /// answer skein must not give, and `0` is instead how the owner turns the offer off.
    ///
    /// **What would make each fail**: returning `Ok(vec![])` for a fleet with no boxes, and
    /// treating `0` as an ordinary threshold. Watched — see the report; with `0` accepted the
    /// sweep returned the fresh build directory.
    #[test]
    fn no_boxes_and_a_zero_threshold_are_both_refusals() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        std::fs::create_dir_all(root.join(".skein")).unwrap();
        let why = stale_builds(5)
            .expect_err("no box means the sweep cannot say whose build output anything is");
        assert!(
            why.contains("no boxes at all") && why.contains("Refusing"),
            "the refusal does not say what could not be derived, so a reader cannot tell it from a \
             clean fleet: {why}"
        );

        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        plant_build(&box_dir, "target-fresh", "tree", 9);
        let zero = stale_builds(0)
            .expect_err("zero days would qualify the artefact cargo wrote a second ago");
        assert!(
            zero.contains("zero days") && zero.contains("Refusing"),
            "the refusal does not say why zero is not a threshold: {zero}"
        );
        assert_eq!(
            stale_build_advice(
                &[StaleBuild {
                    path: box_dir.join("target-fresh").display().to_string(),
                    bytes: 40_000,
                    files: 1,
                    of: 40_000,
                    oldest_days: 12,
                }],
                0
            ),
            None,
            "the offer spoke on a fleet whose owner set the threshold to zero to switch it off"
        );
    }

    /// The offer says out loud that its evidence is the weak kind, hands over a command that names
    /// the same days the figures came from, and deletes nothing.
    ///
    /// **Why the wording is an assertion.** [`orphaned_build_advice`] can tell a reader *why* a
    /// directory is dead; this one cannot, and a reader who cannot tell the two offers apart will
    /// weigh them the same. The only thing that makes an age admissible here at all is that being
    /// wrong costs a rebuild rather than work, so that has to be in the sentence rather than in a
    /// doc comment nobody staring at a full disk will read.
    ///
    /// **What would make each fail**: dropping the "weaker kind" clause; printing a `-mtime` that
    /// is not the threshold the figures were derived from, so a reader checking the command finds
    /// a different set of files. Watched — see the report.
    #[test]
    fn the_stale_offer_says_its_evidence_is_the_weak_kind_and_deletes_nothing() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (root, _pins) = pinned_fleet(&dir);
        plant_fleet(&root, &["web-main"], &[]);
        let box_dir = root.join("web-main");
        std::fs::create_dir_all(box_dir.join("tree/src")).unwrap();
        plant_build(&box_dir, "target-private", "tree", 9);
        age_by(&box_dir.join("target-private"), 12);

        assert_eq!(
            stale_build_advice(&[], 5),
            None,
            "there is nothing to say about nothing"
        );

        let found = stale_builds(5).expect("a fleet with a box is answerable");
        let offer =
            stale_build_advice(&found, 5).expect("one was found, so there is something to say");

        assert!(
            offer.contains("weaker kind") && offer.contains("slower rebuild and never work"),
            "the offer does not say that this evidence is the weak one, so a reader weighs it the \
             same as a directory skein can prove is dead: {offer}"
        );
        assert!(
            offer.contains("the oldest 12 days") && offer.contains("nothing has touched in 5 days"),
            "the offer states no evidence a reader can check before deleting anything: {offer}"
        );
        assert!(
            offer.contains("stale_build_days"),
            "the offer never says the threshold is the reader's to change, so an offer they \
             disagree with has no answer but to ignore it: {offer}"
        );
        let command = offer
            .lines()
            .find(|l| l.trim_start().starts_with("find "))
            .unwrap_or_else(|| panic!("the offer names a problem and no way out of it: {offer}"));
        assert!(
            command.contains("-mtime +5") && command.contains("-type f"),
            "the command does not select the files the figures above it were derived from, so a \
             reader who runs it reclaims a different amount than skein said: {command}"
        );
        assert!(
            command.contains(&box_dir.join("target-private").display().to_string()),
            "the command does not name what the sentence above it named: {command}"
        );
        assert!(
            box_dir
                .join("target-private/debug/deps/libthing.rlib")
                .is_file(),
            "a report removed the artefact it was reporting — the one thing this must never do"
        );
    }

    /// Every `.skein/<name>` the code spells is either a directory the sweep knows as skein's own
    /// or a file the sweep never looks at, and **a new one that is neither fails here**.
    ///
    /// It reads the source because the defect is a directory nobody has written yet: no run of
    /// today's code makes it, and the cost of missing it is skein's own files in a `rm -rf`.
    ///
    /// This is the guard that lets `substrate_strays` offer a `rm -rf` at all. Its shape is
    /// `tests/ui/harness/leaks.mjs`: derive the names from the call sites, print them, and refuse
    /// to run rather than pass when the derivation finds none — because a scan that has stopped
    /// matching anything is indistinguishable from a clean tree by its result alone (SKEIN-647).
    ///
    /// **What would make this fail**: a seventh directory under `.skein` that
    /// `installed_substrate_dirs` does not return. Watched, by adding one more `fleet_root()`-
    /// anchored path function spelling `attic` to this file: the scan found it, it was in neither
    /// set, and the test named it. The doc cannot quote that line — this scan reads comments too,
    /// which is how the experiment was caught a second time.
    #[test]
    fn substrate_names_the_code_spells_are_all_accounted_for() {
        let _lock = env_lock();
        let dir = crate::testutil::tempdir();
        let (_root, _pins) = pinned_fleet(&dir);

        /// The names skein installs in `.skein` that are FILES. Being a list is safe only because
        /// the scan below is what decides: a name the code gains and this does not carry fails, and
        /// a name this carries and the code has dropped fails too.
        ///
        /// `server.tmux` left this list with SKEIN-529, when the socket moved under `private/` on
        /// both sides, and is here for `review-github.token`'s reason: `heal_fleet` spells the OLD
        /// path to remove the socket file a fleet from before the move still has there
        /// (SKEIN-1513).
        /// `review-github.token` stays because `stale_sandbox_secrets` still spells the OLD path it
        /// exists to delete, and `fleet-agent.token` for the same reason (SKEIN-2014).
        const FILES: &[&str] = &[
            "box-session.sh",
            "fleet-agent.token",
            "fleet-size",
            "git-credential-skein",
            "receive-mode",
            "release-state",
            "review-github.token",
            "server-doorway.py",
            "server.door",
            "server.tmux",
            "skein",
            "skein-home",
            "skein-link-browsers.sh",
            "skein-server",
            "skein-startup.sh",
            "source-ref",
            "start-door.sh",
        ];

        // The name that follows an anchor, up to the next character a filename cannot hold. A
        // trailing `.new` is the atomic-install temporary of the name beside it (`bootstrap.sh`
        // writes `$skein_dir/skein-home.new` and renames), not a name of its own.
        fn names_after(text: &str, anchor: &str, into: &mut std::collections::BTreeSet<String>) {
            let mut rest = text;
            while let Some(at) = rest.find(anchor) {
                rest = &rest[at + anchor.len()..];
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || ".-_".contains(*c))
                    .collect();
                if !name.is_empty() {
                    into.insert(name.trim_end_matches(".new").to_string());
                }
            }
        }

        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut spelled: std::collections::BTreeSet<String> = Default::default();
        // Rust spells it `format!("{}/.skein/<name>", fleet_root())`. The `{}` is what keeps a
        // fixture's absolute `/boxes/.skein/...` string — this file's own tests have several — out
        // of a scan that is meant to read production.
        let mut sources = Vec::new();
        walk(&repo.join("src"), &mut sources);
        for path in sources {
            if path.extension().is_some_and(|e| e == "rs") {
                names_after(
                    &std::fs::read_to_string(&path).unwrap_or_default(),
                    "{}/.skein/",
                    &mut spelled,
                );
            }
        }
        // The shell halves: the launcher, which spells the root as a variable, and the installer,
        // which keeps it in `skein_dir`. Anchored exactly, because both files also discuss the
        // HOST's `~/.skein` — a looser anchor reads `boxes` and `repos` out of a comment.
        for (file, anchors) in [
            (
                "src/box-session.sh",
                &["${SKEIN_FLEET_ROOT:-/boxes}/.skein/"][..],
            ),
            (
                "bootstrap.sh",
                &["$fleet_root/.skein/", "/boxes/.skein/", "$skein_dir/"][..],
            ),
        ] {
            let text = std::fs::read_to_string(repo.join(file)).expect(file);
            for anchor in anchors {
                names_after(&text, anchor, &mut spelled);
            }
        }

        eprintln!("substrate names the code spells: {spelled:?}");
        assert!(
            spelled.len() > 10,
            "the scan found {} names under `.skein` and the fleet has always had more than ten — \
             the way the code spells that path has changed and this test now reads nothing, which \
             is green about anything: {spelled:?}",
            spelled.len()
        );

        let installed = installed_substrate_dirs();
        let loose: Vec<&String> = spelled
            .iter()
            .filter(|n| !installed.contains(*n) && !FILES.contains(&n.as_str()))
            .collect();
        assert!(
            loose.is_empty(),
            "the code puts {loose:?} in `.skein` and `substrate_strays` classifies them as \
             neither its own nor a box's — so it would offer a `rm -rf` naming skein's own \
             installation. Add each to `installed_substrate_dirs` if it is a directory, or to \
             FILES here if it is a file."
        );
        for name in installed
            .iter()
            .map(String::as_str)
            .chain(FILES.iter().copied())
        {
            assert!(
                spelled.contains(name),
                "{name} is carried as something skein installs and nothing in the code spells it \
                 any more, so this test is asserting against a fleet that no longer exists. Found: \
                 {spelled:?}"
            );
        }
    }

    #[test]
    fn disk_usage_reads_dus_own_output_and_ignores_anything_else() {
        let got = parse_disk_usage(
            "3483\t/boxes/PROJ-S6/\n21\t/boxes/bridge-a-b-master/\ndu: cannot access 'x'\n\n",
        );
        assert_eq!(got.get("PROJ-S6"), Some(&3483));
        assert_eq!(got.get("bridge-a-b-master"), Some(&21));
        assert_eq!(got.len(), 2, "a stray line became a box: {got:?}");
    }

    /// **The fleet root is quoted and the glob is not** (FLEET-7).
    ///
    /// `fleet_root()` reads `$SKEIN_FLEET_ROOT`, which an operator sets and this file treats as
    /// untrusted, and it was interpolated raw here, the one such site in a file that quotes
    /// everything else. A `[` in the path is enough: bash reads it as a character class, the
    /// pattern matches nothing, the word is passed through unexpanded, `du` fails on a path that
    /// does not exist and `2>/dev/null` makes the whole thing look like a fleet using no disk.
    ///
    /// Run rather than read, because what has to hold is that the *glob still globs* after the
    /// quoting — a fix that quoted the whole word would pass a source-shaped assertion and report
    /// nothing for every fleet.
    #[test]
    fn a_fleet_root_with_a_glob_character_in_it_still_reports_every_boxs_disk() {
        let dir = crate::testutil::tempdir();
        // `[e]` matches the literal `e` as a class, so an unquoted pattern misses this directory
        // while a quoted one finds it — the smallest character that tells the two apart.
        let root = (dir.as_ref() as &std::path::Path).join("box[e]s");
        for name in ["web-main", "api-worker"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("blob"), vec![0u8; 4096]).unwrap();
        }
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(disk_usage_script(&root.display().to_string()))
            .output()
            .expect("bash");
        let got = parse_disk_usage(&String::from_utf8_lossy(&out.stdout));
        assert!(
            got.contains_key("web-main") && got.contains_key("api-worker"),
            "a `[` in the fleet root left every box unmeasured, and silently: {got:?}"
        );
    }

    /// **A space in the fleet root breaks the unquoted form too** (FLEET-7), by word-splitting
    /// rather than by glob-parsing: `du -sxm {root}/*/` split into two words at the space, `du`
    /// stat'd two paths that do not exist, and `2>/dev/null` hid the failure the same way the `[`
    /// case did. Quoting the root rejoins it into one word while leaving `*` outside the quotes
    /// free to still glob — the same distinction the sibling test above checks for `[`.
    #[test]
    fn a_fleet_root_with_a_space_in_it_still_reports_every_boxs_disk() {
        let dir = crate::testutil::tempdir();
        let root = (dir.as_ref() as &std::path::Path).join("box es");
        for name in ["web-main", "api-worker"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("blob"), vec![0u8; 4096]).unwrap();
        }
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(disk_usage_script(&root.display().to_string()))
            .output()
            .expect("bash");
        let got = parse_disk_usage(&String::from_utf8_lossy(&out.stdout));
        assert!(
            got.contains_key("web-main") && got.contains_key("api-worker"),
            "a space in the fleet root left every box unmeasured, and silently: {got:?}"
        );
    }
}
