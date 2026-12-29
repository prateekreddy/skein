//! **A box's own binds, as bwrap's words** (SKEIN-1518, slice 9 step 4): its home, the
//! `~/.local` overlay, its state, the npm prefix, its project history, its `/var/tmp`, the sudo
//! shim, its walls, what it is given of its repo's and the fleet's (the tools area, skein's own
//! commands, the depot, the agent CLIs, the Rust toolchain, the browsers), and the command shims
//! with the ssh-agent's cover among them, each built from what was checked or held before it, in the
//! order bwrap is given them.
//!
//! `skein box-start --bwrap` runs them all and then bwrap (`fleet::boxstart`): [`own_binds`], the
//! sudo shim (`sudo_binds`), the walls ([`wall_binds`]), what the repo and the fleet give
//! (`fleet_binds`), and the command shims (`command_binds`).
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

/// The box's own state, bound back from its own home over the `.local` overlay ([`state`]).
pub const OWN_STATE: &str = ".local/state";
/// Where in the home the repo's tools area is bound ([`tools_area`]).
pub const TOOLS_AREA: &str = ".repo-tools";
/// Where in the home skein's own commands are bound ([`skein_bin`]).
pub const SKEIN_BIN: &str = ".skein-bin";
/// Where in the home the fleet's Rust commands are bound ([`rust`]).
pub const CARGO_BIN: &str = ".cargo/bin";
/// Where in the home the box's toolchains are put together ([`rust`]).
pub const RUSTUP_HOME: &str = ".rustup";
/// Where in the home the sandbox's session registry is bound (`fleet::walls`, the peer network).
pub const PEER_SESSIONS: &str = ".claude/sessions";

/// The places in a box's home that a mount covers inside the box, relative to the home. What
/// `<box>/home` holds there is not what the box sees, and the box cannot reach it. Everything
/// under one is covered but [`OWN_STATE`], whose mount is the home's own directory again.
///
/// Every one a box can have, whether or not this box was given it: the tools area and the Rust
/// toolchain depend on the repo and the fleet.
pub fn covered_in_home() -> impl Iterator<Item = &'static str> {
    let kept = PROJECT_HISTORY.iter().map(|(rel, _)| *rel);
    let given = [TOOLS_AREA, SKEIN_BIN, CARGO_BIN, RUSTUP_HOME, PEER_SESSIONS];
    OVERLAY_PATHS.into_iter().chain(kept).chain(given)
}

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
        format!("{home}/{OWN_STATE}"),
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

/// The shim's text: the box's name and the `skein` it files through ([`asks_through`]) baked in, then `body`, `sudo-shim.sh`.
/// Baked in because the shim runs in whatever shell an agent has, and an attach shell enters the
/// namespace without `$SKEIN_BOX`.
pub fn sudo_shim(box_name: &str, asks: &str, body: &str) -> String {
    shim_text(
        "#!/bin/sh",
        &[&[("skein_box", box_name)], &[("skein_asks", asks)]],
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

/// The value [`shell_word`] wrote as `word`.
fn shell_word_read(word: &str) -> String {
    match word.strip_prefix('\'').and_then(|w| w.strip_suffix('\'')) {
        Some(quoted) => quoted.replace(r"'\''", "'"),
        None => word.to_string(),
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

/// Whether bwrap here can put a writable layer over `at`: asked by making exactly that mount. What
/// bwrap said when it cannot.
pub fn overlay_probe(at: &str) -> Result<(), String> {
    let args = [
        "--dev-bind",
        "/",
        "/",
        "--overlay-src",
        at,
        "--tmp-overlay",
        at,
        "--",
        "/bin/true",
    ]
    .map(str::to_string);
    let quiet = |bwrap: &mut std::process::Command| {
        bwrap.stdout(std::process::Stdio::null());
    };
    match super::bwraprun::run(&args, &quiet, &mut |_| {}) {
        Err(e) => Err(format!("bwrap did not run ({e})")),
        Ok(ended) if ended.status.success() => Ok(()),
        Ok(ended) if ended.said.trim().is_empty() => Err(format!("bwrap: {}", ended.status)),
        Ok(ended) => Err(ended.said.trim().to_string()),
    }
}

/// What gets `~/<rel>` its writable layer back, by what bwrap `said` of it. Nothing for words that
/// name no cause known here.
fn overlay_cure(rel: &str, said: &str) -> String {
    if super::bwraprun::mount_went_away(said) {
        format!(
            " A mount in the sandbox went away each of the {} times skein tried, while bwrap was \
             copying the sandbox's mounts. Restarting the box tries again.",
            super::bwraprun::TRIES
        )
    } else if said.contains("Unknown option --overlay-src") {
        " bubblewrap 0.10 or newer is what gets the writable layer back.".to_string()
    } else if said.contains("Can't make overlay mount on") && said.ends_with(": Invalid argument") {
        format!(" A mount point under ~/{rel} is one cause of that.")
    } else {
        String::new()
    }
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
// the repo's store, bound back below with the store and pointed at by the session, and a box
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
// the `DISABLE_` names of `place::SESSION_NAMES`.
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
    can_overlay: &dyn Fn(&str) -> Result<(), String>,
    tell: &mut dyn FnMut(&str),
) -> Result<Vec<String>, String> {
    let (b, home) = (o.box_name, o.home);
    let mut refused = Vec::new();
    let overlays: Vec<Overlay> = OVERLAY_PATHS
        .iter()
        .map(|rel| {
            let at = format!("{home}/{rel}");
            let there = std::path::Path::new(&at).exists();
            Overlay {
                rel,
                there,
                writable: there
                    && can_overlay(&at)
                        .map_err(|why| refused.push((*rel, why)))
                        .is_ok(),
            }
        })
        .collect();
    let read_only = read_only(&overlays);
    for (rel, why) in &refused {
        tell(&format!(
            "skein: bwrap could not put a writable layer over ~/{rel}, so it is READ-ONLY in {b}: \
             every tool is still there, but nothing inside the box can install into it. What it \
             said: {why}.{}",
            overlay_cure(rel, why)
        ));
    }
    let state_at = format!("{home}/{OWN_STATE}");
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
// `fleet::boxcgroup` runs it on every box start.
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

/// The sandbox's command `name`, as `command -v` finds it on `path` and resolved through its links,
/// when that is a regular file: what a shim is bound over. `None` skips the shim.
pub fn on_path(path: &str, name: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    // As bash's `command -v` finds it: the first executable one on the path, else the first there
    // at all.
    let files: Vec<(std::path::PathBuf, bool)> = path
        .split(':')
        .filter_map(|dir| {
            let at = std::path::Path::new(if dir.is_empty() { "." } else { dir }).join(name);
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

/// The `skein` a shim files a request through (`fleet::boxrequest`): the fleet's own, under its
/// root's `.skein`, which every covered box sees read-only and an update replaces in place. Where
/// there is none, a fixture fleet or a `skein` run from somewhere else, the one that is running,
/// or the shim would have nothing to ask through and asking would quietly stop working.
pub fn asks_through(fleet_root: &str) -> String {
    let installed = format!("{fleet_root}/.skein/skein");
    if std::path::Path::new(&installed).is_file() {
        return installed;
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(str::to_string))
        .unwrap_or(installed)
}

// --- Every box's drop-boxes, the workshop box's too (SKEIN-1463) -------------------------------
//
// A box files what it asks for into `<fleet root>/.skein/<queue>/requests/<box>/`: a job slot, a
// port it serves on (`skein-port`, SKEIN-1880), a shared file it is editing (`skein-claim`,
// SKEIN-1873). Its questions, permission prompts, rule asks, packages, disk asks, restart and
// measure asks and git writes go into its outbox instead (SKEIN-1517), so `asks`, `substrate` and
// `gitgate` are not made or bound for a box started now. skein reads those from the outbox alone,
// and a box with no outbox of its own is refused, with the way out, rather than filing where
// nobody reads (`fleet::boxrequest`). The directories are made HERE, at fleet scope and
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
// not a link, or a socket (`fleet::walls::apply`). A wall whose checks fail is left out, but for one
// that hides something which is there or cannot be told not to be: that stops the start. `made:`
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
    for mount in super::walls::apply(b, &walls)? {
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

// **This repo's tools and caches, on the fleet's own disk, shared by its boxes alone (SKEIN-1431).**
//
// The owner's decision of 2026-10-29 (`docs/decisions/repos-are-the-trust-boundary.md`): the boxes
// of one repo are one trust domain and share freely, and a box of another repo cannot see or change
// anything that domain runs. And of 2026-10-31 (SKEIN-1426): each repo gets one durable, writable
// area for the tools its agents install and for every download cache, on the fleet's own disk.
// The caches used to be at `repos/<id>/store/cache` on the host's store mount (SKEIN-1350), which
// is virtiofs; they are no longer used, and nothing here removes them.
//
// **Where: `<fleet root>/.repo-tools/<repo id>`.** On the fleet's disk, the file system the box
// roots and their checkouts are on (measured: one device number), so a toolchain unpacks at local
// disk speed. Under the fleet root and not under `.skein`: `.skein` is skein's own, read-only in
// every box but for its drop-boxes, outbox and reports, and a box-writable directory inside it would
// be a hole in that rule. A name that begins with a dot, because nothing that lists the fleet root
// takes one for a box (`util::valid_name` refuses a box named so). A covered box sees none of
// it, since the walls put the fleet root under a tmpfs; this one area is bound back. An uncovered box
// sees the fleet root whole, every repo's area with it, as it already sees every other box.
//
// **Seen in the box at `~/.repo-tools`, not at its own path.** Then `box_path` names its `bin`
// without knowing the repo, and stays one string that `place::box_path` builds as well; and every
// box of the repo sees its tools at one path, which is what a tool that writes its own absolute
// path into what it installs (a rustup link, a uv tool's venv, an npm bin's shebang) needs.
//
// Which repo's area is skein's to say, in `SKEIN_BOX_TOOLS` (`fleet::tools_area_id`, SKEIN-1518
// slice 9): the repo of a managed store, or a visiting box's repo; empty for a store kept elsewhere
// by the old `skein add --store`, whose boxes get no area and keep their own tools and caches.
// `skein box-start` checks the name, since it becomes a path component, makes both directories at
// fleet scope and the mount point in the box's home, each opened without following a link and
// checked through the descriptor, as the box's own directories are (SKEIN-1287), and hands the area
// over held (`fleet::boxstart::tools_area`). Anything else is refused, with a line saying so, rather
// than bound.

/// The repo's tools area, held by box-start, at `~/.repo-tools`, when there is one.
pub fn tools_area(home: &str, tools_fd: Option<i32>) -> Vec<String> {
    tools_fd
        .map(|fd| {
            vec![
                "--bind-fd".into(),
                fd.to_string(),
                format!("{home}/{TOOLS_AREA}"),
            ]
        })
        .unwrap_or_default()
}

// **skein's own commands, for every agent in the box (SKEIN-1436).**
//
// `skein-lock`, the repo's install lock ([`rust`] says what for), is a command an agent runs by name. Claude Code puts
// the plugin's `bin` on its own PATH; a shell in the box has no such thing. The
// turn-state variant of the plugin is installed under the read-only `.skein` whatever the fleet's
// switch says (`probes::plugin_install`), and its `bin` holds what every agent needs; it is bound
// read-only at `~/.skein-bin`, which `box_path` names. Read-only, so no box can change what another
// box runs by that name. `skein box-start` holds it, and makes the mount point in the box's home
// (`fleet::boxstart::skein_bin`). A fleet whose install predates it has no such directory, and its
// boxes go without, as before.

/// skein's own commands for a box, held by box-start, read-only at `~/.skein-bin`.
pub fn skein_bin(home: &str, skeinbin_fd: Option<i32>) -> Vec<String> {
    skeinbin_fd
        .map(|fd| {
            vec![
                "--ro-bind-fd".into(),
                fd.to_string(),
                format!("{home}/{SKEIN_BIN}"),
            ]
        })
        .unwrap_or_default()
}

// The whole depot read-only in EVERY box, the workshop box included, for the reason the toolchain
// ([`rust`]) is: a covered box sees `.skein` read-only already, but the workshop box
// and an uncovered one see the fleet root as the sandbox does, and an entry's directory keeps its
// owner's write bit. Made here if missing, so a box started before the first fill still sees it.
//
// **The fleet's Playwright browsers: one copy of each, read by every box, written by none.**
//
// skein fetches each browser version once, from Playwright's own download, into the fleet root's
// `.skein/browsers` (SKEIN-1341, `fleet::browsers`). Bound read-only into EVERY box, the workshop box
// included, for the toolchain's reason. The box's own `~/.cache/ms-playwright` holds one link
// per entry, made inside the box by `.skein/skein-link-browsers.sh`: the kit runs it as the box
// starts, and skein runs it in each running box after a fill (SKEIN-1355). The session
// names that directory as `PLAYWRIGHT_BROWSERS_PATH`. A version the store lacks still downloads
// there, privately.
// Made here if missing, so a box started before the first fetch still sees the ones that come later.

/// A fleet directory every box reads at its own path — the depot, the browsers — when it is there
/// or could be made.
pub fn shared_dir(dir: Option<&str>) -> Vec<String> {
    dir.map(|d| vec!["--ro-bind".into(), d.to_string(), d.to_string()])
        .unwrap_or_default()
}

/// A value of `$SKEIN_BOX_VERSIONS`, `key=value` words: the first word whose part before `=` is `key`, and what follows the `=` (the whole word when it
/// has none).
pub fn version<'a>(versions: &'a str, key: &str) -> Option<&'a str> {
    versions.split_whitespace().find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, kv));
        (k == key).then_some(v)
    })
}

// **The fleet's agent CLIs: each one a version skein fetched, tested and rolled out (SKEIN-1372).**
//
// `fleet::versions` keeps each CLI version as its own immutable npm prefix in the depot,
// `.skein/depot/agent-cli/<runtime>@<version>`, and skein names the rolled-out one for this box in
// `SKEIN_BOX_VERSIONS` (`claude=claude@2.1.314`). When it names any, a
// read-only tmpfs is mounted over the prefix [`npm_prefix`] bound, holding everything of the sandbox's
// own prefix read-only as before, except that each named CLI's package directory is bound from its
// depot entry and its command is the link npm made in that entry. So a box runs exactly the version
// skein rolled out, at the path its PATH already names, and a rollout changes nothing under a running
// box: it changes what the NEXT start binds, and the box is shown "restart to apply". skein starts
// no box with nothing rolled out: a fleet with none makes its first before the launch
// (`versions::ensure_claude`, SKEIN-1382), so a CLI here with no entry named is only what a sandbox
// kept from before, bound read-only and followed live (the next paragraph but one says why). skein names
// only entries a box can be given (`versions::cli_is_bindable`), and the placement record keeps the
// spec's names, not a report from the start (SKEIN-1518 slice 4).
//
// `SKEIN_NPM_PREFIX` exists for the fleet tests, which cannot write the real prefix; skein never
// sets it, and it names where the projection goes, not anything a box chooses.
//
// **The sandbox's own items follow the sandbox, live** (SKEIN-1487). The whole prefix is bound
// read-only at `.skein-sandbox` inside the projection, and each item that is not a rolled-out CLI
// is a link to its own path there, so it reads whatever the sandbox has now: the same as a box
// with nothing rolled out, which binds the prefix itself. The first cut copied each item as it
// was at the box's start, a link as the same link text and a directory as a bind of that one
// directory. A staged install (`skein_npm_install`) then moves `bin/claude` to a new
// `lib/.skein-v.*` and removes the old one, and on 2026-11-13 every box started before that
// install was left with a `claude` naming an emptied directory: the session it was in kept
// running, and every new one said "waiting for claude" and then "not on this box".
//
// Not the sandbox's own `.skein-sandbox`, which its prefix holds when the sandbox is itself a box
// (SKEIN-1971): the live view is bound at that name first, so a link there too is a destination
// bwrap finds taken, and the box does not start. It is still there, inside the live view.

/// One agent CLI a box runs from the depot: the depot entry its version names, and where the
/// entry's command links to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliRow {
    pub entry: String,
    pub pkg: String,
    pub cmd: String,
    pub link: String,
}

/// The agent CLIs of [`super::versions::CLIS`] this box has a version for, whose depot entry has the command,
/// `read_link` answering for a path what it links to.
pub fn cli_rows(
    versions: &str,
    depot: &str,
    read_link: impl Fn(&str) -> Option<String>,
) -> Vec<CliRow> {
    super::versions::CLIS
        .iter()
        .filter_map(|cli| {
            let entry = version(versions, cli.runtime)?;
            let link = read_link(&format!("{depot}/agent-cli/{entry}/bin/{}", cli.command))?;
            Some(CliRow {
                entry: entry.into(),
                pkg: cli.package.into(),
                cmd: cli.command.into(),
                link,
            })
        })
        .collect()
}

/// A directory's names, sorted, those with a leading dot after the rest; empty for one that cannot
/// be read. A name that is not UTF-8 is left out: bwrap's words are text from here on.
pub fn names_in(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|n| (n.starts_with('.'), n.clone()));
    names
}

/// The npm prefix with the box's agent CLIs from the depot in place of the sandbox's: an empty
/// prefix, everything else of the sandbox's linked into it from beside it, the CLIs bound in, the
/// whole made read-only. With no CLI from the depot, a prefix not bound already is bound as it is.
///
/// `ls` lists a directory's names ([`names_in`] in production).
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

// **The fleet's Rust toolchain: on every box's PATH, changed by none of them (SKEIN-1337).**
//
// `bootstrap.sh` installs one toolchain under the fleet root's `.skein`, and every box used to say
// "cargo: command not found" and grow a private `~/.rustup` of its own. Its `bin` is bound over the
// box's own `~/.cargo/bin`, which `box_path` carries, so a crossing's PATH is still a function of
// the box's home alone (`place::box_path`); the session points `RUSTUP_HOME` at it; and
// `CARGO_HOME` is in the repo's tools area if the box has one (SKEIN-1431), else `~/.cargo`.
// What a box cannot do is `cargo install` into `~/.cargo/bin`, which is the shared one, so the
// session points `CARGO_INSTALL_ROOT` at the area's `tools`, else `~/.local` (SKEIN-1349).
//
// Read-only in EVERY box: a covered box already sees `.skein` read-only, but the workshop box and an
// uncovered one see the fleet root as the sandbox does, and one box changing the toolchain would
// change it under all of them. Owner's decision on SKEIN-1337.
//
// `rustup` would then fail on a read-only file system with a message about a settings file. The
// shim bound over the box's `~/.cargo/bin/rustup` says why instead, for the subcommands that change
// a toolchain, and runs the real one for everything else (`rustup show`, a bare `rustup default`).
//
// **The shim is also what `cargo`, `rustc` and every other proxy reach** (SKEIN-1379). bootstrap
// makes them relative links to `rustup` in that same `bin`, so in a box each resolves to this shim,
// and rustup decides which tool to be by the name it was run as. The shim used to `exec` rustup by
// its own path, so `cargo --version` in a box printed rustup's version instead. It is bash, to keep
// the name it was called by with `exec -a`, and it refuses only when that name is `rustup`.
//
// **A toolchain the repo pins and the fleet lacks is named by the shim** (SKEIN-1415). skein names
// it as `rust-repo-missing` in `SKEIN_BOX_VERSIONS`, and the shim is what an agent's `cargo` runs,
// so it is the one place that reaches the agent at the moment it matters. Run as a proxy, in this
// box's tree or under it, where the nearest toolchain file names that channel, with no `+…` or
// `RUSTUP_TOOLCHAIN` choosing another, and with no such toolchain in the `RUSTUP_HOME` in force (a
// box may have its own home that holds it, and then rustup runs it), it says which toolchain is
// missing and what happens next, where rustup said only "could not create temp file …: Read-only
// file system". skein names it only in a toolchain entry's shape, the shim is handed it quoted, and
// it looks at the file with a fixed-string grep, so nothing in the box's tree is run or parsed as
// shell.
//
// **In a box with a repo tools area, rustup's home is the area's `rustup`** (SKEIN-1431), and it is
// writable, so a toolchain the repo pins is installed there once and every box of the repo then
// has it. Which home wins:
//
//   1. The read-only `~/.rustup` described below, when the repo pins a toolchain the depot holds
//      (`rust-repo` in `SKEIN_BOX_VERSIONS`, SKEIN-1415): it is there with no download, and SKEIN-1434
//      retires this path once the area has replaced it.
//   2. Else the area's, whenever the box has an area, with or without a fleet default rolled out.
//   3. Else, with no area, what a box had before: `~/.rustup` for a rolled-out default, or the
//      bootstrap's own home.
//
// In the area, the fleet's toolchain is the default, as a toolchain link named `fleet`, so a repo
// with no toolchain file builds with no download: the rolled-out default when there is one, else
// the bootstrap's `stable-<triple>`. The shim makes the link, in the box and so with the box's own
// power, and remakes it when it names another toolchain; `rustup toolchain link` makes exactly
// this, one symbolic link at `toolchains/fleet` (measured with rustup 1.29.0), and the shim makes it
// by a rename so two boxes doing it at once cannot leave it half made. It writes `settings.toml`
// only when there is none, so a default an agent chose stays. rustup refuses `stable` or a version
// as a link's name, so a toolchain file naming one is installed into the area even when it is the
// fleet's own.
//
// **The install lock.** rustup is not safe for two processes on one home (rust-lang/rustup#988),
// and every box of the repo shares this one. So a proxy run with no toolchain resolved yet asks
// rustup whether the toolchain it would use is there (`show active-toolchain` with auto-install off),
// and only when it is not takes the repo's lock at `.locks/tools` in the area, asks again, and
// installs it (`rustup toolchain install`, which reads the toolchain file's components and targets
// too). A build whose toolchain is there never touches the lock. A proxy rustup itself started,
// which it marks with `RUSTUP_TOOLCHAIN_SOURCE`, is skipped: its toolchain was resolved by the
// rustup that started it, and every `rustc` cargo runs is one. One that names its own `+toolchain`
// (a build script running `cargo +nightly fmt`) is not, as rustup resolved nothing for it.
// `skein-lock` (`src/plugin/bin`) takes the same lock for an agent's own installs.
//
// In the area, rustup may change toolchains, so the shim's refusal is only for `rustup self`. An
// agent's own change (`toolchain install|uninstall`, `update`, `component` or `target add|remove`)
// runs under the same lock, and so does `run --install`; a read (`show`, `which`, `run`) never
// takes it. rustup itself never installs here (`RUSTUP_AUTO_INSTALL=0`, the session), so a proxy that
// gets past the shim says the toolchain is missing rather than install it unlocked.
//
// **Which toolchains, once skein has rolled one out or the repo pins one (SKEIN-1372,
// SKEIN-1415).** Each toolchain is then an immutable entry of the depot,
// `.skein/depot/rust-toolchain/<entry>`, and this box's rustup home is put together here from what
// `SKEIN_BOX_VERSIONS` names: a read-only tmpfs at `~/.rustup` holding the default toolchain, the
// box's repo's own toolchain when its `rust-toolchain.toml` pins one skein has fetched, rustup's
// `settings.toml` naming the default, and the empty `update-hashes` rustup insists on. rustup
// then picks the repo's toolchain by its file, from a home nothing can write (measured 2026-10-30
// with rustup 1.29.0: selection by `rust-toolchain.toml` works from a read-only home once
// `update-hashes` exists). The proxies stay the bootstrap's, bound above.
//
// An entry's name is its toolchain plus what it holds beyond the baseline,
// `1.98.1-<triple>@wasm32-unknown-unknown` (`fleet::versions::toolchain_entry_parts`), and it is
// bound at the toolchain's own name, the part before any `+` or `@`, which is the directory
// rustup looks for. The repo's entry takes that name when the default has the same toolchain,
// since it holds the baseline and more.
//
// **The default.** With a fleet default rolled out, it is that one, also under `stable-<triple>`
// so a repo that says `stable` gets it. With none, it stays what a box had before any of this:
// the bootstrap's own toolchains are bound in beside the repo's and `settings.toml` names the
// bootstrap's `stable-<triple>`, so only a build inside the pinning repo changes.
//
// `~/.rustup` is made by name only when absent and used only when it is a real directory, so a
// link the box put there is never followed out of the box.
//
// With a repo tools area and no depot pin, none of this is made: the area's home is the box's,
// and the default reaches it as the `fleet` link above.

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
    /// The real directories (not links) under the toolchain's `rustup/toolchains`, in name order.
    pub toolchains: &'a [String],
}

/// The Rust toolchain section's words, and the rustup home the session is pointed at.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RustOut {
    pub words: Vec<String>,
    /// `RUSTUP_HOME` in the box: the tools area's, or the read-only `~/.rustup` put together here.
    /// `None` leaves the bootstrap's.
    pub rustup_home: Option<String>,
}

/// Writes one of the box's files, given its name, text and mode, and answers the descriptor bwrap
/// binds it from.
pub type WriteFile<'a> = dyn FnMut(&str, &str, u32) -> Result<i32, String> + 'a;

/// A toolchain name without its `+…` or `@…` suffix, the directory rustup looks for.
fn toolchain_at(name: &str) -> &str {
    name.split(['+', '@']).next().unwrap_or("")
}

/// The shared toolchain's binaries at `~/.cargo/bin` with a `rustup` shim over them, and a
/// `~/.rustup` holding exactly the toolchains this box's versions name, from the depot.
///
/// `own_home` answers whether the home's `.rustup` is, or was made, a real directory, and is asked
/// only when one is needed. `write` writes the shim (`rustup`) and that home's settings
/// (`rustup-settings.toml`); a file it cannot write is the refusal.
pub fn rust(
    i: &RustIn,
    rustup_body: &str,
    own_home: &mut dyn FnMut() -> bool,
    write: &mut WriteFile,
) -> Result<RustOut, String> {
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
        return Ok(out);
    }
    out.words = vec![
        w("--ro-bind"),
        w(i.toolchain),
        w(i.toolchain),
        w("--ro-bind"),
        format!("{}/cargo/bin", i.toolchain),
        format!("{}/{CARGO_BIN}", i.home),
    ];
    if i.rustup {
        let rustup = format!("{}/cargo/bin/rustup", i.toolchain);
        let shim = shim_text(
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
        );
        let fd = write("rustup", &shim, 0o755)?;
        out.words.extend([
            w("--ro-bind-fd"),
            fd.to_string(),
            format!("{}/{CARGO_BIN}/rustup", i.home),
        ]);
    }
    let repo = if pinned == default { "" } else { pinned };
    let repo_at = toolchain_at(repo);
    let mut default_at = toolchain_at(default).to_string();
    if default.is_empty() && !repo.is_empty() {
        default_at = stable.cloned().unwrap_or_else(|| repo_at.to_string());
    }
    if let (Some(area), false) = (i.repo_tools, area_tc.is_empty()) {
        out.rustup_home = Some(format!("{area}/rustup"));
        return Ok(out);
    }
    if (default.is_empty() && repo.is_empty()) || !own_home() {
        return Ok(out);
    }
    let settings = write(
        "rustup-settings.toml",
        &format!(
            "version = \"12\"\ndefault_toolchain = \"{default_at}\"\nprofile = \"minimal\"\n\n[overrides]\n"
        ),
        0o644,
    )?;
    let rh = format!("{}/{RUSTUP_HOME}", i.home);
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
        settings.to_string(),
        format!("{rh}/settings.toml"),
        w("--remount-ro"),
        rh.clone(),
    ]);
    out.rustup_home = Some(rh);
    Ok(out)
}

// --- The commands a box runs in place of the sandbox's: `gh`, `git`, `docker` --------------------
//
// Each shim is one static script (`src/gh-shim.sh`, `src/git-shim.sh`, `src/docker-shim.sh`) with
// the values that are this box's own written in front of it, and each is bound over the resolved
// command for `sudo`'s reason above. The command itself is bound at a second path first, because
// the shim over it shadows the very thing the shim has to run: bwrap resolves every source against
// the original filesystem, so both land however they overlap. That second path is in the box's own
// root because bwrap makes the file it binds over, and a new one in `/run` or `/usr/bin` is refused.
//
// **`gh`** reads the placed tokens on every call, by the same lookup as git (SKEIN-1240,
// SKEIN-1601). skein rewrites the box's token files the moment a key is replaced in Settings and
// removes them when one is forgotten, and the owner's decision is that `gh` uses a replaced key
// straight away. So the shim sets `GH_TOKEN` for each call to the credential helper's answer for
// the repository the call is about, and unsets it when there is none. A `GH_TOKEN` already set wins:
// nothing gives a box one, so whoever set it chose it.
//
// **`git`** turns a dead end into a request. A push to a repository this box cannot write comes back
// from GitHub as a bare 403, and an agent that reads one does not conclude it should ask; it
// retries, tries SSH and edits the remote. The shim is the message and not the boundary: it files
// the ask and then runs the real git, so the push fails exactly as it would have. The token is the
// boundary. Unlike `sudo`, git is on every code path in every box, so anything that is not a push,
// and any surprise on the way, runs the real one.
//
// **`docker`** says whose a container is. Docker records nothing about which box asked: every box
// reaches one daemon at one uid, and every container is under one shared cgroup parent, which is
// what makes them count against the fleet's ceilings. So the shim stamps two things on every
// container a box makes. A label, which is how the box's stop and destroy find them: the stop ends
// them with `docker stop` and keeps them, the destroy removes them with `docker rm -f` (the owner,
// 2026-12-15), the daemon's own ending rather than a signal. And a cgroup under the box's own name
// inside the shared parent, which the stop can reach when dockerd is what has stopped answering.
// `docker compose` makes its containers through the API, so for the commands that make any the shim
// adds one more compose file naming every service with both (SKEIN-1520).
//
// Every box's checkout is a folder called `tree`, which is what compose names a project after. So a
// project nobody named goes by a name with the box's own in it, or two boxes would be given each
// other's data; a stack the box already has under the folder's name keeps that name (SKEIN-2194).
// An old volume under it that nobody can place is asked about before it is used (SKEIN-2198).
//
// It also keeps one box's Docker commands off another's containers (SKEIN-1520): a command that
// ends or changes a container that is not this box's is refused, and so is a `prune` not filtered
// to its label, with the command to run once the person has agreed. Whose a container is: its
// label, else the directory compose recorded it was started from. It is a convention and not a
// boundary: a box holds the daemon and can ask its socket for anything
// (docs/decisions/a-box-is-covered-not-enumerated.md, R11), and skein's stop names every running
// container it cannot attribute. A daemon that cannot be asked, or a compose project that cannot be
// read, has the command run as it was given.

/// What a wrapped command's shim is put over: `real`, where the sandbox's command resolves, and
/// `runs`, what the shim runs in its place, kept at `<root>/bin/<name>.real`. Both bound: the
/// shim from `shim_fd` over `real`.
pub fn wrapped(root: &str, name: &str, real: &str, runs: &str, shim_fd: i32) -> Vec<String> {
    vec![
        "--ro-bind".into(),
        runs.to_string(),
        format!("{root}/bin/{name}.real"),
        "--ro-bind-fd".into(),
        shim_fd.to_string(),
        real.to_string(),
    ]
}

/// What the shim of a command runs behind it: `real`, where the sandbox's command resolves, or, when
/// that is already a skein shim (a box started inside a box, as a test run in one does), the command
/// its `<var>=` line names, if that is a file. A shim over the outer box's shim would speak for both
/// boxes: `gh` would be handed the outer one's token (SKEIN-1342), and `git` would say twice that
/// GitHub is blocked (SKEIN-965). `head` is the first lines of `real`, down to that one.
pub fn behind_shim(var: &str, real: &str, head: &str, is_file: impl Fn(&str) -> bool) -> String {
    shim_says(var, head)
        .filter(|inner| is_file(inner))
        .unwrap_or_else(|| real.to_string())
}

/// The value the shim whose first lines are `head` was written with for `var`, when it has one.
fn shim_says(var: &str, head: &str) -> Option<String> {
    head.lines()
        .filter_map(|l| l.strip_prefix(var)?.strip_prefix('='))
        .map(shell_word_read)
        .find(|value| !value.is_empty())
}

/// Whose containers a box makes and may touch, as its box and that box's fleet root: `own`, or,
/// where the sandbox's `docker` is already a skein shim (a box started inside a box), what that shim
/// says, from its first four lines `head`. The daemon is the outer box's fleet's, and so are the
/// names on its containers: the outer box is the one whose stop has to find them, and a nested
/// box's name may be that of another box there, whose containers it would otherwise be let touch.
pub fn containers_of(own: (&str, &str), head: &str) -> (String, String) {
    match (shim_says("skein_box", head), shim_says("skein_fleet", head)) {
        (Some(name), Some(fleet)) => (name, fleet),
        _ => (own.0.to_string(), own.1.to_string()),
    }
}

/// The `gh` shim's text: the real `gh`, the credential helper it asks, and the box's own repository
/// (empty for one that is not on GitHub), then `body`, `gh-shim.sh`. `skein_gh` is the second line,
/// where [`behind_shim`] reads it.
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

/// The `git` shim's text: the box, the `skein` it files the ask through ([`asks_through`]), the
/// real `git`, and what it says when GitHub is known to be blocked and when it only did not answer
/// (`said`: `place::Way::github_walled_in_a_box`, `github_unreached_in_a_box`), then `body`, `git-shim.sh`.
/// `skein_git` is the fourth line, where [`behind_shim`] reads it.
pub fn git_shim(box_name: &str, asks: &str, root: &str, said: [&str; 2], body: &str) -> String {
    let [walled, unreached] = said;
    shim_text(
        "#!/bin/sh",
        &[
            &[("skein_box", box_name)],
            &[("skein_asks", asks)],
            &[("skein_git", &format!("{root}/bin/git.real"))],
            &[("skein_blocked", walled)],
            &[("skein_unreached", unreached)],
        ],
        body,
    )
}

/// The `docker` shim's text: the box whose containers they are and its fleet root
/// ([`containers_of`], which reads both back), the real `docker`, and where that box's containers
/// go (`fleet::container_cgroup_parent`: a path under `/skein/containers` for a rootful daemon, the
/// box's slice for a rootless one), then `body`, `docker-shim.sh`.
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

/// The ssh-agent cover: an empty file of the box's own, from `fd`, over the sandbox's agent socket.
/// The forwarded agent signs for every repository the host's key reaches. Not telling the box where
/// it is would not be enough, because the path is well known and anything can export it again; with a
/// regular file there, `connect()` fails.
pub fn ssh_agent(sock: &str, fd: i32) -> Vec<String> {
    vec!["--ro-bind-fd".into(), fd.to_string(), sock.to_string()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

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
            let can = |_: &str| writable.then_some(()).ok_or("bwrap: no".to_string());
            let mut said = Vec::new();
            let words = own_binds(&own, &can, &mut |s| said.push(s.to_string())).unwrap();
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
            uncovered_in(&home, &words, &[OWN_STATE]);

            let unheld = Own {
                vartmp_fd: None,
                ..own.clone()
            };
            let why = own_binds(&unheld, &can, &mut |_| {}).unwrap_err();
            assert_eq!(
                why,
                "skein: web-main cannot start: its /var/tmp was not held by skein box-start"
            );
        }
    }

    /// **A box whose `~/.local` is read-only is told what bwrap said, and only a cause that is in
    /// it** (SKEIN-2139).
    ///
    /// What makes it fail: bwrap's words left out, or one cause named for another's words. The last
    /// words are nobody's, so nothing is named for them.
    #[test]
    fn a_read_only_local_is_blamed_on_what_bwrap_said() {
        let causes = [
            (
                "bwrap: Can't bind mount /oldroot/ on /newroot/: Unable to apply mount flags: \
                 remount \"/newroot/mnt/x\": Invalid argument",
                "went away each of the 5 times",
            ),
            (
                "bwrap: Unknown option --overlay-src",
                "bubblewrap 0.10 or newer",
            ),
            (
                "bwrap: Can't make overlay mount on /newroot/h/.local with options \
                 lowerdir=/oldroot/h/.local,userxattr: Invalid argument",
                "A mount point under ~/.local",
            ),
            ("bwrap: Creating new namespace failed: No space left", ""),
        ];
        for (said, cause) in causes {
            let dir = crate::testutil::tempdir();
            let (home, state) = (dir.join("home"), dir.join("state"));
            std::fs::create_dir_all(home.join(".local")).unwrap();
            let own = Own {
                box_name: "web-main",
                home: home.to_str().unwrap(),
                root: "/boxes/web-main",
                state: state.to_str().unwrap(),
                home_fd: 11,
                state_fd: 12,
                vartmp_fd: Some(13),
            };
            let mut told = String::new();
            own_binds(&own, &|_| Err(said.into()), &mut |s| told.push_str(s)).unwrap();
            assert!(told.contains(said), "bwrap's words are not told: {told}");
            for (_, other) in causes.iter().filter(|(_, c)| !c.is_empty()) {
                assert_eq!(told.contains(other), *other == cause, "{said}: {told}");
            }
        }
    }

    /// Fails on any of `words` that is a place in `home` [`covered_in_home`] does not cover, or on
    /// one of `own`, the home's own directories, missing from them.
    fn uncovered_in(home: &str, words: &[String], own: &[&str]) {
        let at: Vec<&Path> = words
            .iter()
            .filter_map(|w| Path::new(w).strip_prefix(home).ok())
            .filter(|rel| !rel.as_os_str().is_empty())
            .collect();
        assert!(own.iter().all(|o| at.contains(&Path::new(o))), "{at:?}");
        for rel in at {
            assert!(
                covered_in_home().any(|c| rel.starts_with(c)),
                "{} is mounted in the home and not listed as covered",
                rel.display()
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
}
