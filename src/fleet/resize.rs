//! Archive and restore: saving every box out of the sandbox, the census that must succeed first,
//! and the line that puts a box back.

use super::*;

pub(super) fn box_archive(name: &Name, run: &str) -> String {
    crate::state::boxes::archive(&skein_home(), name.as_str(), run)
        .display()
        .to_string()
}

/// Copy one box out of the sandbox, whole, onto the host.
///
/// A **byte copy, not a reconstruction.** The snapshot this replaced (deleted by
/// SKEIN-1289) wrote a git bundle, two patches and a tarball of untracked files, from which the box
/// was rebuilt on a fresh clone — that is the right
/// shape for a migration, where the destination is a different sandbox and often a different repo
/// state. It is the wrong shape here, where the destination is the same box in a rebuilt VM: the
/// reconstruction is slower (it re-clones), less faithful (the box comes back reassembled rather
/// than as it was), and it is where the fragility lives — the restore marker, the launch-spec
/// rewrite, the transcript realignment. `tar` has none of that, and carries `/tmp` besides, so a
/// resize is invisible to whatever the agent had half-finished there.
///
/// Uncompressed on purpose. The bulk of a box is git objects and `node_modules`, which are already
/// compressed; gzip would spend minutes of CPU to save little, where the write itself is seconds.
///
/// Sockets need no exclusion — `tar` skips them with a warning and carries on, which is what should
/// happen to a tmux socket whose server is about to die. `anchor.pid` does need one: it names a
/// process in a VM that will not exist, and restoring it would leave a box claiming an anchor that
/// was never there.
///
/// **A copy that failed leaves no archive.** What `tar` wrote before it stopped can be the size of
/// the box, and it is no copy of it. Removed by a command of its own, so a copy that ran out of its
/// time is covered too.
///
/// Answers the archive, and what the person should know of a copy that was made.
fn archive_box(fleet: &Place, name: &Name, run: &str) -> Result<(String, String), String> {
    let archive = box_archive(name, run);
    let said = fleet
        .exec(&archive_script(name, &archive), Duration::from_secs(1800))
        .map_err(|e| {
            let left = fleet
                .exec(
                    &format!("sudo rm -f {}", sh_quote(&archive)),
                    Duration::from_secs(60),
                )
                .err()
                .map(|why| {
                    format!(
                        " What was copied before that is no save, and could not be removed: \
                         {archive} ({})",
                        why.trim()
                    )
                })
                .unwrap_or_default();
            format!("could not copy {name} out of the sandbox: {e}{left}")
        })?;
    let (changed, mb): (Vec<&str>, Vec<&str>) = said
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .partition(|l| *l == CHANGED_MEANWHILE);
    eprintln!("skein: {name} copied out ({} MiB)", mb.join(" "));
    let warning = match changed.is_empty() {
        true => String::new(),
        false => format!(
            "some of {name}'s files changed while they were being copied, so the copy may hold \
             those part way through the change; everything else is in it as it was"
        ),
    };
    Ok((archive, warning))
}

/// What [`archive_script`] prints when `tar` said that a file changed, or went, as it was read.
const CHANGED_MEANWHILE: &str = "SKEIN_CHANGED_MEANWHILE";

/// The shell [`archive_box`] runs. Its own function so what the sandbox is asked to do is testable
/// without one — the exclusions here are the difference between a box that comes back and a box that
/// comes back claiming an anchor that does not exist.
///
/// **As root, and that is not a convenience.** A box is a general-purpose machine: it holds files
/// its own user cannot read — a fixture at mode 000, a root-owned build artifact, whatever a
/// container left behind — and `tar` exits non-zero on the first one it cannot open. Under the
/// `set -e` above that aborts the copy, and one unreadable file in one box then refuses the whole
/// fleet's resize. Which is what happened: 6,494 directories left by this project's own test suite,
/// each holding one deliberately unreadable file, and a resize of eight boxes stopped on the
/// seventh with the six already copied left to clean up.
///
/// Root also makes the copy *faithful*, which is the point of a byte copy: ownership and modes come
/// back as they were rather than as whoever ran the resize.
///
/// Deliberately NOT `--ignore-failed-read`. That turns the same situation into an archive missing
/// files nobody was told about, and a box restored short of its own contents is a worse outcome
/// than a resize that refused to start.
///
/// **`tar`'s 1 is a warning and its 2 is a failure.** It exits 1 when a file changed or went as it
/// was read, which in a box that is working is ordinary, and the archive is whole. `sudo` exits 1
/// too, when it refuses, and has then written nothing: the `chown` after it is what fails.
///
/// The archive is handed back to the invoking user afterwards, so the rest of the run — `du` here,
/// and the host reading it later — does not need root to touch what root has just written.
pub(super) fn archive_script(name: &Name, archive: &str) -> String {
    format!(
        // **`rm -f` before the create, and it is not tidiness** (docs/decisions/a-box-is-covered-not-enumerated.md, R8). The archive lands in the
        // box's own state directory — it has to, because that is the one place mounted into the
        // sandbox that outlives the sandbox — and `tar -cf` FOLLOWS a symbolic link at its output
        // path. Anything that can plant one there gets root to write a tar file wherever it points.
        // The cover stops an ordinary box (its state is bound read-only inside its namespace) and
        // deliberately does not stop the workshop box, which sees every box's files by design.
        // `rm -f` unlinks the link rather than following it, so the create always writes a fresh
        // regular file.
        "set -e; mkdir -p {state}; sudo rm -f {archive}; \
         rc=0; sudo tar -C {root} --exclude=./anchor.pid --warning=no-file-ignored -cf {archive} . || rc=$?; \
         case $rc in 0) ;; 1) echo {CHANGED_MEANWHILE} ;; *) exit $rc ;; esac; \
         sudo chown \"$(id -u):$(id -g)\" {archive}; \
         du -sm {archive} | cut -f1",
        state = sh_quote(
            &crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str())
                .display()
                .to_string()
        ),
        root = sh_quote(&box_root(name)),
        archive = sh_quote(archive),
    )
}

/// Put one box back into a freshly rebuilt sandbox, exactly as it was, and drop the copy.
///
/// **Nothing calls it since the resize stopped rebuilding** (SKEIN-679), and since SKEIN-1811 there
/// is no resize in skein at all — `skein resize` refuses and prints the host lines. It is `pub`
/// rather than deleted. Two things pin it. `docs/decisions/the-warden-is-a-separate-host-service.md` §7.3 and `docs/inventory.md` name [`restore_script`]
/// as the mechanism resize keeps, and `docs/inventory.md` §2 says whatever resize becomes starts from
/// the byte copy; and the escaping-archive test in this file is what establishes that `tar` refuses a member trying to
/// leave the directory it extracts into, which is a property nobody should have to re-derive.
///
/// **SKEIN-680 landed and still does not call it, which is worth saying precisely.** [`save_boxes`]
/// hands back [`restore_script`] per box, so what a person is told to type to bring a box back is
/// the text this function would run — the street is two-way, and the second half of it is a line
/// somebody pastes into a rebuilt sandbox rather than a call from here. There is nothing in-fleet
/// left to make that call: the sandbox a restore targets is one that has just been created on the
/// host, and this skein died with the old one.
///
/// The delete is the point of doing it here rather than leaving it to a caller: an archive is the
/// size of the box, so a resize that kept them would leave gigabytes on the host every time it ran —
/// measured, 16 GiB of boxes against 61 GiB free, which is two resizes before the host is full.
/// Once `tar -x` has succeeded the bytes are back where they belong and the copy is redundant.
///
/// `set -e` is what makes that safe: the `rm` is only reached if the extraction returned zero, so a
/// resize that fails partway keeps the only copy of the box it could not restore. That copy is then
/// deliberately left behind — the caller says where it is, because at that point it is the box.
pub fn restore_box(fleet: &Place, name: &Name, archive: &str) -> Result<(), String> {
    fleet
        .exec(&restore_script(name, archive), Duration::from_secs(1800))
        .map(|_| ())
        .map_err(|e| format!("could not put {name} back: {e}"))
}

/// The shell [`restore_box`] runs. Its own function for the same reason [`archive_script`] is: the
/// ordering here — extract, *then* delete, under `set -e` — is the whole safety property.
fn restore_script(name: &Name, archive: &str) -> String {
    format!(
        // Root on the way back too, and for the matching reason: the archive holds modes and owners
        // the invoking user cannot recreate, and an unprivileged extract would either fail on them
        // or quietly hand every file to whoever ran the resize. As root, `tar` restores the
        // ownership recorded in the archive, which is what makes this a copy rather than a rebuild.
        "set -e; sudo mkdir -p {root}; sudo tar -C {root} -xf {archive}; rm -f {archive}",
        root = sh_quote(&box_root(name)),
        archive = sh_quote(archive),
    )
}

/// One box's work, and where it went — or why it did not go anywhere.
///
/// **Flat, and every field a `String`** (SKEIN-680): `skein save` prints these. (The cockpit's
/// "save every box" read them too, until it went with the old page, SKEIN-1735.)
/// An empty `error` is a box that made it out; an empty `archive` is one that did not.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SavedBox {
    pub name: String,
    /// The archive on the host — empty when the copy failed.
    pub archive: String,
    /// The shell that puts this box back into a rebuilt sandbox — empty when there is nothing to
    /// put back. It is [`restore_script`], the same text [`restore_box`] runs, rather than a
    /// sentence about it: what somebody is told to type and what skein would run then cannot drift,
    /// which is the argument [`create_line`] makes for itself.
    pub restore: String,
    /// Why this box was not copied out — empty when it was.
    pub error: String,
    /// What to know of a copy that was made — empty when there is nothing.
    pub warning: String,
}

/// Copy every box's work out of the sandbox and onto the host. **Its own act, and nothing else.**
///
/// # Why this exists
///
/// [`archive_box`] — the byte copy that is the whole of "your work is safe" — was reachable only as
/// phase 1 of the resize, which then destroyed the fleet. That is the only reason a person
/// could not simply save their work: the mechanism was there, and the one door to it led through a
/// destroy. The owner was twice offered the other shape, where a refusal archives every box first
/// and *then* hands over the destroy line, and declined it twice in the same words — "provide
/// option to save work and ask user to save it by clicking the button and when clicked show where
/// it is saved". So the archive is never a side effect of anything. **Inform and offer; never
/// perform, never withhold** ([`destroy_costs`], SKEIN-445, SKEIN-679).
///
/// # What it must not do, which is most of what it is
///
/// **It destroys nothing, stops nothing, and does not need the fleet idle.** `tar` reads; a box
/// keeps running through its own copy and an agent keeps working. That is what makes this a backup
/// rather than a checkpoint inside a lifecycle operation, and it is why it can be pressed at any
/// time — including the moment somebody realises what `sbx rm -f` is about to cost them, which is
/// the moment it exists for.
///
/// # Reported per box, never in aggregate
///
/// One failure does not end the run, and **this is where a save differs from a resize**. A resize
/// aborts on the first box it cannot read, because the boxes already copied are about to be
/// destroyed and a partial copy is lost work — "that ordering is the entire safety property of this
/// function". Nothing is destroyed here, so seven boxes on the host is strictly better than none,
/// and the eighth is *named* rather than averaged away: it is the one whose work is still only
/// inside the sandbox, and it is the one the person needs to know about.
///
/// # What it refuses, and it refuses before writing a byte
///
/// A fleet root it could not list, because a save that quietly skipped a box would report success
/// about the box it missed (SKEIN-347). A host with no room ([`room_to_copy_out`]). A name that is
/// not a box on disk, since an archive of nothing reads exactly like a save.
///
/// # What it saves is what is on disk
///
/// Every checkout in the fleet root, whether or not a placement record names it, because the work
/// is the checkout. A record with no checkout holds nothing to save and is left out, so it cannot
/// fail the run or read as lost work (SKEIN-1536).
pub fn save_boxes(only: &[String]) -> Result<Vec<SavedBox>, String> {
    let sandbox = fleet_sandbox();
    let wanted: Vec<String> = match only.is_empty() {
        true => checkouts_on_disk().map_err(|why| {
            format!(
                "could not list the boxes in {sandbox} ({why}), and a save that silently skipped \
                 one would report success about the box it missed — nothing was copied out.\n  \
                 Fix that, or name the boxes to save: `skein save <box>`."
            )
        })?,
        false => only.to_vec(),
    };
    let mut checked = Vec::with_capacity(wanted.len());
    for name in &wanted {
        // Every path skein derives for a box hangs off [`box_root`], so this is where a name
        // becomes one it will take, and what keeps a name out of the shell the copy runs —
        // `archive_script` quotes as well, and neither is meant to be load-bearing alone.
        let Some(name) = Name::new(name) else {
            return Err(format!(
                "{} Nothing was copied out.",
                crate::util::box_name_refusal(name)
            ));
        };
        // Checked against the disk rather than against `places`, and before anything is written.
        // **A checkout, not merely a directory**, which is [`census_placed_boxes`]'s own test for
        // what a box is: `tar` refuses a root that is not there, so a plain typo would be reported
        // as a copy that failed in tar's words — but it is perfectly happy to archive a directory
        // that exists and holds nothing, and that one comes back as a successful save of an empty
        // file. A save reported about work that is not in it is the one failure the report cannot
        // show you.
        if !std::path::Path::new(&box_root(&name)).join("tree").is_dir() {
            return Err(no_checkout_to_save(&name, &sandbox, &box_root(&name)));
        }
        checked.push(name);
    }
    let wanted = checked;
    if wanted.is_empty() {
        return Err(nothing_to_save(&sandbox));
    }
    let fleet = sandbox_itself(&sandbox);
    room_to_copy_out(&fleet, &wanted)?;
    // Milliseconds, not seconds. [`archive_script`] unlinks its output path before writing it, so
    // two saves that shared a run id would take turns writing one file and both report success —
    // and two presses a second apart is what a person does when they are not sure the first landed.
    let run = format!("save-{}", Utc::now().format("%Y%m%dT%H%M%S%3fZ"));
    Ok(wanted
        .iter()
        .map(|name| match archive_box(&fleet, name, &run) {
            Ok((archive, warning)) => SavedBox {
                name: name.to_string(),
                restore: restore_script(name, &archive),
                archive,
                error: String::new(),
                warning,
            },
            Err(why) => SavedBox {
                name: name.to_string(),
                archive: String::new(),
                restore: String::new(),
                error: why,
                warning: String::new(),
            },
        })
        .collect())
}

/// A save named a box with no checkout (SKEIN-752). The words were true and stopped there: the
/// step is the listing of the boxes there are, or a save with no name, which takes every checkout
/// on disk ([`checkouts_on_disk`]) and so cannot name one that is not there.
fn no_checkout_to_save(name: &str, sandbox: &str, root: &str) -> String {
    format!(
        "there is no box named {name} in {sandbox} — {root} holds no checkout, and an archive of \
         nothing reads exactly like a save. Nothing was copied out. `skein ls` lists the boxes \
         there are, and `skein save` with no name saves every one that has a checkout."
    )
}

/// A save with no name, on a fleet with no checkout on disk (SKEIN-752). It used to say no box
/// was *placed*, which is not what [`checkouts_on_disk`] counts, and stop; there is nothing to do,
/// and the sentence says so rather than leave the reader looking for the step.
fn nothing_to_save(sandbox: &str) -> String {
    format!(
        "no box in {sandbox} has a checkout, so there is nothing to save and nothing to do: no \
         box's work is in there to lose."
    )
}

/// What a save says when it could not measure the room it needs and goes on (SKEIN-752). It used
/// to hand the reader the risk and no lever; the lever is the report the save prints, which names
/// each box it could not copy and why ([`SavedBox::error`]).
const SPACE_UNMEASURED: &str = "skein: could not measure the space this needs, so it is copying \
     without that check. A box that does not fit is reported below as NOT SAVED, with why.";

/// Refuse a copy-out that would fill the host disk, before a byte of it is written.
///
/// The archives are the size of the boxes — every checkout, every `node_modules`, every `/tmp` —
/// and they land on the host's own disk. Measured here at 16 GiB of boxes against 61 GiB free,
/// which fits and is not comfortable. Running the host out of space halfway through a save leaves
/// a person holding some boxes' copies and believing they hold all of them.
///
/// A fifth over the measured size, because `du` counts what the boxes use and `tar` writes a little
/// more (headers, and no sparse-file handling).
///
/// [`save_boxes`] is the one caller since the resize that shared it went (SKEIN-1811), so the
/// refusal says what a save's refusal says: nothing was copied out. It used to take that sentence
/// from its caller, because a resize had to say the sandbox was untouched instead.
///
/// **Only the boxes being saved are measured** (SKEIN-715). It measured the whole fleet root while
/// a resize shared it, because a resize copied every box; a save copies the ones it was named, and
/// measuring the rest refused `skein save <box>` on a tight host for the size of boxes it was never
/// going to copy.
fn room_to_copy_out(fleet: &Place, boxes: &[Name]) -> Result<(), String> {
    // `key value` lines rather than three bare numbers, because the third is absent whenever no
    // leftovers exist and positional parsing would then read the free space as the leftover size.
    let script = format!(
        "echo \"boxes $(du -sxmc {roots} 2>/dev/null | tail -n 1 | cut -f1)\"; \
         echo \"free $(df -Pm {state} | awk 'NR==2{{print $4}}')\"; \
         echo \"stale $(cat {state}/*/*.tar 2>/dev/null | wc -c | awk '{{print int($1/1048576)}}')\"",
        // `-c` totals the named roots in one line, and `-x` still keeps a mount inside one out.
        roots = boxes
            .iter()
            .map(|name| sh_quote(&box_root(name)))
            .collect::<Vec<_>>()
            .join(" "),
        state = sh_quote(&crate::state::boxes::root(&crate::config::skein_home()).display().to_string()),
    );
    let out = fleet.exec(&script, Duration::from_secs(300))?;
    let read = |key: &str| -> Option<u64> {
        out.lines().find_map(|l| {
            l.trim()
                .strip_prefix(&format!("{key} "))?
                .trim()
                .parse()
                .ok()
        })
    };
    let (Some(boxes), Some(free)) = (read("boxes"), read("free")) else {
        // Unmeasurable is not the same as too small, and refusing on it would make a resize
        // impossible for anyone whose `df` says something unexpected.
        eprintln!("{}", SPACE_UNMEASURED);
        return Ok(());
    };
    let needed = boxes + boxes / 5;
    if free < needed {
        let stale = read("stale").unwrap_or(0);
        return Err(format!(
            "copying the boxes out needs about {needed} MiB and the host has {free} MiB free — \
             nothing was copied out. The boxes are {boxes} MiB.{}",
            match stale {
                0 => " Freeing space, or `skein stop`ping boxes you do not need, makes room."
                    .to_string(),
                // **Every archive under there, not only a resize's**, since [`save_boxes`] leaves
                // its copies behind on purpose — they are what a person asked for. Which kind this
                // is decides whether deleting it is tidying or throwing away the only copy of a
                // box's work, and that is a question for the person rather than for a glob.
                mib => format!(
                    " {mib} MiB of that is held by archives already under {}: saves somebody asked \
                     for, or copies from a resize that did not finish. Check which before deleting \
                     them — for a box that never came back, the copy is the box.",
                    crate::state::boxes::root(&crate::config::skein_home()).display()
                ),
            }
        ));
    }
    Ok(())
}

/// Which boxes are in `sandbox` — **or why that question could not be answered**.
///
/// [`placed_boxes`] says what it could not read, and this is the caller that cannot go on past any
/// of it: [`destroy_costs`] tells a person how many checkouts `sbx rm -f` would take, and a box
/// missing from that count is a box the person is told nothing about (SKEIN-347). EACCES on
/// `~/.skein/places`, or one record truncated to zero bytes by a crash between
/// [`crate::util::write_atomic`]'s write and its rename, is all it takes. So a `places` directory
/// that could not be listed and a record that could not be read are each an `Err` here, and the
/// only empty `Ok` is an absent `places` directory — a skein that has never started a box.
///
/// **The census is then cross-checked against the disk**, because the first half only catches a
/// record skein could not read. A record never written, or removed by hand, leaves a box with no
/// evidence in `places` at all and nothing to raise an error about. The box roots are local —
/// `local_disk_usage` walks precisely this directory — so a second and independent source of truth
/// is one listing away: a directory under [`fleet_root`] holding a `tree` is a box, whether or not
/// `places` has heard of it.
///
/// A leftover box root with no live box therefore fails the census. That is the direction to be
/// wrong in: clearing it is one `ls` and a decision by a person, and the alternative is a count
/// that leaves out a `tree` full of unpushed work.
pub(super) fn census_placed_boxes(sandbox: &str) -> Result<Vec<(Name, PlaceRecord)>, String> {
    let dir = crate::state::places::dir(&skein_home());
    let placed = placed_boxes(sandbox)?;
    if !placed.unreadable.is_empty() {
        return Err(format!(
            "{} placement record{} could not be read, so which sandbox {} in is unknown: {}",
            placed.unreadable.len(),
            if placed.unreadable.len() == 1 {
                ""
            } else {
                "s"
            },
            if placed.unreadable.len() == 1 {
                "its box is"
            } else {
                "their boxes are"
            },
            placed
                .unreadable
                .iter()
                .map(|u| format!("{} ({})", u.name, u.why))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    let found = placed.boxes;
    let root = fleet_root();
    let unaccounted: Vec<String> = checkouts_on_disk()?
        .into_iter()
        .filter(|name| !found.iter().any(|(placed, _)| placed.as_str() == name))
        .collect();
    if !unaccounted.is_empty() {
        return Err(format!(
            "{root} holds {} checkout{} that {} has no placement record for, so nothing could \
             carry {} out: {}",
            unaccounted.len(),
            if unaccounted.len() == 1 { "" } else { "s" },
            dir.display(),
            if unaccounted.len() == 1 { "it" } else { "them" },
            unaccounted.join(", ")
        ));
    }
    Ok(found)
}

/// The name of every directory in the fleet root with a checkout in it, sorted. `.skein` and
/// anything else without a `tree` is not a box, nor is a name no box can have (`util::valid_name`),
/// such as the `lost+found` of a fleet root that is a volume of its own. No fleet root at all is
/// no boxes.
pub(crate) fn checkouts_on_disk() -> Result<Vec<String>, String> {
    let root = fleet_root();
    let roots = match std::fs::read_dir(&root) {
        Ok(roots) => roots,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(crate::place::unlistable(&root, &e)),
    };
    let mut names = Vec::new();
    for entry in roots {
        let path = entry
            .map_err(|e| format!("reading an entry of {root}: {e}"))?
            .path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if crate::util::valid_name(name) && path.join("tree").is_dir() {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// The create does not write through a link somebody planted at the archive's path.
    ///
    /// `tar -cf` follows a symbolic link at its output path, and the output path is inside the box's
    /// own state directory — it has to be, since that is the one place mounted into the sandbox that
    /// outlives it. So anything able to plant a link there gets **root** to write a tar file
    /// wherever it points. The cover stops an ordinary box; the workshop box is exempt from the
    /// cover by design, which is exactly the actor this has to hold against.
    #[test]
    fn the_archive_is_not_written_through_a_link_left_at_its_path() {
        let _g = env_lock();
        // Pinned, because what this exercises resolves `config::skein_home`, which refuses an
        // unpinned test rather than answering with the real `~/.skein` (SKEIN-626).
        let skein_home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &skein_home);
        // And the fleet root beside it, for the same reason: `util::fleet_root` refuses an
        // unpinned test rather than answering `/boxes`, which on any machine running skein is the
        // live fleet (SKEIN-690).
        std::env::set_var("SKEIN_FLEET_ROOT", skein_home.join("fleet"));
        let archive = box_archive(&crate::util::Name::new("web-main").unwrap(), "resize-x");
        let script = archive_script(&crate::util::Name::new("web-main").unwrap(), &archive);
        let unlink = format!("sudo rm -f {}", sh_quote(&archive));
        assert!(
            script.contains(&unlink),
            "nothing unlinks the path first: {script}"
        );
        assert!(
            script.find(&unlink) < script.find("tar -C"),
            "the unlink happens after the archive is written, which is no unlink at all: {script}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// What `tar` does with an archive that tries to escape the directory it is extracted into.
    ///
    /// **Measured rather than assumed**, and pinned here because the restore is `sudo tar -xf` of an
    /// archive holding a box's own contents: the property that makes that safe belongs to tar and to
    /// the flags it is given, and it would vanish the day somebody added `-P`. Three escapes, all of
    /// them refused by GNU tar 1.35 with no flag asked for: a `..` member, an absolute member, and a
    /// symlink member with a file written through it.
    #[test]
    fn an_archive_cannot_write_outside_the_directory_it_is_extracted_into() {
        let home = tempdir();
        let out = home.join("out");
        let victim = home.join("victim");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(&victim).unwrap();
        let archive = home.join("escaping.tar");

        // Built by hand with python's tarfile, because `tar` itself will not create these members:
        // it names them from a tree walk, which is why the archive step is not where this risk is.
        let built = std::process::Command::new("python3")
            .arg("-c")
            .arg(format!(
                "import tarfile, io\n\
                 t = tarfile.open({archive:?}, 'w')\n\
                 for name in ['../../victim/escaped', {absolute:?}]:\n\
                 \x20   d = b'escaped'\n\
                 \x20   i = tarfile.TarInfo(name); i.size = len(d)\n\
                 \x20   t.addfile(i, io.BytesIO(d))\n\
                 l = tarfile.TarInfo('link'); l.type = tarfile.SYMTYPE; l.linkname = {victim:?}\n\
                 t.addfile(l)\n\
                 d = b'through the link'\n\
                 f = tarfile.TarInfo('link/through'); f.size = len(d)\n\
                 t.addfile(f, io.BytesIO(d))\n\
                 t.close()\n",
                archive = archive.to_string_lossy(),
                absolute = victim.join("absolute").to_string_lossy(),
                victim = victim.to_string_lossy(),
            ))
            .status();
        match built {
            Ok(s) if s.success() => {}
            _ => {
                crate::testutil::skip("no python3 to build an escaping archive by hand");
                return;
            }
        }

        let extracted = std::process::Command::new("tar")
            .arg("-C")
            .arg(&out)
            .arg("-xf")
            .arg(&archive)
            .output()
            .expect("tar");

        // Nothing outside the destination, which is the whole claim.
        assert_eq!(
            std::fs::read_dir(&victim).unwrap().count(),
            0,
            "an archive wrote outside the directory it was extracted into: {}",
            String::from_utf8_lossy(&extracted.stderr)
        );
        // And it FAILS rather than half-succeeding quietly — which matters because the restore runs
        // under `set -e`, so a tampered archive aborts the resize instead of half-restoring a box.
        assert!(
            !extracted.status.success(),
            "tar accepted an escaping archive silently: {}",
            String::from_utf8_lossy(&extracted.stderr)
        );
    }

    /// An archive is the size of the box, so keeping them is how a resize fills the host: measured,
    /// 16 GiB of boxes against 61 GiB free is two resizes before the host is full. It must go once
    /// its bytes are back — and *only* then, or a failed restore would delete the only copy.
    #[test]
    fn the_copy_is_deleted_once_it_is_back_and_never_before() {
        let _g = crate::testutil::env_lock();
        // Pinned, because what this exercises resolves `config::skein_home`, which refuses an
        // unpinned test rather than answering with the real `~/.skein` (SKEIN-626).
        let skein_home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &skein_home);
        // And the fleet root beside it, for the same reason: `util::fleet_root` refuses an
        // unpinned test rather than answering `/boxes`, which on any machine running skein is the
        // live fleet (SKEIN-690).
        std::env::set_var("SKEIN_FLEET_ROOT", skein_home.join("fleet"));
        let archive = box_archive(&crate::util::Name::new("web-main").unwrap(), "resize-x");
        let script = restore_script(&crate::util::Name::new("web-main").unwrap(), &archive);

        let (Some(extract), Some(delete)) = (script.find("tar -C"), script.find("rm -f")) else {
            panic!("a restore must both extract and delete: {script}");
        };
        assert!(
            extract < delete,
            "the copy is deleted after the extraction, never before: {script}"
        );
        assert!(
            script.starts_with("set -e;"),
            "and only if the extraction succeeded — without `set -e` a failed tar still reaches \
             the rm, which would delete the only copy of a box that did not come back: {script}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// A box holds files its own user cannot read, so both halves of the copy run as root.
    ///
    /// `tar` exits non-zero on the first file it cannot open, and under the `set -e` that makes the
    /// delete safe, that aborts the copy — so one unreadable file in one box refuses the whole
    /// fleet's resize. Which is exactly what happened: this project's own test suite had left 6,494
    /// directories under a box's `/tmp`, each holding one file at mode 000, and a resize of eight
    /// boxes stopped on the seventh with six already copied out.
    ///
    /// Root on the way back too, or the extract either fails on those same modes or quietly hands
    /// every file to whoever ran the resize — and ownership surviving is what makes this a copy
    /// rather than a rebuild.
    #[test]
    fn the_copy_runs_as_root_at_both_ends_because_a_box_is_not_all_readable_by_one_user() {
        let _g = crate::testutil::env_lock();
        // Pinned, because what this exercises resolves `config::skein_home`, which refuses an
        // unpinned test rather than answering with the real `~/.skein` (SKEIN-626).
        let skein_home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &skein_home);
        // And the fleet root beside it, for the same reason: `util::fleet_root` refuses an
        // unpinned test rather than answering `/boxes`, which on any machine running skein is the
        // live fleet (SKEIN-690).
        std::env::set_var("SKEIN_FLEET_ROOT", skein_home.join("fleet"));
        let archive = box_archive(&crate::util::Name::new("web-main").unwrap(), "resize-x");
        let out = archive_script(&crate::util::Name::new("web-main").unwrap(), &archive);
        let back = restore_script(&crate::util::Name::new("web-main").unwrap(), &archive);

        assert!(
            out.contains("sudo tar -C"),
            "an unreadable file anywhere in the box would abort the resize: {out}"
        );
        assert!(
            back.contains("sudo tar -C"),
            "the archive holds owners and modes an unprivileged extract cannot restore: {back}"
        );
        // Root wrote it, so the rest of the run — `du` here, the host reading it later — would
        // otherwise be touching a file it does not own.
        assert!(
            out.contains("sudo chown"),
            "an archive left owned by root is one the invoking user cannot clean up: {out}"
        );
        // Never `--ignore-failed-read`: that trades a resize that refused to start for a box
        // restored short of its own contents, with nobody told which files went missing.
        for script in [&out, &back] {
            assert!(
                !script.contains("ignore-failed-read"),
                "a copy that silently drops what it could not read is worse than one that stops: \
                 {script}"
            );
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A census that FAILED is not a fleet with no boxes in it** (SKEIN-347).
    ///
    /// The resize's own doc called the ordering — copy every box out, only then destroy — "the
    /// entire safety property of this function". That property rests entirely on the list being
    /// complete, and the list came from a `placed_boxes` that could not fail: `read_dir(&dir)
    /// .into_iter().flatten().flatten()` turned a read error into zero entries, and a record that
    /// would not parse was dropped. Both arrived as "no boxes", which is also what an empty fleet
    /// looks like — so a box skein could not enumerate was never archived, and then `sbx rm -f`
    /// took its VM-local checkout and its unpushed work with the sandbox. The resize is gone
    /// (SKEIN-1811); the census still counts what a destroy would take ([`destroy_costs`]).
    ///
    /// One truncated record is enough, and truncated records are manufactured by this codebase:
    /// `write_atomic` had no fsync, and a crash after its rename leaves a zero-length file.
    #[test]
    fn a_placement_record_that_will_not_parse_fails_the_census_rather_than_shrinking_it() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // **An empty fleet root of its own**, so the census's disk half agrees with an empty
        // `places` and this test is about the record half alone. It used to switch the deployment
        // off instead, which skipped the disk half entirely; there is no deployment to switch
        // (SKEIN-576), and unpinned the root is `/boxes` — the machine's live fleet (SKEIN-530).
        let root = tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", root.as_ref() as &std::path::Path);

        placed("web-main");
        placed("api-worker");
        assert_eq!(
            census_placed_boxes("skein-fleet")
                .unwrap()
                .into_iter()
                .map(|(name, _)| name.to_string())
                .collect::<Vec<_>>(),
            ["api-worker", "web-main"],
            "the census does not find the boxes that are there"
        );

        // The crash artifact: present, zero-length, unparseable.
        let record = crate::state::places::dir(home.as_ref()).join("api-worker.json");
        std::fs::write(&record, b"").unwrap();
        let why = census_placed_boxes("skein-fleet")
            .expect_err("a truncated placement record was read as one box fewer");
        assert!(
            why.contains("api-worker"),
            "the refusal has to name the record it could not read: {why}"
        );

        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// A directory the census could not LIST is the same failure one level up, and the one that
    /// takes every box at once rather than one of them.
    ///
    /// EACCES on `~/.skein/places` is not exotic: a `chmod` in the wrong place, a store restored
    /// with somebody else's ownership, a mount that came back read-protected. `read_dir`'s error
    /// flattened to an empty iterator, so the answer was "this sandbox holds no boxes" and a resize
    /// destroyed all of them.
    #[test]
    fn a_places_directory_that_cannot_be_listed_fails_the_census() {
        use std::os::unix::fs::PermissionsExt;
        // Asked before the fixture rather than of it: where mode bits bind, a `places/` that still
        // lists is a failure of this test, not a reason to excuse it (SKEIN-898).
        if !crate::testutil::mode_bits_bind() {
            crate::testutil::skip(
                "mode bits do not bind this run (root ignores them), so the fixture would not be \
                 unreadable here, the census would not be refused and nothing would be proved",
            );
            return;
        }
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // **An empty fleet root of its own**, so the census's disk half agrees with an empty
        // `places` and this test is about the record half alone. It used to switch the deployment
        // off instead, which skipped the disk half entirely; there is no deployment to switch
        // (SKEIN-576), and unpinned the root is `/boxes` — the machine's live fleet (SKEIN-530).
        let root = tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", root.as_ref() as &std::path::Path);

        placed("web-main");
        let places = crate::state::places::dir(home.as_ref());
        std::fs::set_permissions(&places, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = census_placed_boxes("skein-fleet");
        // Restored before the assertion, so a failure does not leave the tempdir guard unable to
        // clean up after itself — `testutil`'s own doc records what an unreadable leftover costs.
        std::fs::set_permissions(&places, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Cleared before the assertion too, so a failure unwinds with both put back.
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
        assert!(
            refused.is_err(),
            "a places directory that could not be listed read as a fleet with no boxes"
        );
    }

    /// A fleet that has never started a box **is** empty, and that has to keep working.
    ///
    /// The one reading of "no boxes" that is a fact rather than a failure. Written beside the
    /// refusals because a census that refused here would refuse the very first resize anybody runs.
    #[test]
    fn a_fleet_that_never_placed_a_box_takes_an_empty_census() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // **An empty fleet root of its own**, so the census's disk half agrees with an empty
        // `places` and this test is about the record half alone. It used to switch the deployment
        // off instead, which skipped the disk half entirely; there is no deployment to switch
        // (SKEIN-576), and unpinned the root is `/boxes` — the machine's live fleet (SKEIN-530).
        let root = tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", root.as_ref() as &std::path::Path);
        assert!(!crate::state::places::dir(home.as_ref()).exists());
        assert!(census_placed_boxes("skein-fleet").unwrap().is_empty());
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// The second, independent source of truth: **a checkout on disk that `places` never heard of.**
    ///
    /// The record checks above only catch a record skein could not READ. A record that was never
    /// written, or one deleted by hand, leaves a box with no evidence in `places` at all and
    /// nothing to raise an error about — the census is complete, consistent, and short by one box
    /// whose tree is about to be destroyed. In-fleet the box roots are local, so `fleet_root()` is
    /// a listing away and disagrees out loud.
    #[test]
    fn a_checkout_with_no_placement_record_stops_the_census() {
        let _g = env_lock();
        let home = tempdir();
        let root = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        let root_dir = root.as_ref() as &std::path::Path;
        std::env::set_var("SKEIN_FLEET_ROOT", root_dir);

        placed("web-main");
        for name in ["web-main", "ghost-branch"] {
            std::fs::create_dir_all(root_dir.join(name).join("tree")).unwrap();
        }
        // Not a box: `.skein` holds the launcher and the probes and has no checkout in it.
        std::fs::create_dir_all(root_dir.join(".skein")).unwrap();

        let why = census_placed_boxes("skein-fleet")
            .expect_err("a checkout with no placement record was counted as nothing at all");
        assert!(
            why.contains("ghost-branch"),
            "the refusal has to name the checkout nothing would have carried out: {why}"
        );
        assert!(
            !why.contains("web-main") && !why.contains(".skein"),
            "only the unaccounted checkout belongs in the refusal: {why}"
        );

        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A save that has nothing to copy says what to do instead** (SKEIN-752). A name with no
    /// checkout is pointed at the listing and at a save with no name, which cannot miss; a fleet
    /// with no checkout at all is told there is nothing to do.
    ///
    /// **What would make this fail:** either sentence going back to stopping at the refusal.
    #[test]
    fn a_save_with_nothing_to_copy_says_what_to_do_instead() {
        assert!(no_checkout_to_save("web-mian", "skein-fleet", "/r/web-mian").contains(
            "`skein ls` lists the boxes there are, and `skein save` with no name saves every one \
             that has a checkout"
        ));
        assert!(nothing_to_save("skein-fleet").contains("nothing to save and nothing to do"));
    }

    /// **A save given a bad name says what a name is, and one that could not measure says where
    /// a box that did not fit is reported** (SKEIN-752). The name is refused through the real
    /// [`save_boxes`], before it touches the disk.
    ///
    /// **What would make this fail:** the name refusal going back to "is not a box name", or the
    /// unmeasured line going back to "continuing" with nothing after it.
    #[test]
    fn a_save_given_a_bad_name_or_no_measure_says_what_next() {
        let _g = env_lock();
        let home = tempdir();
        let root = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        std::env::set_var("SKEIN_FLEET_ROOT", root.as_ref() as &std::path::Path);
        let refused = save_boxes(&["bad name!".to_string()]);
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
        assert!(
            refused
                .as_ref()
                .is_err_and(|why| why
                    .contains("a box name is at most 128 letters, digits, `.`, `_` and `-`")),
            "{refused:?}"
        );
        assert!(SPACE_UNMEASURED.contains("reported below as NOT SAVED, with why"));
    }
}
