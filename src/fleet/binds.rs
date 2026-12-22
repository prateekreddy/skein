//! **A box's own binds, as bwrap's words** (SKEIN-1518, slice 9 step 4): its home, the
//! `~/.local` overlay, its state, the npm prefix, its project history, its `/var/tmp`, the sudo
//! shim, its walls and what the launcher binds after them, each built from what was checked or
//! held before it, in the order bwrap is given them.
//!
//! **The start of the list is built and bound from here** (step 4): [`own_binds`], the sudo shim
//! (`fleet::boxstart::sudo_binds`, over [`sudo`] and [`sudo_shim`]) and the walls
//! ([`wall_binds`]), which `skein box-start --bwrap` runs when the launcher hands it the rest of the
//! list and bwrap is exec'd. The others are built and proved, not yet run: the launcher still
//! builds the same words from the repo's tools area on, and the tests here lift each of those
//! blocks from `box-session.sh`, run it, and hold the two equal word for word, until the verb
//! builds them too.
//!
//! **What the sandbox answers stays an input.** Whether `~/.local` is there, whether bwrap here can
//! put a writable layer over it (a probe that runs bwrap), whether the npm prefix is a directory
//! and where `sudo` resolves to are asked where the box starts. The functions take the answers, so
//! each answer can be tested both ways without a sandbox that gives it.

/// The home directories a box sees through a writable layer of its own: the sandbox's tools stay
/// visible and what a box installs over them is the box's alone. Was the launcher's `overlay_paths`.
pub const OVERLAY_PATHS: [&str; 1] = [".local"];

/// A directory under the home a box keeps on the host, in its state, rather than in the home it
/// shares: `(where in the home, the directory under the box's state)`. Its conversations, so they
/// outlive the box's home. The launcher's `.claude/projects:claude-projects`.
pub const PROJECT_HISTORY: [(&str, &str); 1] = [(".claude/projects", "claude-projects")];

/// One of [`OVERLAY_PATHS`], as the sandbox answered for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlay<'a> {
    /// Relative to the home.
    pub rel: &'a str,
    /// It is there. One that is not gets no bind.
    pub there: bool,
    /// bwrap here can put a writable layer over it. One that cannot is bound read-only instead:
    /// every tool is still there, and nothing in the box can install into it.
    pub writable: bool,
}

/// The home, held by box-start, at `$HOME`, then each of `overlays` over it.
pub fn home_binds(home: &str, home_fd: i32, overlays: &[Overlay]) -> Vec<String> {
    let mut words = vec![
        "--bind-fd".to_string(),
        home_fd.to_string(),
        home.to_string(),
    ];
    for o in overlays.iter().filter(|o| o.there) {
        let at = format!("{home}/{}", o.rel);
        let how = if o.writable {
            vec!["--overlay-src", &at, "--tmp-overlay", &at]
        } else {
            vec!["--ro-bind", &at, &at]
        };
        words.extend(how.iter().map(|w| w.to_string()));
    }
    words
}

/// Those of `overlays` bound read-only: the box gets a warning for each, and a read-only `.local`
/// needs `~/.local/state` made in the sandbox first, for the box's state to be mounted on.
pub fn read_only<'a>(overlays: &[Overlay<'a>]) -> Vec<&'a str> {
    overlays
        .iter()
        .filter(|o| o.there && !o.writable)
        .map(|o| o.rel)
        .collect()
}

/// The box's own state, held by box-start, at `~/.local/state`, over whatever the overlay put there.
pub fn state(home: &str, state_fd: i32) -> Vec<String> {
    vec![
        "--bind-fd".into(),
        state_fd.to_string(),
        format!("{home}/.local/state"),
    ]
}

/// The npm prefix the agent runs from, read-only at its own path, when the sandbox has one.
pub fn npm_prefix(prefix: Option<&str>) -> Vec<String> {
    prefix
        .map(|p| vec!["--ro-bind".into(), p.to_string(), p.to_string()])
        .unwrap_or_default()
}

/// Each of [`PROJECT_HISTORY`], from under the box's `state` to its place in the home.
pub fn project_history(home: &str, state: &str) -> Vec<String> {
    PROJECT_HISTORY
        .iter()
        .flat_map(|(rel, kept)| {
            [
                "--bind".to_string(),
                format!("{state}/{kept}"),
                format!("{home}/{rel}"),
            ]
        })
        .collect()
}

/// A box whose root is not under `/var/tmp` was started without its own `/var/tmp` held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoVarTmp;

/// The box's own `/var/tmp`, held by box-start, unless its root is under `/var/tmp` already, where
/// a box of a test fleet lives and the sandbox's is the one it gets.
pub fn var_tmp(root: &str, vartmp_fd: Option<i32>) -> Result<Vec<String>, NoVarTmp> {
    if root.starts_with("/var/tmp/") {
        return Ok(Vec::new());
    }
    let fd = vartmp_fd.ok_or(NoVarTmp)?;
    Ok(vec!["--bind-fd".into(), fd.to_string(), "/var/tmp".into()])
}

/// The shim over the sandbox's `sudo`, read-only from the descriptor it was written to, when the
/// sandbox has a `sudo` (resolved through its links to a regular file).
pub fn sudo(shim_fd: i32, sudo: Option<&str>) -> Vec<String> {
    sudo.map(|s| vec!["--ro-bind-fd".into(), shim_fd.to_string(), s.to_string()])
        .unwrap_or_default()
}

/// The shim's text: the box's name and the launcher's path baked in, then `body`, `sudo-shim.sh`.
/// Baked in because the shim runs in whatever shell an agent has, and an attach shell enters the
/// namespace without `$SKEIN_BOX`.
pub fn sudo_shim(box_name: &str, launcher: &str, body: &str) -> String {
    shim_text(
        "#!/bin/sh",
        &[&[("skein_box", box_name)], &[("skein_launcher", launcher)]],
        body,
    )
}

/// `s` as one word a POSIX shell reads back as `s`: as it is when nothing in it is special, quoted
/// otherwise. bash's `%q` quotes differently, with backslashes, and reads back the same.
fn shell_word(s: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./+@%:,".contains(c);
    if !s.is_empty() && s.chars().all(plain) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// The npm prefix the agent CLIs live in, where the sandbox has one.
pub const NPM_PREFIX: &str = "/usr/local/share/npm-global";

/// What [`own_binds`] binds, as `skein box-start --bwrap` is handed it: the box, its root and host
/// state directory, the sandbox's `$HOME`, and the descriptors `skein box-start --launch` held.
#[derive(Debug, Clone)]
pub struct Own<'a> {
    pub box_name: &'a str,
    pub home: &'a str,
    pub root: &'a str,
    pub state: &'a str,
    pub home_fd: i32,
    pub state_fd: i32,
    pub vartmp_fd: Option<i32>,
}

/// Whether bwrap here can put a writable layer over `at`: asked by making exactly that mount.
pub fn overlay_probe(at: &str) -> bool {
    std::process::Command::new("bwrap")
        .args([
            "--dev-bind",
            "/",
            "/",
            "--overlay-src",
            at,
            "--tmp-overlay",
            at,
            "--",
            "/bin/true",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

// The reasons for each of these, moved here from the launcher with the sections themselves
// (SKEIN-1518, slice 9 step 4). "Below" and "above" are in the order [`own_binds`] binds them.
//
// **Nothing from the sandbox's home is bound read-write into a box any more** (SKEIN-1350). A list
// called `share_paths` did that, and every entry it ever had was a way for one box to decide what
// another runs. `.local` went first (SKEIN-963): `~/.local/bin` is first on every box's PATH, so a
// binary one box wrote there was what every other box ran next. It is in `OVERLAY_PATHS` below now.
// `.cargo`, `.rustup` and `.npm` went last. They were kept on the grounds that nothing on `box_path`
// points into them, and that was wrong twice: `npx` installs a package under `~/.npm/_npx` and runs
// it from there on later calls, and cargo compiles whatever is in `~/.cargo/registry/src` without
// checking it again, build scripts included. Both are code one box could plant for another box of
// ANY repo.
//
// Download caches are a repo's now, not the sandbox's: the owner's decision of 2026-10-29
// (`docs/decisions/repos-are-the-trust-boundary.md`). The boxes of one repo share one cache beside
// the repo's store, bound back below with the store and pointed at by the session block, and a box
// of another repo cannot see it. A box with no such store keeps its own caches in its own home.
//
// Not `~/shared` either, though it is the most obviously shared thing here: it is the repo's, not
// the sandbox's, and each box links its own into the repo's store as it is provisioned
// (shared-home.sh). The same reasoning now covers the caches.
//
// Shared to READ, private to WRITE. Every box sees the sandbox's copy whole; every box's own writes
// land in a tmpfs upper layer that no other box has a name for.
//
// **What this buys, and it is the only thing it buys**: a box can no longer decide what another box
// executes. It does not make a box's writes safe FROM itself, and it is not a sandbox — a box still
// runs whatever the sandbox's `.local/bin` holds, which is what "boxes are one trust domain" has
// always meant and still does. What changes is that the domain's membership stops being writable
// from inside it.
//
// **The cost, stated rather than discovered**: a box's own `pip install --user` lives in RAM and is
// gone at the next `skein restart`. That is the right way round — installs that every box should
// have are made in the SANDBOX, outside any box, where they land in the lower layer and reach every
// box at once. It is also unbounded: `--size` applies only to `--tmpfs`, so nothing here caps what
// a box can push into its own upper layer. A box that installs torch inside itself spends 1 GB of
// the sandbox's memory until it restarts.
//
// **`.local/state` is the exception: it is bound back private from the box's own home, below.**
// `sync-install.sh` gates itself on `$HOME/.local/state/skein/sync-<slug>.done`, and that stamp
// means "this box owns its CLAUDE.md, its memory and its skill now" — the whole point of the gate
// is that a later start must not re-assert over them. An ephemeral upper layer loses the stamp at
// every restart, so the gate would open every time and rewrite a box's own memory on every start.
// Bound back private, the stamps a box writes are its own and survive its restarts. That also closes
// a smaller defect nobody had filed — the stamp directory was SHARED, so one box's stamp answered for
// a box that had never run the install. It is no longer SEEDED as well, because a copy of the
// sandbox's stamps is that same defect again, one copy at a time (SKEIN-1234, beside the seed above).
//
// `.claude/sessions` was a fifth entry here, and the reason it is not is the whole of SKEIN-572.
//
// It was added to make a box FINDABLE — Claude Code registers each session in
// `~/.claude/sessions/<pid>.json` and `ListAgents` reads that directory — over a comment arguing that
// the other half needed nothing, because "in this fleet the TRANSPORT is already shared and always
// was — every session's inbox socket lands in `/run/user/1000/cc-socks/`, which belongs to the
// sandbox, and nine of them were visible from inside one box when this was measured."
//
// That was true when it was written and false by the time it was read. The `/run` cover further down
// tmpfs'd the whole per-user runtime directory, and a mount beats a comment: measured from a live box
// on 2026-09-07, the shared registry held six sessions, every one advertising a socket, and exactly
// one resolved — the box's own. `ListAgents` still answered, with twenty peers, labelling every one
// `Remote Control`: routed out through Anthropic servers on each box's claude.ai login, which is a
// round trip this fleet should not need to talk to itself and is simply offline for any box whose
// connection has dropped.
//
// Neither comment was careless; they were written months apart, each correct on its own, and never
// read against each other. So the two halves are no longer decided in two places: see "the peer
// network" beside the `/run` cover, which binds BOTH the registry and the socket directory, or
// neither when one cannot be prepared. Discovery without transport is the worst of the three states, because the registry says a
// box is live, peers address it on that word, and nothing on either end reports the loss.
//
// $HOME first, then the copy-on-write escapes ON TOP of it. bwrap resolves every source against the
// ORIGINAL filesystem, so these still name the sandbox's real directories even though each
// destination now sits inside the box's private HOME — a symlink could not do this, because the
// path it would point at is the one being shadowed.
// The held descriptors, not the names (SKEIN-1287, `skein box-start`). bwrap closes each one once it
// has bound it, so none of them reaches the box.
//
// ...and the copy-on-write ones on top of it, lower layer first.
//
// `--overlay-src` names the layer to READ and applies to the `--tmp-overlay` that follows it, which
// is why the two are emitted as one pair per entry and never separated: a stray `--overlay-src`
// with no overlay after it attaches itself to the next one, and the box would then see a directory
// it was never meant to.
//
// The destination is the same path as the source, for the reason the paragraph above gives —
// `$HOME` is already the box's private home by the time this is read inside the
// namespace, while the SOURCE resolves against the original filesystem. So this reads the sandbox's
// real `~/.local` and shows it at the box's own `~/.local`.
//
// **Asked by running it, because a box that cannot start is worse than a box that cannot write.**
// `--overlay-src` and `--tmp-overlay` arrived in bubblewrap 0.10; this substrate has 0.11.1, and the
// 0.9.0 that `ubuntu-24.04` ships answers `bwrap: Unknown option --overlay-src` (measured on the CI
// runner, SKEIN-1216). An unconditional overlay on a sandbox whose image ships an older bwrap is
// that error, which is every box on that
// fleet refusing to start with no way in to fix it — the one failure this file must never have. So
// the capability is probed rather than assumed, and a bwrap without it gets the SAFE half: a
// read-only bind, which keeps the property that matters (no box decides what another box executes)
// and loses only a box's ability to write its own `~/.local`. Said out loud, because losing
// `pip install --user` inside a box with no explanation is the kind of thing people debug for an
// hour.
//
// **The probe is the mount itself, not a stand-in for it**, and the first spelling here was a
// stand-in: it asked bwrap to overlay `/usr`, which fails on this very substrate — `/usr/bin/docker`,
// `/usr/bin/git` and `/usr/bin/sudo.ws` are separate mounts, and overlayfs refuses a lowerdir with
// submounts under it. So the capability probe answered "no overlay here" on a machine whose
// `~/.local` overlays perfectly, and every box would have quietly taken the read-only fallback. A
// proxy for the real question is a third thing that can be wrong. This runs the exact source and
// destination the bind below will use, so whatever it answers is about the mount that will be made.
//
// One extra `bwrap` per overlay entry per box start, ~8ms, against a launch that already spends
// seconds in provisioning.
//
// ...and the box's own state back through the overlay it just went under (see [`OVERLAY_PATHS`]).
//
// AFTER the loop, because it has to win: the overlay covers all of `.local`, and this is the one
// subtree under it that a restart must find again. Created here, because nothing else makes it: it
// is not seeded from the sandbox (SKEIN-1234, beside the seed above), so a new box has none until this
// line runs, and `--bind` of a missing source is a hard bwrap failure — no new box could start. On
// a box's first start this is what gives it an empty `~/.local/state` of its own. (Made, checked
// and held with the box's other directories, by `skein box-start`.)
// The DESTINATION has to exist as well as the source, and under the read-only fallback bwrap cannot
// make it: it creates a missing mount point with mkdir, and inside a read-only bind that is
// `Can't mkdir …/.local/state: Read-only file system` — every box failing to start right after the
// sentence above promised it a read-only `~/.local`. That was every box on a stock `ubuntu-24.04`
// host, whose sandbox `~/.local` need not have a `state` (SKEIN-1216). The overlay needs none of
// this, because its upper layer is writable, so the mount point is made only when the fallback ran,
// and in the SANDBOX's `~/.local`, where it is one empty directory the private bind then covers.
//
// The npm prefix the agent CLIs actually live in — READ-ONLY, and this is the other half of
// SKEIN-963 (filed separately as SKEIN-968 because a private `~/.local` does not touch it).
//
// `box_path` above is `$HOME/.local/bin:/usr/local/share/npm-global/bin:$PATH`. The first entry is
// handled by the overlay; the second is the one `which -a claude` answers with inside a real box,
// and it is not under `$HOME`, so nothing above reaches it. Measured on this fleet, from inside a
// box, 2026-09-19: `/usr/local/share/npm-global` is owned by uid 1000 — the uid every box runs as —
// `test -w` on its `bin` says writable, and the `claude` symlinked there was 2.1.278 while the
// root-owned `/usr/local/bin/claude` that skein's own updater installs was 2.1.272. That gap is the
// proof rather than the theory: Claude Code's background auto-updater had already written, from
// inside whichever box ran it, the binary every other box then executed.
//
// **A read-only bind rather than an overlay, and the difference is what happens to a box that
// updates itself.** Under an overlay the in-box updater SUCCEEDS — into a tmpfs, ~440 MB of it, lost
// at the next restart, and until then that box runs an agent build skein neither installed nor can
// see. Two boxes could run two different agents while the cockpit reports one version. Read-only
// makes the attempt fail instead, which costs nothing and leaves exactly one answer to "which agent
// is this fleet running". The attempt is then stood down explicitly rather than left to fail — see
// the `DISABLE_` exports in the session block at the end of this file.
//
// Conditional because it is an absolute path on a substrate that need not have it: a `--ro-bind` of
// a missing source fails the whole launch.
//
// The conversation lives on the HOST, not in this VM.
//
// Everything else here is about isolating boxes from each other; this is about surviving the sandbox
// itself. A transcript under the box's private HOME is VM-local, so it dies whenever the sandbox
// does — and a snapshot only rescues it on a *planned* resize. An OOM, a crash, or an `sbx rm` by
// hand never runs one, and the conversation is simply gone. Bound from a mounted host path it
// survives all of those, and the cockpit can read it directly instead of shelling into the box —
// which also means a STOPPED box still has a readable conversation.
//
// Only the record, never the credentials: `.credentials.json` and the rest of ~/.claude stay in the
// box's private HOME, seeded from the sandbox. Naming the two record directories rather than
// host-mounting ~/.claude wholesale is the same allowlist rule applied to durability instead of
// privacy — anything unanticipated stays VM-local rather than landing on the host by default.
//
// The cost is honest: these paths are virtiofs (~5× slower to write, ~14× to read than VM-local), and
// a resume reads the whole file. Appends per turn are small; a slower resume is worth a conversation
// that cannot be lost.
//
// /var/tmp is world-writable and a plausible scratch path, so it is private too — but only when the
// box root is not itself under it, or this would hide the box's own tree and socket from inside.
// (Caught exactly that while testing from /var/tmp; the real layout is /boxes.)

/// Each of [`PROJECT_HISTORY`]'s directories under the box's host `state`, made with the state
/// directory itself, mode 700. `skein box-start` makes them before the launcher runs, because the
/// launcher writes into the state directory and its walls check it is there.
pub fn make_project_history(box_name: &str, state: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    for (_, kept) in PROJECT_HISTORY {
        let host = format!("{state}/{kept}");
        if let Err(e) = std::fs::create_dir_all(&host) {
            return Err(format!(
                "skein: {box_name} cannot start: {host} cannot be made ({e})"
            ));
        }
        let _ = std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// The start of a box's mount list, after `/` and its `/tmp`: the home and the `~/.local` overlay,
/// the state, the npm prefix, the project history and `/var/tmp`, with what the launcher did in
/// between: the overlay probe (`can_overlay`, [`overlay_probe`] in production), a sentence through
/// `tell` for each path left read-only, `~/.local/state` made in the sandbox under a read-only
/// `.local`, and the project history's directory made, mode 700. Each refusal is the sentence the
/// box's start fails with.
pub fn own_binds(
    o: &Own,
    can_overlay: &dyn Fn(&str) -> bool,
    tell: &mut dyn FnMut(&str),
) -> Result<Vec<String>, String> {
    let (b, home) = (o.box_name, o.home);
    let overlays: Vec<Overlay> = OVERLAY_PATHS
        .iter()
        .map(|rel| {
            let at = format!("{home}/{rel}");
            let there = std::path::Path::new(&at).exists();
            Overlay {
                rel,
                there,
                writable: there && can_overlay(&at),
            }
        })
        .collect();
    let read_only = read_only(&overlays);
    for rel in &read_only {
        tell(&format!(
            "skein: bwrap here cannot overlay ~/{rel}, so it is READ-ONLY in {b} rather than \
             copy-on-write — every tool is still there, but nothing inside the box can install into \
             it. bubblewrap 0.10 or newer, and a ~/{rel} with no mount points under it, is what gets \
             the writable upper layer back."
        ));
    }
    let state_at = format!("{home}/.local/state");
    if read_only.contains(&".local")
        && !std::path::Path::new(&state_at).is_dir()
        && std::fs::create_dir_all(&state_at).is_err()
    {
        return Err(format!(
            "skein: {b} cannot start: ~/.local is read-only in it, and skein could not create \
             ~/.local/state in the sandbox for the box's own state to be mounted on. Run mkdir -p \
             ~/.local/state in the sandbox, then start the box again."
        ));
    }
    make_project_history(b, o.state)?;
    let npm = std::path::Path::new(NPM_PREFIX)
        .is_dir()
        .then_some(NPM_PREFIX);
    let tmp = var_tmp(o.root, o.vartmp_fd).map_err(|NoVarTmp| {
        format!("skein: {b} cannot start: its /var/tmp was not held by skein box-start")
    })?;
    Ok([
        home_binds(home, o.home_fd, &overlays),
        state(home, o.state_fd),
        npm_prefix(npm),
        project_history(home, o.state),
        tmp,
    ]
    .concat())
}

// `sudo` cannot work in here, and the way it fails is worse than it not existing: the real one says
// "/etc/sudo.conf is owned by uid 65534, should be 0", which is true, unfixable, and explains
// nothing. An agent that reads that tries to chown it, retries, and eventually abandons the task.
//
// Unfixable because only this box's uid is mapped into its user namespace, so every root-owned file
// reads as `nobody` — and even with the ownership check satisfied, setuid cannot grant uid 0 inside
// a namespace you created yourself. There is no configuration that makes it work.
//
// It is also the right behaviour, which is the part the message has to convey: the boxes share one
// filesystem, so an `apt-get install` in here would change the toolchain under every other box in
// the fleet. System packages belong to the substrate, installed once for all of them.
//
// Bound only inside this namespace. The sandbox's own sudo is untouched and must be —
// `ensure_substrate` uses it to install the substrate this message tells people to ask for, and
// `ensure_container_cgroup` runs it on every box start.
//
// Bound over the RESOLVED binary, never over `sudo` as PATH spells it. On Debian that name is a
// symlink chain (/usr/bin/sudo → /etc/alternatives/sudo → /usr/bin/sudo.ws), and bwrap cannot mount
// a file onto a symlink: it tries to create the destination instead, fails on a /usr/bin no
// unprivileged user can write, and takes the whole box start down with
// `bwrap: Can't create file at /usr/bin/sudo`. Found by `a_box_lives_and_dies_inside_the_fleet_sandbox`,
// which is exactly the trade this shim must never make — a worse error message is a nuisance, a box
// that will not start is not.
//
// So every step is a reason to skip rather than to fail: no sudo, a chain that does not resolve, a
// target that is not a regular file. Skipping costs the old cryptic message; failing costs the box.

/// The sandbox's `sudo`, as `command -v sudo` finds it on `path` and resolved through its links,
/// when that is a regular file: what the shim is bound over. `None` skips the shim.
pub fn sudo_on_path(path: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    // As bash's `command -v` finds it: the first executable `sudo` on the path, else the first
    // `sudo` there at all.
    let files: Vec<(std::path::PathBuf, bool)> = path
        .split(':')
        .filter_map(|dir| {
            let at = std::path::Path::new(if dir.is_empty() { "." } else { dir }).join("sudo");
            let m = std::fs::metadata(&at).ok().filter(|m| m.is_file())?;
            Some((at, m.permissions().mode() & 0o111 != 0))
        })
        .collect();
    let found = files
        .iter()
        .find(|(_, exec)| *exec)
        .or(files.first())
        .map(|(at, _)| at.clone())?;
    let real = std::fs::canonicalize(found).ok()?;
    real.is_file().then(|| real.to_str().map(str::to_string))?
}

/// The launcher the shim files a package request through: `launcher`, the path it was started
/// as, resolved, when that is a file; else where the launcher is installed, the path
/// `fleet::box_session_path` builds. A launcher started some other way (sourced, piped, through a
/// wrapper) would otherwise leave the shim no launcher, and asking would quietly stop working.
pub fn shim_launcher(launcher: &str, fleet_root: &str) -> String {
    std::fs::canonicalize(launcher)
        .ok()
        .filter(|p| p.is_file())
        .and_then(|p| p.to_str().map(str::to_string))
        .unwrap_or_else(|| format!("{fleet_root}/.skein/box-session.sh"))
}

// --- Every box's drop-boxes, the workshop box's too (SKEIN-1463) -------------------------------
//
// A box files what it asks for into `<fleet root>/.skein/<queue>/requests/<box>/`: a job slot, a
// port it serves on (`skein-port`, SKEIN-1880), a shared file it is editing (`skein-claim`,
// SKEIN-1873). Its questions, permission prompts, rule asks, packages, disk asks, restart and
// measure asks and git writes go into its outbox instead (SKEIN-1517), so `asks`, `substrate` and
// `gitgate` are not made or bound for a box started now. skein reads those from the outbox alone,
// and a box with no outbox of its own is refused, with the way out, rather than filing where
// nobody reads (`no_outbox` in the launcher). The directories are made HERE, at fleet scope and
// before bwrap, for every box. They used to be made inside the cover, which the workshop box
// skips, so the workshop box never had one: its `skein-job` always ran unqueued, and its
// questions and requests had nowhere to land.
//
// Only the making is for every box. The workshop box needs nothing more, because it sees the fleet
// root as the sandbox does, read-write, and none of the binds it does get is under `requests/`.
// A covered box sees `.skein` read-only, so the walls bind each of these back read-write, and that
// bind, the half that decides who a request is from, is the walls'.
//
// `<fleet root>/.skein/outbox/<box>/` is where the box files what it asks of skein, one envelope per
// request: every kind skein reads from a box, git writes too (SKEIN-1517, docs/designs/one-outbox.md
// §2.3). `<fleet root>/.skein/reports/<box>/` is where the box writes what it says about itself:
// its turn state, its engine's word, what became of its agent's process, its last words and its
// task (`src/reports.rs`, SKEIN-1896). They were in the repo's store, which every box of the repo
// can write, so any box could set another's row on the board. Both are made here for the
// drop-boxes' reasons: bwrap needs a source that exists, and the workshop box, which skips the
// cover, still needs somewhere to ask. The walls hide every other box's and bind this one's back.

/// The queues a box files into by directory, each `<fleet root>/.skein/<queue>/requests/<box>/`.
pub const DROP_BOXES: [&str; 3] = ["jobs", "ports", "claims"];

/// Make the box's drop-boxes, its outbox and its reports directory under `fleet_root`, for every
/// box. What cannot be made is left for the walls' checks to leave out.
pub fn make_drop_boxes(fleet_root: &str, box_name: &str) {
    let skein = format!("{fleet_root}/.skein");
    let dirs = DROP_BOXES
        .iter()
        .map(|q| format!("{skein}/{q}/requests/{box_name}"))
        .chain(["outbox", "reports"].map(|d| format!("{skein}/{d}/{box_name}")));
    for dir in dirs {
        let _ = std::fs::create_dir_all(dir);
    }
}

// --- One box cannot see another's files ----------------------------------------------------------
//
// Measured on this fleet, from inside a box, before any of this existed:
//
//   ls /Users/you/.skein/boxes/example-master/claude-projects/   → readable
//
// Another box's conversation history, its checkout, and — once git scoping is on — its write tokens.
// Every box is uid 1000 and `--dev-bind / /` shows it the whole sandbox, so the files were simply
// there for the reading.
//
// **Why a mount and not a uid per box.** Separate uids were the obvious answer and are the wrong one
// here, measured rather than assumed. What one box can already reach of another through `/proc` is:
//
//   root/  cwd  environ  maps   → denied   (each box is its own user namespace)
//   cmdline  fd/           → readable (paths, no contents)
//
// So the process boundary already holds; only the filesystem was open. A mount namespace closes
// exactly that gap, needs no root at box start, no ownership migration, and no change to how skein
// attaches — the tmux socket is 0700 uid 1000, and a box running as its own uid would leave the
// cockpit unable to attach to any box in the fleet. A uid split would have cost all of that to close
// a hole a bind closes for free.
//
// **How.** `--tmpfs` over the two directories that hold every box, then bind back this box's own and
// the fleet root. It reads oddly and it is the reliable spelling: bwrap resolves every source against
// the ORIGINAL filesystem, so the bind-backs still name the real directories even though their
// parents are now empty — the same property the home's bind already relies on. Covering the
// parents rather than listing siblings also covers boxes created *after* this one starts, which an
// enumeration could not.
//
// A box keeps: its own root, its own host state, and the fleet root's scripts (read-only — the
// launcher, the credential helper and the substrate queue all live there).
//
// --- The walls: the spec's covers and binds, applied (SKEIN-1518, slices 8 and 9) ----------------
//
// skein decides the cover (`fleet::walls::cover`, rendered by `BoxSpec::render`) and hands it over in
// `SKEIN_BOX_WALLS`: one bwrap mount per line, in the order bwrap must apply them, with what must
// hold in this sandbox for each. The reasons for every wall are beside it there. What is left for
// the start is what only the sandbox can answer: whether each source is there, a directory, and
// not a link, or a socket (`fleet::walls::apply`). A wall whose checks fail is left out; `made:`
// makes the directory it names first, readable by this uid alone, and `mkdir:` makes one as it is
// (the peer network's two halves). `empty` is an empty read-only file, bound from a descriptor of
// /dev/null so bwrap keeps it and no box can reach a source for it.
//
// A line that cannot be read stops the start, as does `refuse` (a cover skein could not write as a
// line): a cover left out is a path left uncovered. And a box that is not the workshop box is given
// walls or does not start, because no walls at all is the widest box there is.

/// What [`wall_binds`] applies: the box, the fleet root its drop-boxes are under, whether it is the
/// workshop box, and its walls as skein handed them over (`SKEIN_BOX_WALLS`).
#[derive(Debug, Clone)]
pub struct WallsOf<'a> {
    pub box_name: &'a str,
    pub fleet_root: &'a str,
    pub privileged: bool,
    pub walls: &'a str,
}

/// **The walls, as bwrap's words** (SKEIN-1518, slice 9 step 4): the box's drop-boxes made, then
/// its walls read ([`super::walls::read_walls`]) and applied ([`super::walls::apply`]), in order.
/// `empty_fd` gives the descriptor of an empty file for each `empty` wall. Each refusal is the
/// sentence the box's start fails with.
pub fn wall_binds(
    of: &WallsOf,
    empty_fd: &mut dyn FnMut() -> Result<i32, String>,
) -> Result<Vec<String>, String> {
    let b = of.box_name;
    make_drop_boxes(of.fleet_root, b);
    if !of.privileged && of.walls.is_empty() {
        return Err(format!(
            "skein: {b} was handed no walls, so it does not start: a box that is not the workshop \
             box is always covered by something"
        ));
    }
    let walls = super::walls::read_walls(b, of.walls)?;
    let mut words = Vec::new();
    for mount in super::walls::apply(&walls) {
        match mount {
            super::walls::Mount::EmptyFile(at) => {
                words.extend(["--ro-bind-data".to_string(), empty_fd()?.to_string(), at]);
            }
            other => words.extend(other.args().into_iter().map(str::to_string)),
        }
    }
    Ok(words)
}

/// A shim's text: `shebang`, then one line of `name=value` assignments per entry of `lines`, the
/// values written as shell words, then `body`, the shim's static script.
fn shim_text(shebang: &str, lines: &[&[(&str, &str)]], body: &str) -> String {
    let mut text = format!("{shebang}\n");
    for line in lines {
        let words: Vec<String> = line
            .iter()
            .map(|(name, value)| format!("{name}={}", shell_word(value)))
            .collect();
        text += &words.join(" ");
        text.push('\n');
    }
    text + body
}

/// The repo's tools area, held by box-start, at `~/.repo-tools`, when there is one.
pub fn tools_area(home: &str, tools_fd: Option<i32>) -> Vec<String> {
    tools_fd
        .map(|fd| {
            vec![
                "--bind-fd".into(),
                fd.to_string(),
                format!("{home}/.repo-tools"),
            ]
        })
        .unwrap_or_default()
}

/// skein's own commands for a box, held by box-start, read-only at `~/.skein-bin`.
pub fn skein_bin(home: &str, skeinbin_fd: Option<i32>) -> Vec<String> {
    skeinbin_fd
        .map(|fd| {
            vec![
                "--ro-bind-fd".into(),
                fd.to_string(),
                format!("{home}/.skein-bin"),
            ]
        })
        .unwrap_or_default()
}

/// A fleet directory every box reads at its own path — the depot, the browsers — when it is there
/// or could be made.
pub fn shared_dir(dir: Option<&str>) -> Vec<String> {
    dir.map(|d| vec!["--ro-bind".into(), d.to_string(), d.to_string()])
        .unwrap_or_default()
}

/// A value of `$SKEIN_BOX_VERSIONS`, `key=value` words, as the launcher's `box_version` reads it:
/// the first word whose part before `=` is `key`, and what follows the `=` (the whole word when it
/// has none).
pub fn version<'a>(versions: &'a str, key: &str) -> Option<&'a str> {
    versions.split_whitespace().find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, kv));
        (k == key).then_some(v)
    })
}

/// The agent CLIs the depot can give a box: `(the version key, the npm package, the command)`.
/// The launcher's `skein_clis`.
pub const AGENT_CLIS: [(&str, &str, &str); 1] = [("claude", "@anthropic-ai/claude-code", "claude")];

/// One agent CLI a box runs from the depot: the depot entry its version names, and where the
/// entry's command links to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliRow {
    pub entry: String,
    pub pkg: String,
    pub cmd: String,
    pub link: String,
}

/// The agent CLIs of [`AGENT_CLIS`] this box has a version for, whose depot entry has the command,
/// `read_link` answering for a path what it links to.
pub fn cli_rows(
    versions: &str,
    depot: &str,
    read_link: impl Fn(&str) -> Option<String>,
) -> Vec<CliRow> {
    AGENT_CLIS
        .iter()
        .filter_map(|(key, pkg, cmd)| {
            let entry = version(versions, key)?;
            let link = read_link(&format!("{depot}/agent-cli/{entry}/bin/{cmd}"))?;
            Some(CliRow {
                entry: entry.into(),
                pkg: (*pkg).into(),
                cmd: (*cmd).into(),
                link,
            })
        })
        .collect()
}

/// The npm prefix with the box's agent CLIs from the depot in place of the sandbox's: an empty
/// prefix, everything else of the sandbox's linked into it from beside it, the CLIs bound in, the
/// whole made read-only. With no CLI from the depot, a prefix not bound already is bound as it is.
///
/// `ls` lists a directory's names in the launcher's glob order: `*` sorted, then `.[!.]*`.
/// `bound_already` is the prefix being the one [`npm_prefix`] bound.
pub fn agent_cli(
    prefix: &str,
    prefix_is_dir: bool,
    bound_already: bool,
    depot: &str,
    rows: &[CliRow],
    ls: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    let w = |s: &str| s.to_string();
    if !prefix_is_dir {
        return Vec::new();
    }
    if rows.is_empty() {
        return if bound_already {
            Vec::new()
        } else {
            vec![w("--ro-bind"), w(prefix), w(prefix)]
        };
    }
    let managed_pkg = |p: &str| rows.iter().any(|r| r.pkg == p);
    let managed_cmd = |c: &str| rows.iter().any(|r| r.cmd == c);
    let live = format!("{prefix}/.skein-sandbox");
    let mut words = vec![
        w("--tmpfs"),
        w(prefix),
        w("--dir"),
        format!("{prefix}/bin"),
        w("--dir"),
        format!("{prefix}/lib/node_modules"),
        w("--ro-bind"),
        w(prefix),
        live.clone(),
    ];
    let mut share = |path: &str| {
        words.extend([
            w("--symlink"),
            format!("{live}{}", &path[prefix.len()..]),
            w(path),
        ]);
    };
    for item in ls(prefix) {
        let path = format!("{prefix}/{item}");
        match item.as_str() {
            ".skein-sandbox" => {}
            "bin" => {
                for one in ls(&path).into_iter().filter(|c| !managed_cmd(c)) {
                    share(&format!("{path}/{one}"));
                }
            }
            "lib" => {
                for one in ls(&path) {
                    let at = format!("{path}/{one}");
                    if one != "node_modules" {
                        share(&at);
                        continue;
                    }
                    for module in ls(&at) {
                        let mat = format!("{at}/{module}");
                        if module.starts_with('@') {
                            for scoped in ls(&mat).into_iter().filter(|s| !s.starts_with('.')) {
                                if !managed_pkg(&format!("{module}/{scoped}")) {
                                    share(&format!("{mat}/{scoped}"));
                                }
                            }
                        } else if !managed_pkg(&module) {
                            share(&mat);
                        }
                    }
                }
            }
            _ => share(&path),
        }
    }
    for r in rows {
        words.extend([
            w("--ro-bind"),
            format!("{depot}/agent-cli/{}/lib/node_modules/{}", r.entry, r.pkg),
            format!("{prefix}/lib/node_modules/{}", r.pkg),
            w("--symlink"),
            r.link.clone(),
            format!("{prefix}/bin/{}", r.cmd),
        ]);
    }
    words.extend([w("--remount-ro"), w(prefix)]);
    words
}

/// What the Rust toolchain section is built from: the paths, the box's versions, and what the
/// sandbox answered.
#[derive(Debug, Clone)]
pub struct RustIn<'a> {
    pub home: &'a str,
    /// The fleet's shared toolchain, `<fleet>/.skein/toolchain`.
    pub toolchain: &'a str,
    pub depot: &'a str,
    /// The tools area at `~/.repo-tools`, when it is bound ([`tools_area`]).
    pub repo_tools: Option<&'a str>,
    pub versions: &'a str,
    pub tree: &'a str,
    /// The toolchain's `cargo/bin` is a directory and the home's `.cargo/bin` could be made.
    pub cargo_bin: bool,
    /// The toolchain's `cargo/bin/rustup` is a file.
    pub rustup: bool,
    /// The real directories (not links) under the toolchain's `rustup/toolchains`, in glob order.
    pub toolchains: &'a [String],
    /// The home's `.rustup` is, or was made, a real directory, and its settings file was opened.
    pub rustup_home: bool,
    pub rustup_fd: i32,
    pub settings_fd: i32,
}

/// The Rust toolchain section's words, and the two files it writes and binds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RustOut {
    pub words: Vec<String>,
    /// The `rustup` shim's text, bound at `~/.cargo/bin/rustup` from `rustup_fd`.
    pub rustup_shim: Option<String>,
    /// `~/.rustup/settings.toml`, bound from `settings_fd`.
    pub settings: Option<String>,
}

/// A toolchain name without its `+…` or `@…` suffix, as the launcher's `${x%%[+@]*}`.
fn toolchain_at(name: &str) -> &str {
    name.split(['+', '@']).next().unwrap_or("")
}

/// The shared toolchain's binaries at `~/.cargo/bin` with a `rustup` shim over them, and a
/// `~/.rustup` holding exactly the toolchains this box's versions name, from the depot.
pub fn rust(i: &RustIn, rustup_body: &str) -> RustOut {
    let w = |s: &str| s.to_string();
    let default = version(i.versions, "rust").unwrap_or("");
    let pinned = version(i.versions, "rust-repo").unwrap_or("");
    let stable = i.toolchains.iter().find(|t| t.starts_with("stable-"));
    let area_tc = match i.repo_tools {
        Some(_) if pinned.is_empty() && !default.is_empty() => {
            format!("{}/rust-toolchain/{default}", i.depot)
        }
        Some(_) if pinned.is_empty() => stable
            .map(|s| format!("{}/rustup/toolchains/{s}", i.toolchain))
            .unwrap_or_default(),
        _ => String::new(),
    };
    let missing = version(i.versions, "rust-repo-missing").unwrap_or("");
    let channel = if missing.is_empty() {
        String::new()
    } else {
        let c = toolchain_at(missing);
        if c.starts_with("nightly-") {
            c.chars().take(18).collect()
        } else if c.starts_with("beta-") {
            c.chars().take(15).collect()
        } else {
            c.split('-').next().unwrap_or("").to_string()
        }
    };
    let mut out = RustOut::default();
    if !i.cargo_bin {
        return out;
    }
    out.words = vec![
        w("--ro-bind"),
        w(i.toolchain),
        w(i.toolchain),
        w("--ro-bind"),
        format!("{}/cargo/bin", i.toolchain),
        format!("{}/.cargo/bin", i.home),
    ];
    if i.rustup {
        let rustup = format!("{}/cargo/bin/rustup", i.toolchain);
        out.rustup_shim = Some(shim_text(
            "#!/bin/bash",
            &[
                &[("skein_rustup", &rustup)],
                &[
                    ("skein_missing", missing),
                    ("skein_missing_at", toolchain_at(missing)),
                    ("skein_channel", &channel),
                    ("skein_tree", i.tree),
                ],
                &[("skein_area_tc", &area_tc)],
            ],
            rustup_body,
        ));
        out.words.extend([
            w("--ro-bind-fd"),
            i.rustup_fd.to_string(),
            format!("{}/.cargo/bin/rustup", i.home),
        ]);
    }
    let repo = if pinned == default { "" } else { pinned };
    let repo_at = toolchain_at(repo);
    let mut default_at = toolchain_at(default).to_string();
    if default.is_empty() && !repo.is_empty() {
        default_at = stable.cloned().unwrap_or_else(|| repo_at.to_string());
    }
    if !area_tc.is_empty() || (default.is_empty() && repo.is_empty()) || !i.rustup_home {
        return out;
    }
    out.settings = Some(format!(
        "version = \"12\"\ndefault_toolchain = \"{default_at}\"\nprofile = \"minimal\"\n\n[overrides]\n"
    ));
    let rh = format!("{}/.rustup", i.home);
    let tcs = format!("{rh}/toolchains");
    out.words.extend([
        w("--tmpfs"),
        rh.clone(),
        w("--dir"),
        format!("{rh}/update-hashes"),
        w("--dir"),
        tcs.clone(),
    ]);
    let from_depot = |name: &str| format!("{}/rust-toolchain/{name}", i.depot);
    if !default.is_empty() {
        if default_at != repo_at {
            out.words.extend([
                w("--ro-bind"),
                from_depot(default),
                format!("{tcs}/{default_at}"),
            ]);
        }
        if default_at.starts_with("1.") {
            let triple = default_at
                .split_once('-')
                .map_or(default_at.as_str(), |(_, t)| t);
            out.words.extend([
                w("--ro-bind"),
                from_depot(default),
                format!("{tcs}/stable-{triple}"),
            ]);
        }
    } else {
        let fit = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        for tc in i.toolchains {
            if tc == repo_at || tc.starts_with('.') || !tc.chars().all(fit) {
                continue;
            }
            out.words.extend([
                w("--ro-bind"),
                format!("{}/rustup/toolchains/{tc}", i.toolchain),
                format!("{tcs}/{tc}"),
            ]);
        }
    }
    if !repo.is_empty() {
        out.words
            .extend([w("--ro-bind"), from_depot(repo), format!("{tcs}/{repo_at}")]);
    }
    out.words.extend([
        w("--ro-bind-fd"),
        i.settings_fd.to_string(),
        format!("{rh}/settings.toml"),
        w("--remount-ro"),
        rh,
    ]);
    out
}

/// What a wrapped command's shim is put over: `real`, where the sandbox's command resolves, and
/// `runs`, what the shim runs in its place, kept at `<root>/bin/<name>.real`. Both bound: the
/// shim from `shim_fd` over `real`.
pub fn wrapped(root: &str, name: &str, real: Option<(&str, &str)>, shim_fd: i32) -> Vec<String> {
    real.map(|(real, runs)| {
        vec![
            "--ro-bind".into(),
            runs.to_string(),
            format!("{root}/bin/{name}.real"),
            "--ro-bind-fd".into(),
            shim_fd.to_string(),
            real.to_string(),
        ]
    })
    .unwrap_or_default()
}

/// What `gh` runs behind its shim: the sandbox's, or, when that is already a skein shim (a box
/// started inside a box), the command its `skein_gh=` line names, if that is a file. `head` is
/// the first two lines of `real`.
pub fn gh_runs(real: &str, head: &str, is_file: impl Fn(&str) -> bool) -> String {
    let inner: Vec<String> = head
        .lines()
        .take(2)
        .filter_map(|l| {
            l.replace('\0', "")
                .strip_prefix("skein_gh=")
                .map(str::to_string)
        })
        .collect();
    let inner = inner.join("\n");
    if !inner.is_empty() && is_file(&inner) {
        inner
    } else {
        real.to_string()
    }
}

/// The `gh` shim's text.
pub fn gh_shim(root: &str, fleet_root: &str, own_repo: &str, body: &str) -> String {
    shim_text(
        "#!/bin/sh",
        &[
            &[("skein_gh", &format!("{root}/bin/gh.real"))],
            &[(
                "skein_gh_helper",
                &format!("{fleet_root}/.skein/git-credential-skein"),
            )],
            &[("skein_gh_own", own_repo)],
        ],
        body,
    )
}

/// The `git` shim's text.
pub fn git_shim(
    box_name: &str,
    launcher: &str,
    root: &str,
    fleet_name: &str,
    body: &str,
) -> String {
    shim_text(
        "#!/bin/sh",
        &[
            &[("skein_box", box_name)],
            &[("skein_launcher", launcher)],
            &[("skein_git", &format!("{root}/bin/git.real"))],
            &[("skein_fleet", fleet_name)],
        ],
        body,
    )
}

/// The `docker` shim's text.
pub fn docker_shim(box_name: &str, root: &str, fleet_root: &str, body: &str) -> String {
    shim_text(
        "#!/bin/sh",
        &[
            &[("skein_box", box_name)],
            &[("skein_docker", &format!("{root}/bin/docker.real"))],
            &[("skein_fleet", fleet_root)],
            &[(
                "skein_cgroup_parent",
                &crate::fleet::container_cgroup_parent(box_name),
            )],
        ],
        body,
    )
}

/// The ssh-agent cover: an empty file of the box's own, from `fd`, over the sandbox's agent socket,
/// when there is one (`sock` set and a socket), so a box has no agent to ask.
pub fn ssh_agent(sock: Option<&str>, fd: i32) -> Vec<String> {
    sock.map(|s| vec!["--ro-bind-fd".into(), fd.to_string(), s.to_string()])
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The launcher's lines from the first that is `first` to the next that is `last`, inclusive.
    fn lift(first: &str, last: &str) -> String {
        let lines: Vec<&str> = super::super::kit::BOX_SESSION_SH.lines().collect();
        let from = lines
            .iter()
            .position(|l| l.trim() == first.trim())
            .unwrap_or_else(|| panic!("the launcher has no line {first:?}"));
        let to = from
            + lines[from..]
                .iter()
                .position(|l| l.trim() == last.trim())
                .unwrap_or_else(|| panic!("the launcher's block from {first:?} has no {last:?}"));
        lines[from..=to].join("\n")
    }

    /// Run `script` under bash with `env`, and read back the `binds` it prints, NUL-separated.
    fn run(script: &str, env: &[(&str, &str)]) -> Result<Vec<String>, String> {
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!(
                "set -u\nbinds=()\n{script}\nprintf '%s\\0' \"${{binds[@]}}\""
            ))
            .envs(env.iter().copied())
            .output()
            .expect("bash runs the launcher's block");
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).into_owned());
        }
        Ok(out
            .stdout
            .split(|b| *b == 0)
            .filter(|w| !w.is_empty())
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect())
    }

    /// **A box's own binds are made with what they need, in order, and refused in a sentence**
    /// (SKEIN-1518, slice 9 step 4): the half of [`own_binds`] that is not bwrap's words.
    ///
    /// A sandbox home with a `~/.local` and no `~/.local/state`. With the overlay, nothing is made
    /// in it and nothing is said. Without it, `~/.local` is bound read-only, a sentence says so,
    /// and `~/.local/state` is made for the state to be mounted on. The project history's
    /// directory is made, mode 700, either way. A box whose root is not under `/var/tmp` and had
    /// none held is refused with the launcher's sentence.
    ///
    /// What makes it fail: the read-only fallback without the `mkdir` (SKEIN-1216), the history
    /// made with the umask's mode, or a missing `/var/tmp` let through.
    #[test]
    fn a_boxs_own_binds_make_what_they_need_and_refuse_in_a_sentence() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        for writable in [true, false] {
            let at = |rel: &str| {
                base.join(format!("{writable}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (home, state) = (at("home"), at("state"));
            std::fs::create_dir_all(format!("{home}/.local/bin")).unwrap();
            let own = Own {
                box_name: "web-main",
                home: &home,
                root: "/boxes/web-main",
                state: &state,
                home_fd: 11,
                state_fd: 12,
                vartmp_fd: Some(13),
            };
            let mut said = Vec::new();
            let words = own_binds(&own, &|_| writable, &mut |s| said.push(s.to_string())).unwrap();
            let local = format!("{home}/.local");
            let want = if writable {
                vec![
                    "--overlay-src".to_string(),
                    local.clone(),
                    "--tmp-overlay".into(),
                    local,
                ]
            } else {
                vec!["--ro-bind".to_string(), local.clone(), local]
            };
            assert_eq!(words[3..3 + want.len()], want[..], "{words:?}");
            assert_eq!(said.len(), usize::from(!writable), "{said:?}");
            assert_eq!(
                Path::new(&format!("{home}/.local/state")).is_dir(),
                !writable,
                "~/.local/state made in the sandbox only under the read-only fallback"
            );
            let history = std::fs::metadata(format!("{state}/claude-projects")).unwrap();
            assert_eq!(history.permissions().mode() & 0o777, 0o700);
            assert_eq!(words.last().map(String::as_str), Some("/var/tmp"));

            let unheld = Own {
                vartmp_fd: None,
                ..own.clone()
            };
            let why = own_binds(&unheld, &|_| writable, &mut |_| {}).unwrap_err();
            assert_eq!(
                why,
                "skein: web-main cannot start: its /var/tmp was not held by skein box-start"
            );
        }
    }

    /// **The walls make the box's drop-boxes, refuse a covered box handed none, and bind each
    /// empty file from the descriptor they are given** (SKEIN-1518, slice 9 step 4).
    ///
    /// The drop-boxes, outbox and reports are made for every box, the workshop box's too, before
    /// anything is refused. A box that is not the workshop box with no walls is refused in the
    /// sentence the launcher used; the workshop box with none gets no words. A wall whose check
    /// fails is left out, and an `empty` wall is bound from `empty_fd`'s descriptor.
    ///
    /// What makes it fail: the drop-boxes made only for a covered box, or only after the refusal;
    /// a covered box let start with no walls; an `empty` wall bound from anything but the
    /// descriptor it was given.
    #[test]
    fn the_walls_make_the_drop_boxes_refuse_none_and_bind_each_empty_file_from_its_descriptor() {
        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        let fleet = base.join("fleet").to_string_lossy().into_owned();
        let made = |b: &str| {
            DROP_BOXES
                .iter()
                .map(|q| format!("{fleet}/.skein/{q}/requests/{b}"))
                .chain(["outbox", "reports"].map(|d| format!("{fleet}/.skein/{d}/{b}")))
                .all(|d| Path::new(&d).is_dir())
        };
        let of = |box_name, privileged, walls| WallsOf {
            box_name,
            fleet_root: &fleet,
            privileged,
            walls,
        };
        let mut no_fd = || -> Result<i32, String> { panic!("no empty wall here") };
        assert_eq!(
            wall_binds(&of("web-main", false, ""), &mut no_fd),
            Err(
                "skein: web-main was handed no walls, so it does not start: a box that is not \
                 the workshop box is always covered by something"
                    .to_string()
            )
        );
        assert!(
            made("web-main"),
            "the drop-boxes were not made before the refusal"
        );
        assert_eq!(
            wall_binds(&of("workshop", true, ""), &mut no_fd),
            Ok(vec![])
        );
        assert!(made("workshop"), "the workshop box was given no drop-boxes");

        let there = base.join("there").to_string_lossy().into_owned();
        std::fs::create_dir_all(&there).unwrap();
        let gone = base.join("gone").to_string_lossy().into_owned();
        let walls = format!(
            "tmpfs\t{there}\t{there}\tdir:{there}\ntmpfs\t{gone}\t{gone}\tdir:{gone}\n\
             empty\t/etc/secret\t/etc/secret\n"
        );
        let mut handed = 0;
        let mut fd = || -> Result<i32, String> {
            handed += 1;
            Ok(40 + handed)
        };
        assert_eq!(
            wall_binds(&of("web-main", false, &walls), &mut fd),
            Ok(vec![
                "--tmpfs".to_string(),
                there.clone(),
                "--ro-bind-data".into(),
                "41".into(),
                "/etc/secret".into(),
            ])
        );
    }

    /// The launcher's `open_new`, `land_new` and `drop_new` replaced: each file a block writes
    /// opened at `$OUT/<name>` on a descriptor fixed by its name, so its words can be compared.
    const STUB_WRITES: &str = r#"open_new() {
  case "$2" in
    rustup) new_fd=20 ;; rustup-settings.toml) new_fd=21 ;; gh) new_fd=22 ;; git) new_fd=23 ;;
    docker) new_fd=24 ;; no-ssh-agent) new_fd=25 ;; *) new_fd=26 ;;
  esac
  eval "exec $new_fd>\"\$OUT/\$2\""
}
land_new() { :; }
drop_new() { :; }"#;

    /// A directory's names in the launcher's glob order under `LC_ALL=C`: `*` sorted, then
    /// `.[!.]*` sorted.
    fn glob_ls(dir: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        let (dot, plain): (Vec<String>, Vec<String>) =
            names.into_iter().partition(|n| n.starts_with('.'));
        let dot = dot
            .into_iter()
            .filter(|n| n.len() >= 2 && !n[1..].starts_with('.'));
        plain.into_iter().chain(dot).collect()
    }

    /// What `bash` reads back for `names` from a shim's first `lines` lines.
    fn read_back(text: &str, lines: usize, names: &[&str]) -> Vec<String> {
        let head: Vec<&str> = text.lines().take(lines).collect();
        let print: Vec<String> = names.iter().map(|n| format!("\"${n}\"")).collect();
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!(
                "{}\nprintf '%s\\0' {}",
                head.join("\n"),
                print.join(" ")
            ))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
            .split(|b| *b == 0)
            .take(names.len())
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect()
    }

    /// A shim's text after its first `lines` lines.
    fn body_of(text: &str, lines: usize) -> String {
        text.splitn(lines + 1, '\n')
            .nth(lines)
            .unwrap_or("")
            .to_string()
    }

    fn symlink(to: impl AsRef<Path>, at: impl AsRef<Path>) {
        std::fs::create_dir_all(at.as_ref().parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, at).unwrap();
    }

    fn touch(at: impl AsRef<Path>) {
        std::fs::create_dir_all(at.as_ref().parent().unwrap()).unwrap();
        std::fs::write(at, "").unwrap();
    }

    /// **The tools area, `~/.skein-bin`, the depot and the agent CLI's npm prefix are the
    /// launcher's binds, word for word** (SKEIN-1518, slice 9 step 4 groundwork).
    ///
    /// The launcher's block from `repo_tools=""` to `unset SKEIN_NPM_PREFIX` is run over a fixture
    /// npm prefix that has every kind of entry the block sorts — the managed command and package,
    /// others beside them, a scoped package, dot files, a `..` name the glob skips, a dangling
    /// link — and a depot whose CLI entry links its command, under `LC_ALL=C` so its globs sort as
    /// [`glob_ls`] does. Four cases: everything held and a CLI from the depot; nothing held, no
    /// depot, no CLI; a version with no depot entry for it, on the prefix bound already; a prefix
    /// that is not there.
    ///
    /// What makes it fail: a managed command or package shared from the sandbox as well as bound
    /// from the depot, a dot file or a scoped package missed, the prefix not made read-only, or a
    /// prefix bound twice.
    #[test]
    fn the_tools_depot_and_agent_cli_binds_are_the_launchers_word_for_word() {
        let block = lift(r#"repo_tools="""#, "unset SKEIN_NPM_PREFIX");
        assert!(block.contains(r#"skein_clis=("claude @anthropic-ai/claude-code claude")"#));
        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        let entry = "2.1.0-abc";
        for n in 0..4 {
            let at = |rel: &str| {
                base.join(format!("{n}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (home, root, prefix) = (at("home"), at("boxes/web-main"), at("npm-global"));
            std::fs::create_dir_all(&root).unwrap();
            let fleet = if n == 1 {
                touch(at("fleet-is-a-file"));
                at("fleet-is-a-file")
            } else {
                at("fleet")
            };
            let depot = format!("{fleet}/.skein/depot");
            if n != 3 {
                for rel in [
                    "bin/claude",
                    "bin/npm",
                    "bin/.hidden",
                    "bin/..odd",
                    "lib/node_modules/@anthropic-ai/claude-code/cli.js",
                    "lib/node_modules/@anthropic-ai/sdk/index.js",
                    "lib/node_modules/@anthropic-ai/.dot",
                    "lib/node_modules/npm/index.js",
                    "lib/node_modules/.package-lock.json",
                    "lib/libfoo.so",
                    "etc/npmrc",
                    ".npmrc",
                    ".skein-sandbox/x",
                ] {
                    touch(format!("{prefix}/{rel}"));
                }
                symlink("nowhere", format!("{prefix}/dangling"));
            }
            if n == 0 {
                symlink(
                    "../lib/node_modules/@anthropic-ai/claude-code/cli.js",
                    format!("{depot}/agent-cli/{entry}/bin/claude"),
                );
            }
            let versions = if n == 1 {
                String::new()
            } else {
                format!("rust=1.85.0 claude={entry}")
            };
            let default = if n == 2 {
                prefix.clone()
            } else {
                at("not-the-prefix")
            };
            let script = format!(
                "{}\n{}",
                lift("box_version() {", "}"),
                block.replace("/usr/local/share/npm-global", &default)
            );
            let launcher = run(
                &script,
                &[
                    ("LC_ALL", "C"),
                    ("HOME", &home),
                    ("root", &root),
                    ("tools_at", if n == 0 { "/proc/self/fd/15" } else { "" }),
                    ("skeinbin_at", if n == 0 { "/proc/self/fd/16" } else { "" }),
                    ("SKEIN_FLEET_ROOT", &fleet),
                    ("SKEIN_NPM_PREFIX", &prefix),
                    ("SKEIN_BOX_VERSIONS", &versions),
                ],
            )
            .unwrap();

            let made = Path::new(&depot).is_dir().then_some(depot.as_str());
            let rows = cli_rows(&versions, &depot, |p| {
                std::fs::read_link(p)
                    .ok()
                    .map(|l| l.to_string_lossy().into_owned())
            });
            assert_eq!(rows.is_empty(), n != 0, "case {n}: {rows:?}");
            let built = [
                tools_area(&home, (n == 0).then_some(15)),
                skein_bin(&home, (n == 0).then_some(16)),
                shared_dir(made),
                agent_cli(
                    &prefix,
                    Path::new(&prefix).is_dir(),
                    prefix == default,
                    &depot,
                    &rows,
                    glob_ls,
                ),
            ]
            .concat();
            assert_eq!(
                built, launcher,
                "case {n}: the binds built are not the launcher's"
            );
            if n == 0 {
                assert!(
                    launcher.len() > 40,
                    "case 0 shared too little to prove much: {launcher:?}"
                );
            }
        }
    }

    /// **The Rust toolchain section and the browsers are the launcher's, its binds and the two
    /// files it writes** (SKEIN-1518, slice 9 step 4 groundwork).
    ///
    /// The launcher's block from `toolchain=` to `unset browsers` (with its `box_version`) is run
    /// over a fixture fleet toolchain — a `stable-` and a `1.` toolchain, a nightly, a name the
    /// launcher will not bind, a link it must not follow — for six cases of a box's versions: a
    /// default alone; a default, a pinned repo toolchain and a missing one; a pinned one alone; a
    /// tools area with a default and with none; no toolchain at all. The words must be equal with
    /// the descriptors fixed by name, the `rustup` shim must read back the same values and carry
    /// `rustup-shim.sh` unchanged, and `settings.toml` must be the same bytes.
    ///
    /// What makes it fail: a toolchain bound twice or under the wrong name, the `stable-` alias of
    /// a `1.` default missed, a link followed, the missing channel cut at the wrong length, or a
    /// `.rustup` built where the tools area holds the toolchain.
    #[test]
    fn the_rust_toolchain_and_browser_binds_are_the_launchers() {
        let block = lift(
            r#"toolchain="${SKEIN_FLEET_ROOT:-/boxes}/.skein/toolchain""#,
            "unset browsers",
        );
        let funcs = format!("{STUB_WRITES}\n{}", lift("box_version() {", "}"));
        let dir = crate::testutil::tempdir();
        let base: &Path = dir.as_ref();
        let kit = base.join("kit");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(
            kit.join("rustup-shim.sh"),
            super::super::kit::RUSTUP_SHIM_SH,
        )
        .unwrap();
        let triple = "x86_64-unknown-linux-gnu";
        let cases = [
            (format!("rust=1.85.0-{triple}"), false, true),
            (
                format!(
                    "rust=1.85.0-{triple} rust-repo=nightly-2026-01-01-{triple} \
                     rust-repo-missing=nightly-2026-02-03-{triple}+abc"
                ),
                false,
                true,
            ),
            (
                format!("rust-repo=1.80.0-{triple}@x rust-repo-missing=beta-2026-01-02-{triple}"),
                false,
                true,
            ),
            (
                format!("rust=1.85.0-{triple} rust-repo-missing=1.70.0-{triple}"),
                true,
                true,
            ),
            (String::new(), true, true),
            (format!("rust=1.85.0-{triple}"), false, false),
        ];
        for (n, (versions, tools, toolchain_there)) in cases.iter().enumerate() {
            let at = |rel: &str| {
                base.join(format!("{n}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (home, home_at, out, fleet) = (at("home"), at("home-held"), at("out"), at("fleet"));
            for d in [&home_at, &out] {
                std::fs::create_dir_all(d).unwrap();
            }
            let toolchain = format!("{fleet}/.skein/toolchain");
            let tcs = format!("{toolchain}/rustup/toolchains");
            if *toolchain_there {
                touch(format!("{toolchain}/cargo/bin/cargo"));
                touch(format!("{toolchain}/cargo/bin/rustup"));
                for tc in [
                    format!("1.80.0-{triple}"),
                    format!("nightly-2026-01-01-{triple}"),
                    format!("stable-{triple}"),
                    "we ird".into(),
                    ".hidden".into(),
                ] {
                    std::fs::create_dir_all(format!("{tcs}/{tc}")).unwrap();
                }
                symlink(format!("{tcs}/stable-{triple}"), format!("{tcs}/linked"));
            }
            let repo_tools = if *tools {
                format!("{home}/.repo-tools")
            } else {
                String::new()
            };
            let tree = at("boxes/web-main/tree");
            let launcher = run(
                &format!("{funcs}\n{block}"),
                &[
                    ("LC_ALL", "C"),
                    ("HOME", &home),
                    ("home_at", &home_at),
                    ("repo_tools", &repo_tools),
                    ("depot", &format!("{fleet}/.skein/depot")),
                    ("tree", &tree),
                    ("bin_at", &at("bin")),
                    ("launcher_dir", &kit.to_string_lossy()),
                    ("OUT", &out),
                    ("SKEIN_FLEET_ROOT", &fleet),
                    ("SKEIN_BOX_VERSIONS", versions),
                ],
            )
            .unwrap();

            let mut toolchains: Vec<String> = glob_ls(&tcs)
                .into_iter()
                .filter(|t| !t.starts_with('.'))
                .filter(|t| {
                    std::fs::symlink_metadata(format!("{tcs}/{t}")).is_ok_and(|m| m.is_dir())
                })
                .collect();
            toolchains.sort();
            let input = RustIn {
                home: &home,
                toolchain: &toolchain,
                depot: &format!("{fleet}/.skein/depot"),
                repo_tools: tools.then_some(repo_tools.as_str()),
                versions,
                tree: &tree,
                cargo_bin: Path::new(&format!("{toolchain}/cargo/bin")).is_dir(),
                rustup: Path::new(&format!("{toolchain}/cargo/bin/rustup")).is_file(),
                toolchains: &toolchains,
                rustup_home: std::fs::symlink_metadata(format!("{home_at}/.rustup"))
                    .is_ok_and(|m| m.is_dir()),
                rustup_fd: 20,
                settings_fd: 21,
            };
            let built = rust(&input, super::super::kit::RUSTUP_SHIM_SH);
            let browsers = format!("{fleet}/.skein/browsers");
            let words = [built.words.clone(), shared_dir(Some(&browsers))].concat();
            assert_eq!(
                words, launcher,
                "case {n} {versions:?}: the binds built are not the launcher's"
            );

            let written = |name: &str| std::fs::read_to_string(format!("{out}/{name}")).ok();
            assert_eq!(built.settings, written("rustup-settings.toml"), "case {n}");
            match (&built.rustup_shim, written("rustup")) {
                (Some(ours), Some(theirs)) => {
                    let names = [
                        "skein_rustup",
                        "skein_missing",
                        "skein_missing_at",
                        "skein_channel",
                        "skein_tree",
                        "skein_area_tc",
                    ];
                    assert_eq!(
                        read_back(ours, 4, &names),
                        read_back(&theirs, 4, &names),
                        "case {n}"
                    );
                    assert_eq!(body_of(ours, 4), body_of(&theirs, 4));
                    assert_eq!(body_of(ours, 4), super::super::kit::RUSTUP_SHIM_SH);
                }
                (None, None) => {}
                (ours, theirs) => panic!("case {n}: built {ours:?}, the launcher wrote {theirs:?}"),
            }
        }
    }

    /// **The `gh`, `git` and `docker` shims and the ssh-agent cover are the launcher's, their binds
    /// and their text** (SKEIN-1518, slice 9 step 4 groundwork).
    ///
    /// The four blocks are lifted from the launcher and run with a `PATH` of stand-ins: each
    /// command behind a link it must resolve, `gh` itself a skein shim whose `skein_gh=` names the
    /// command to run, an agent socket that is there, and `$0` a launcher path with a space and a
    /// quote. Then again with none of them. The words must be equal with the descriptors fixed by
    /// name, and each shim must read back the same values and carry its static script unchanged.
    ///
    /// What makes it fail: a shim bound over the link rather than what it resolves to, `gh` kept
    /// at the shim rather than what it runs, the agent socket bound when there is none, or a value
    /// the shell reads back differently.
    #[test]
    fn the_command_shims_and_the_agent_cover_are_the_launchers() {
        let block = [
            lift(
                r#"gh_real=$(command -v gh 2>/dev/null || true)"#,
                "unset gh_real gh_exec",
            ),
            lift(
                r#"if open_new "$root" no-ssh-agent && land_new =rw keep 2>/dev/null; then"#,
                "unset SSH_AUTH_SOCK",
            ),
            lift(r#"if [ -z "${skein_launcher-}" ]; then"#, "unset git_real"),
            lift(
                r#"docker_real=$(command -v docker 2>/dev/null || true)"#,
                "unset docker_real",
            ),
        ]
        .join("\n");
        let dir = crate::testutil::tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let kit = base.join("kit");
        std::fs::create_dir_all(&kit).unwrap();
        for (name, body) in [
            ("gh-shim.sh", super::super::kit::GH_SHIM_SH),
            ("git-shim.sh", super::super::kit::GIT_SHIM_SH),
            ("docker-shim.sh", super::super::kit::DOCKER_SHIM_SH),
        ] {
            std::fs::write(kit.join(name), body).unwrap();
        }
        let launcher = base.join("a box's launcher.sh");
        touch(&launcher);
        let launcher = launcher.to_string_lossy().into_owned();
        let bash = ["/usr/bin/bash", "/bin/bash"]
            .into_iter()
            .find(|p| Path::new(p).exists())
            .expect("bash is installed");
        let mut _listener = None;

        for there in [true, false] {
            let at = |rel: &str| {
                base.join(format!("{there}/{rel}"))
                    .to_string_lossy()
                    .into_owned()
            };
            let (bin, real, out, root) = (at("path"), at("real"), at("out"), at("boxes/web-main"));
            std::fs::create_dir_all(&out).unwrap();
            std::fs::create_dir_all(&bin).unwrap();
            for tool in ["readlink", "head", "tr", "sed", "cat"] {
                let found = ["/usr/bin", "/bin"]
                    .iter()
                    .map(|d| Path::new(d).join(tool))
                    .find(|p| p.exists())
                    .expect("the coreutils are installed");
                symlink(found, format!("{bin}/{tool}"));
            }
            let mut env: Vec<(&str, String)> = vec![
                ("PATH", bin.clone()),
                ("OUT", out.clone()),
                ("box", "web-main".into()),
                ("root", root.clone()),
                ("bin_at", at("held-bin")),
                ("launcher_dir", kit.to_string_lossy().into_owned()),
                ("SKEIN_FLEET_ROOT", at("fleet")),
                ("SKEIN_BOX_REPO", "acme/web app".into()),
                ("SKEIN_FLEET_NAME", "o'fleet".into()),
            ];
            let sock = at("agent.sock");
            if there {
                std::fs::write(format!("{real}-inner-gh"), "#!/bin/sh\n").ok();
                touch(format!("{real}/gh-inner"));
                std::fs::write(
                    format!("{real}/gh"),
                    format!("#!/bin/sh\nskein_gh={real}/gh-inner\n"),
                )
                .unwrap();
                touch(format!("{real}/git"));
                touch(format!("{real}/docker"));
                for tool in ["gh", "git", "docker"] {
                    symlink(format!("{real}/{tool}"), format!("{bin}/{tool}"));
                }
                _listener = Some(std::os::unix::net::UnixListener::bind(&sock).unwrap());
                env.push(("SSH_AUTH_SOCK", sock.clone()));
            }
            let script = format!(
                "set -u\nbinds=()\n{STUB_WRITES}\n{block}\nprintf '%s\\0' \"${{binds[@]}}\""
            );
            let ran = std::process::Command::new(bash)
                .arg("-c")
                .arg(&script)
                .arg(&launcher)
                .env_clear()
                .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
                .output()
                .unwrap();
            assert!(
                ran.status.success(),
                "{}",
                String::from_utf8_lossy(&ran.stderr)
            );
            let words: Vec<String> = ran
                .stdout
                .split(|b| *b == 0)
                .filter(|w| !w.is_empty())
                .map(|w| String::from_utf8_lossy(w).into_owned())
                .collect();

            let resolved = |tool: &str| there.then(|| format!("{real}/{tool}"));
            let gh_real = resolved("gh");
            let gh = gh_real.as_deref().map(|r| {
                let head = std::fs::read_to_string(r).unwrap();
                (r, gh_runs(r, &head, |p| Path::new(p).is_file()))
            });
            let (git_real, docker_real) = (resolved("git"), resolved("docker"));
            let built = [
                wrapped(
                    &root,
                    "gh",
                    gh.as_ref().map(|(r, runs)| (*r, runs.as_str())),
                    22,
                ),
                ssh_agent(there.then_some(sock.as_str()), 25),
                wrapped(&root, "git", git_real.as_deref().map(|r| (r, r)), 23),
                wrapped(&root, "docker", docker_real.as_deref().map(|r| (r, r)), 24),
            ]
            .concat();
            assert_eq!(built, words, "with the commands there: {there}");
            if there {
                assert_eq!(gh.as_ref().unwrap().1, format!("{real}/gh-inner"));
            }

            let written = |name: &str| std::fs::read_to_string(format!("{out}/{name}")).ok();
            let fleet = at("fleet");
            let shims = [
                (
                    "gh",
                    gh_shim(&root, &fleet, "acme/web app", super::super::kit::GH_SHIM_SH),
                    vec!["skein_gh", "skein_gh_helper", "skein_gh_own"],
                    super::super::kit::GH_SHIM_SH,
                ),
                (
                    "git",
                    git_shim(
                        "web-main",
                        &launcher,
                        &root,
                        "o'fleet",
                        super::super::kit::GIT_SHIM_SH,
                    ),
                    vec!["skein_box", "skein_launcher", "skein_git", "skein_fleet"],
                    super::super::kit::GIT_SHIM_SH,
                ),
                (
                    "docker",
                    docker_shim("web-main", &root, &fleet, super::super::kit::DOCKER_SHIM_SH),
                    vec![
                        "skein_box",
                        "skein_docker",
                        "skein_fleet",
                        "skein_cgroup_parent",
                    ],
                    super::super::kit::DOCKER_SHIM_SH,
                ),
            ];
            for (name, ours, names, body) in shims {
                let Some(theirs) = written(name) else {
                    assert!(!there, "the launcher wrote no {name} shim");
                    continue;
                };
                let lines = names.len() + 1;
                assert_eq!(
                    read_back(&ours, lines, &names),
                    read_back(&theirs, lines, &names),
                    "{name}"
                );
                assert_eq!(body_of(&ours, lines), body_of(&theirs, lines), "{name}");
                assert_eq!(body_of(&ours, lines), body, "{name}");
            }
        }
    }
}
