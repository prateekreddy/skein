//! **The walls of a box, as a value** (SKEIN-1518, slice 8): the mount cover a box gets, decided in
//! Rust as a typed, ordered list of bind operations ([`Wall`]), and rendered for the launcher,
//! which applies them to bwrap in this order.
//!
//! Each wall's reasons moved with it, and are beside it in [`cover`]; they were the comments of the
//! launcher's isolation block. What moved is the deciding. Which mounts are an ancestor of the
//! box's own directories, which a later tmpfs would throw away, the shape a managed store and a
//! master copy must have, and the order the covers and the bind-backs go in were shell over
//! the manifest; they are [`cover`] now, and the launcher is handed the result.
//!
//! **What is asked at the start is what only the sandbox can answer.** skein builds the spec where
//! it runs and execs the start into the sandbox, so whether a source is there, is a directory and
//! is not a link is asked by `skein box-start --bwrap`, just before bwrap, as each wall's
//! [`Check`]s ([`apply`]). A wall that gives the box something is left out when its checks fail, as
//! the shell's `[ -d ] &&` left it out. One that hides something is left out only when nothing is
//! there to hide; when it cannot be told, or it cannot be mounted there, the box does not start. The one act in the list is [`Check::Made`], the `private/` directory made before it is
//! covered, because bwrap needs a source that exists.
//!
//! **Rendered as lines, not as bwrap's words**, because of the checks: an argument list would bind
//! a source the start could no longer refuse. Read back by [`read_walls`]. One wall per line, its
//! fields separated by tabs ([`render_walls`]). A path that cannot be written so (a tab or a
//! newline in it) fails closed: a bind-back is left out, which narrows the box, and a cover becomes
//! `refuse`, which stops the start rather than leave the path uncovered.

/// One bwrap mount operation, in bwrap's own terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mount {
    /// `--tmpfs <at>`: an empty directory over `at`, the cover.
    Tmpfs(String),
    /// `--ro-bind <from> <to>`.
    RoBind { from: String, to: String },
    /// `--bind <from> <to>`: writable.
    Bind { from: String, to: String },
    /// `--remount-ro <at>`: what is mounted at `at` made read-only.
    RemountRo(String),
    /// `--ro-bind-data <fd> <at>` of an empty descriptor: an empty, read-only file over `at`,
    /// kept by bwrap itself, so there is no source a box could reach by another path.
    EmptyFile(String),
}

impl Mount {
    /// Where in the box this mount lands.
    pub fn at(&self) -> &str {
        match self {
            Mount::Tmpfs(at) | Mount::RemountRo(at) | Mount::EmptyFile(at) => at,
            Mount::RoBind { to, .. } | Mount::Bind { to, .. } => to,
        }
    }

    /// Whether this takes something away from the box rather than giving it something. Leaving a
    /// cover out widens what a box reaches, so a cover that cannot be rendered stops the start.
    pub fn covers(&self) -> bool {
        matches!(
            self,
            Mount::Tmpfs(_) | Mount::RemountRo(_) | Mount::EmptyFile(_)
        )
    }

    /// The bwrap words this mount is.
    pub fn args(&self) -> Vec<&str> {
        match self {
            Mount::Tmpfs(at) => vec!["--tmpfs", at],
            Mount::RemountRo(at) => vec!["--remount-ro", at],
            Mount::EmptyFile(at) => vec!["--ro-bind-data", "<empty>", at],
            Mount::RoBind { from, to } => vec!["--ro-bind", from, to],
            Mount::Bind { from, to } => vec!["--bind", from, to],
        }
    }
}

/// What the launcher asks of the sandbox before it applies a wall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// `[ -d <path> ]`.
    Dir(String),
    /// A directory and not a link: bwrap follows a link in a source, so a link planted there would
    /// bind its target.
    RealDir(String),
    /// A regular file and not a link.
    RealFile(String),
    /// Made by the launcher as a directory only this uid can enter, then `[ -d ]`.
    Made(String),
    /// Made by the launcher with `mkdir -p` if missing, then `[ -d ]`.
    Ensured(String),
    /// `[ -S <path> ]`: a socket.
    Socket(String),
}

impl Check {
    fn rendered(&self) -> (&'static str, &str) {
        match self {
            Check::Dir(p) => ("dir", p),
            Check::RealDir(p) => ("own", p),
            Check::RealFile(p) => ("file", p),
            Check::Made(p) => ("made", p),
            Check::Ensured(p) => ("mkdir", p),
            Check::Socket(p) => ("socket", p),
        }
    }
}

/// One mount and what must hold for the launcher to apply it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wall {
    pub mount: Mount,
    pub when: Vec<Check>,
}

fn wall(mount: Mount, when: Vec<Check>) -> Wall {
    Wall { mount, when }
}

/// Everything [`cover`] decides from: the inputs the launcher's walls block once read, by the
/// names it read them under.
#[derive(Debug, Clone, Default)]
pub struct CoverOf<'a> {
    /// The box's name, which its drop-boxes and outbox are named by.
    pub name: &'a str,
    /// `$SKEIN_FLEET_ROOT`.
    pub fleet_root: &'a str,
    /// The box's root and its host state directory, the launcher's `$root` and `$state`.
    pub root: &'a str,
    pub state: &'a str,
    /// The host mounts, one per line (`fleet::mount_manifest`); empty leaves them uncovered.
    pub mounts: &'a str,
    /// This box's repository store, and the master copy of a repo that lives only on this machine.
    pub store: &'a str,
    pub master: &'a str,
    /// The workshop box, which gets no mount cover, no `/run` cover and no shell-environment cover.
    pub privileged: bool,
    /// A box running another machine's job (SKEIN-1742): no Docker, no peer network.
    pub visiting: bool,
    /// The sandbox user's `HOME`, which the peer registry is under; empty binds no peer network.
    pub home: &'a str,
    /// The sandbox's per-user runtime directory ([`runtime_dir`]); empty covers none.
    pub runtime_dir: &'a str,
    /// The file the sandbox has every bash source ([`shell_env_file`]); empty covers none.
    pub shell_env_file: &'a str,
}

/// The sandbox's per-user runtime directory: `$SKEIN_RUNTIME_DIR`, a test's seam that nothing in
/// production sets, else `/run/user/<uid>`. skein runs in the sandbox as the uid every box runs
/// as, so its own uid is the boxes'.
pub fn runtime_dir() -> String {
    match std::env::var("SKEIN_RUNTIME_DIR") {
        Ok(dir) if !dir.is_empty() => dir,
        // SAFETY: getuid has no preconditions and cannot fail.
        _ => format!("/run/user/{}", unsafe { libc::getuid() }),
    }
}

/// The sandbox's persistent-environment file, which every bash in it sources.
pub const SHELL_ENV_FILE: &str = "/etc/sandbox-persistent.sh";

/// [`SHELL_ENV_FILE`], or `$SKEIN_SHELL_ENV_FILE`: a test's seam, since the real file is the live
/// sandbox's and must not be written. Nothing in production sets it.
pub fn shell_env_file() -> String {
    match std::env::var("SKEIN_SHELL_ENV_FILE") {
        Ok(file) if !file.is_empty() => file,
        _ => SHELL_ENV_FILE.to_string(),
    }
}

/// `dirname`, for the absolute paths skein builds.
fn dirname(path: &str) -> String {
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some(("", _)) => "/".to_string(),
        Some((parent, _)) => parent.to_string(),
        None => ".".to_string(),
    }
}

/// Whether `path` is strictly inside `dir`, as the shell's `case "$path" in "$dir"/*)` asks it.
fn inside(path: &str, dir: &str) -> bool {
    path.starts_with(&format!("{dir}/"))
}

/// A path with no `.`, `..` or empty step in it, as the launcher's `*/./* | */../* | *//*`
/// refused.
fn plain(path: &str) -> bool {
    path.starts_with('/') && !path.contains("/./") && !path.contains("/../") && !path.contains("//")
}

/// The repo's shared working files for a store skein manages (SKEIN-1324), which sit beside it:
/// `<x>/repos/<id>/store/shared-home` for a store at `<x>/repos/<id>/store/data`. `None` for a store
/// of any other shape, which keeps them inside itself.
pub fn managed_shared_home(store: &str) -> Option<String> {
    managed_store_dir(store).map(|dir| format!("{dir}/shared-home"))
}

/// `<x>/repos/<id>/store` for a store skein manages, the directory its shared home and its old
/// cache sit in beside it; `None` for a store of any other shape.
fn managed_store_dir(store: &str) -> Option<&str> {
    if !plain(store) {
        return None;
    }
    let dir = store.strip_suffix("/data")?;
    let repo = dir.strip_suffix("/store")?;
    let (parent, id) = repo.rsplit_once('/')?;
    let (above, repos) = parent.rsplit_once('/')?;
    (repos == "repos" && !above.is_empty() && !id.is_empty()).then_some(dir)
}

/// Whether `master` has the one shape skein makes a master copy in, `<x>/repos/<…>/master`
/// (SKEIN-1660).
pub fn master_shaped(master: &str) -> bool {
    plain(master)
        && master
            .strip_suffix("/master")
            .is_some_and(|core| core.len() > 1 && core[1..].contains("/repos/"))
}

/// **The walls**: every mount the cover makes, in the order bwrap must apply them.
///
/// The order is the cover's whole correctness, because bwrap applies its arguments in turn and a
/// tmpfs written after a bind of something beneath it throws that bind away. So: first every host
/// mount that CONTAINS the fleet root or the state parent (SKEIN-219), then the fleet root, its
/// `.skein` read-only, `private/` hidden, the drop-boxes and this box's outbox bound back, the
/// box's root, the state parent hidden with the box's state read-only, then every other host mount
/// covered, and only after every cover the store, its shared home and the master copy bound back.
/// The reasons for each are beside it below.
///
/// For the workshop box, which is given the sandbox as it is, none of that: only the two `private/`
/// covers ([`private_covers`]), last, which every box gets.
pub fn cover(of: &CoverOf) -> Vec<Wall> {
    let mut walls = if of.privileged {
        Vec::new()
    } else {
        mount_cover(of)
    };
    walls.extend(repo_cache(of.store));
    if !of.privileged {
        walls.extend(run_covers(of.runtime_dir));
        walls.extend(rootless_docker(of));
        walls.extend(cgroup_cover());
    }
    if of.visiting {
        walls.extend(visiting_docker());
    }
    walls.extend(peer_network(of));
    if !of.privileged {
        walls.extend(shell_env_cover(of.shell_env_file));
    }
    walls.extend(private_covers(of));
    walls
}

/// **No box reads anything under `private/`: the fleet's or skein's home's** (SKEIN-2002, route 5).
///
/// Two directories hold everything skein authenticates with: `.skein/private/` under the fleet root
/// (its tmux sockets, the fleet agent's), which [`mount_cover`] already covers for every box but the
/// workshop box, and `private/` at the top of skein's home, the store (the API token, the stored
/// GitHub tokens, the broker's book and CA key, the fleet's login). In the fleet that home is one
/// mount, and a box's manifest names only the two directories under it a box is given (`repos/`
/// and `boxes/`), so nothing above covered the home itself: every box saw its top, `private/`
/// included. So both are covered here, for every box, the workshop box too, which keeps everything
/// else it is given.
///
/// Last, after every bind: nothing is bound back beneath either directory, and a tmpfs written
/// before a bind beneath it would be the one thrown away. Each only where it is a directory, which
/// is the launcher's [`Check::Dir`]. skein's home is the state parent's parent
/// (`state::boxes::of_box` is `<home>/boxes/<box>`).
fn private_covers(of: &CoverOf) -> Vec<Wall> {
    let mut walls = Vec::new();
    if of.privileged && !of.fleet_root.is_empty() {
        let fleet_private = format!("{}/.skein/private", of.fleet_root);
        walls.push(wall(
            Mount::Tmpfs(fleet_private.clone()),
            vec![Check::Dir(fleet_private)],
        ));
    }
    if !of.state.is_empty() {
        // However the home is written, an empty step or a `.` in it left out.
        let home = dirname(&dirname(of.state));
        let home: std::path::PathBuf = std::path::Path::new(&home).components().collect();
        let home_private = format!("{}/private", home.display());
        walls.push(wall(
            Mount::Tmpfs(home_private.clone()),
            vec![Check::Dir(home_private)],
        ));
    }
    walls
}

/// The mount cover proper (slice 8a): every wall a box that is not the workshop box gets from
/// the fleet root, its state and the host's mounts.
fn mount_cover(of: &CoverOf) -> Vec<Wall> {
    let fleet = of.fleet_root;
    let skein = format!("{fleet}/.skein");
    let state_parent = dirname(of.state);
    let owned = [fleet.to_string(), state_parent.clone()];
    let mounts: Vec<&str> = of.mounts.lines().filter(|m| !m.is_empty()).collect();
    let mut walls = Vec::new();

    // --- first, any mount this box's own directories live INSIDE (SKEIN-219) ---------------------
    //
    // A mount that CONTAINS the fleet root or the state parent cannot be covered by the loop
    // further down: bwrap applies its arguments in order, so a tmpfs over `~/.skein` written after
    // the binds of `~/.skein/boxes/<box>` throws them away, and the box comes up with no state at
    // all. That is why the loop skips ancestors — and skipping is not covering. The fleet
    // skein-server runs inside is mounted at exactly such an ancestor (the volume
    // holding `credentials/`, `private/api-token` and `private/github-pats/`), so from every box on
    // that fleet the fleet's own credentials were one `cat` away. Measured, not reasoned:
    // `tests/isolation_bwrap/` runs bwrap and reads them back.
    //
    // Ordering rather than enumeration, so nothing has to be listed: cover the ancestor HERE,
    // before the two entitlements are bound back below. bwrap resolves every `--bind` source
    // against the original filesystem, so those binds still name the real directories through the
    // tmpfs — the same property the covers below already rely on. Equality is left to the loop: a
    // mount that IS the fleet root or the state parent is already covered by the two covers that
    // follow.
    for m in &mounts {
        if owned.iter().any(|o| inside(o, m)) {
            walls.push(wall(
                Mount::Tmpfs(m.to_string()),
                vec![Check::Dir(m.to_string())],
            ));
        }
    }

    walls.push(wall(Mount::Tmpfs(fleet.to_string()), vec![]));
    walls.push(wall(
        Mount::RoBind {
            from: skein.clone(),
            to: skein.clone(),
        },
        vec![Check::Dir(skein.clone())],
    ));
    // --- the one directory under `.skein` that is skein's alone (SKEIN-516 Rule 1) ---------------
    //
    // `.skein` is bound back READABLE just above, which is right for the launcher, the credential
    // helper and the toolchain and wrong for everything skein authenticates with. What used to
    // stand between a box and those bytes was one empty file bound over one name — so the fleet
    // agent's token was covered and the review call's GitHub credential, written to the same
    // directory by the same argument, was not. An enumeration protects what somebody remembered.
    //
    // So it is a DIRECTORY that is covered, not a list of files: what skein puts under `private/` —
    // the fleet agent's token, the socket the fleet agent listens on, and the credential a model
    // call acts with while the call is in flight — goes away with one `--tmpfs`. Anything skein
    // puts there later is covered the day it is written, with nobody remembering to add it, which
    // is the property the per-file cover could not have. That argument is the point of this block
    // and it stands.
    //
    // **`server.tmux` is under the cover too now, and it is the reason to say what this block is
    // for** (SKEIN-529). It is the socket the cockpit's own tmux server is supervised on, and for
    // most of a year it sat BESIDE `private/` at the top of `.skein`, in the half every box can
    // read — so every box could `connect()` to it, tmux admits a client whose peer uid matches its
    // own, which every box's does, and a tmux client is a place the server runs a command
    // (`MSG_SHELL`, `MSG_EXEC`). `0600` separates nothing under one fleet-wide uid. What had kept
    // it out there was not a judgement about the risk: the path is spelled again in `bootstrap.sh`,
    // and moving one spelling without the other gives a fleet two tmux servers contending for the
    // cockpit's port. They moved together.
    //
    // Nothing in a box wants it. Every caller reaches that socket at *sandbox* scope, outside every
    // box's namespace, where this tmpfs is not applied at all.
    //
    // A `--tmpfs` and not a `--ro-bind` of an empty directory, because a socket is not stopped by a
    // read-only mount: `connect()` on a unix socket asks nothing of the filesystem's write
    // permission, so the fleet agent's socket would still be reachable from every box (kernel
    // `sb_permission` returns EROFS for regular files, directories and symlinks — not for sockets).
    // A tmpfs replaces the directory rather than restricting it, and a name that is not there
    // cannot be connected to. That is the whole of what moving `server.tmux` in here bought: the
    // same reasoning, now applied where the mount actually is rather than beside it.
    //
    // Made by the launcher ([`Check::Made`]), outside the namespace, for the same two reasons the
    // request drop-boxes below are: bwrap needs a source that exists, and it cannot make one under
    // the read-only mount it just applied. Ordering, as everywhere in this block — the later,
    // narrower mount is the one that wins.
    let private = format!("{skein}/private");
    walls.push(wall(
        Mount::Tmpfs(private.clone()),
        vec![Check::Made(private)],
    ));

    // --- the three drop-boxes a box may WRITE into, inside the read-only `.skein` ----------------
    //
    // Read-only `.skein` is right for everything in it except the one thing a box is supposed to
    // put there: a request for its owner to approve. `box-request package` (which the sudo shim runs
    // on every `sudo apt-get install`) and `box-request write` (which the git shim runs on a refused
    // push, and which the handoff brief tells the agent to run by hand) both begin with `mkdir -p
    // .../requests` — under a read-only mount. Both therefore failed, always, and said so politely:
    // "skein could not file the request from here". Measured on a fleet of eleven boxes running for
    // weeks: neither request directory existed, because the only thing that creates them is the
    // half that cannot write.
    //
    // So the *directories* are bound read-write and nothing else is. They are created by the
    // launcher's drop-box loop, before it applies these walls, because that runs outside the
    // namespace where `.skein` is still writable — and because bwrap needs a source that exists.
    // Applied after the `--ro-bind` above, since bwrap takes its arguments in order and the later,
    // narrower mount is the one that wins.
    //
    // **`requests/<box>/`, not `requests/`, and the difference is who a request is from.**
    // Unmasking the queue as one shared directory is the second of the three steps
    // docs/decisions/the-approving-side-keeps-the-bytes.md puts in order — "bind the artifact, make the request path per box, *then* unmask" — and
    // it was the step that got skipped. With one directory every box could delete, rewrite or flip
    // the state of every other box's pending request, and could file one in another box's name; the
    // only thing standing against the last of those was `$SKEIN_BOX`, which is an environment
    // variable of a process the box owns. On the old gitgate queue that was not an attribution
    // nicety: the grant is built from the request's box, and the refresher writes the minted GitHub
    // token into the box the grant names. A git write is an envelope in the box's outbox now, which
    // holds it the same way.
    //
    // Per box, the identity of a request is the directory it is in — a fact about the mount
    // namespace rather than a value the box supplied — and no box has a writable path to any
    // other's. Boxes can still READ each other's asks through the read-only queue root, which is
    // deliberate: they share a uid, `substrate.rs` says at length that this gate is a chokepoint
    // and not a wall, and the boxes read each other's ports and claims. A package request and a git
    // write are no longer filed here at all: each is an envelope in the outbox, and the same
    // package asked by two boxes is merged on the host.
    //
    // Each is bound the same way for the same reason: the directory is who asked. `jobs` is
    // `skein-job`'s queue for a slot. `asks`, `substrate` and `gitgate` were three more until what
    // a box filed in them moved into the outbox below (SKEIN-1517, slices 5, 7 and 8): questions,
    // permission prompts and rule asks, then packages, disk asks and the restart and measure asks,
    // then git writes. `ports` (`skein-port`, SKEIN-1880) and `claims` (`skein-claim`, SKEIN-1873)
    // are not asks at all: skein never reads them, and the boxes read each other's, which is why
    // each box's must be its own to write and every other box's readable.
    //
    // What a box gains is exactly the ability to ask, which is what the cockpit's approval panels
    // were built for. It gains no ability to answer: the grants, the decisions and the package
    // manifest all live elsewhere under `.skein` and stay read-only.
    for asking in ["jobs", "ports", "claims"] {
        let drop = format!("{skein}/{asking}/requests/{}", of.name);
        walls.push(wall(
            Mount::Bind {
                from: drop.clone(),
                to: drop.clone(),
            },
            vec![Check::Dir(drop)],
        ));
    }

    // --- the outbox and the reports: every box's hidden, this box's own bound back writable ------
    //
    // Unlike the drop-boxes above, whose queue roots every box can READ, no box sees another box's
    // outbox at all: a tmpfs covers `.skein/outbox`, this box's own directory is bound back over
    // it, and the tmpfs is then made read-only, so the box cannot make itself a directory under
    // another box's name either (it would land in this namespace alone, and a tool that wrote there
    // would say "asked" for a question nobody can see). docs/designs/one-outbox.md §2.3 is the
    // design.
    //
    // The box's own directory is bound only when it is a directory and not a link. bwrap follows a
    // link in a bind's source, so a link planted at `outbox/<box>` would bind its target, which
    // could be anything under `.skein`, writable into the box.
    //
    // The box's reports are kept apart the same way, and for the same reason the other way round:
    // what a box writes there is what the board shows of it (SKEIN-1896).
    for kept in ["outbox", "reports"] {
        let kept_root = format!("{skein}/{kept}");
        let own = format!("{kept_root}/{}", of.name);
        let there = Check::Dir(kept_root.clone());
        walls.push(wall(Mount::Tmpfs(kept_root.clone()), vec![there.clone()]));
        walls.push(wall(
            Mount::Bind {
                from: own.clone(),
                to: own.clone(),
            },
            vec![there.clone(), Check::RealDir(own)],
        ));
        walls.push(wall(Mount::RemountRo(kept_root), vec![there]));
    }

    walls.push(wall(
        Mount::Bind {
            from: of.root.to_string(),
            to: of.root.to_string(),
        },
        vec![],
    ));
    // The state parent is a separate mount (the host's `~/.skein/boxes`), so it needs its own
    // cover. Guarded on the two being different directories: if a fleet ever put box state inside
    // the fleet root, a tmpfs over it here would erase the bind just made above.
    //
    // READ-ONLY, and the box loses nothing by it. Architecture §2.1 divides a box's durable state by
    // who writes it, and this directory holds two kinds:
    //
    //   * **recorded** — `claude-projects/`, the box's own conversation. Bound read-WRITE by the
    //     launcher before these walls, at `$HOME/.claude/projects`, which is where the agent
    //     actually writes it. A separate mount of the same directory, so read-only here costs
    //     nothing there.
    //   * **artifact** — `git-tokens/`, which the HOST mints and places and this box only ever
    //     reads. A box that could write it could write itself a token for a repository it was not
    //     given.
    //
    // Nothing in a box writes here through this path. The launcher's own `mkdir`/`chmod` on the
    // token directory run before `exec bwrap`, outside this namespace, and the resize archives are
    // written by the sandbox at fleet scope. Read-only is also what keeps `declared/` gone rather
    // than merely moved: SKEIN-7 took the four security-deciding files out of this directory, and
    // this makes putting one back impossible rather than unfashionable.
    if state_parent != fleet {
        let there = Check::Dir(state_parent.clone());
        walls.push(wall(
            Mount::Tmpfs(state_parent.clone()),
            vec![there.clone()],
        ));
        walls.push(wall(
            Mount::RoBind {
                from: of.state.to_string(),
                to: of.state.to_string(),
            },
            vec![there],
        ));
    }

    if of.mounts.is_empty() {
        return walls;
    }
    // --- and every OTHER host path the sandbox mounts --------------------------------------------
    //
    // The two covers above are written against paths skein chose, so they could be spelled here.
    // The rest cannot: `fleet_mounts()` also binds in every repo's store and every repo's work
    // tree, and for a repo added by path those are wherever the person keeps their code. No rule
    // written over `~/.skein` reaches `/home/you/code/thing`, so the cover has to be told what to
    // cover.
    //
    // Hence an INVERSION rather than a list of things to hide: tmpfs each mount, then bind back the
    // two paths this box is entitled to. Anything skein starts mounting later is covered the day it
    // appears, with nobody remembering to add it — which is the property a hide-list cannot have.
    //
    // What the box loses, and each of these was reachable read-write until now:
    //   * every OTHER repo's store — its memory, its mailbox, its skills, its boot records;
    //   * every other repo's work tree on the host;
    //   * its own repo's work tree, at all — not read-write, not read-only. It was bound
    //     read-only for exactly one thing, a list of gitignored files to put in each checkout, and
    //     that list is gone (SKEIN-1619): a file a project keeps out of git goes in `~/shared`.
    //     Nothing a box does needs the tree its user works in, and a box that cannot see it cannot
    //     have `core.fsmonitor` in its `.git/config` executed as the host user either.
    //
    // An empty manifest ⇒ none of this, deliberately: it is a box skein could not match to a
    // repository (`fleet::mount_manifest`), and the two wrong guesses are not symmetric: covering
    // with nothing bound back takes the store away and the box never provisions, while covering
    // nothing leaves it where the sandbox put it, which it says at every start.
    for m in &mounts {
        // The two covers above are already in the list, and a tmpfs over one of them — or over
        // anything they sit inside — lands AFTER them in the argument list and throws their binds
        // away. The box would come up with no root of its own and no state, which is a worse
        // failure than the exposure this cover exists to close. Ancestors and not just equality: a
        // store or a work tree at `~/.skein` would be an ancestor of `~/.skein/boxes`.
        //
        // Skipped HERE because it was already covered THERE: the block above tmpfs'd every ancestor
        // before the entitlements were bound back, which is the only order in which both hold
        // (SKEIN-219). Skipping without that block is what left a volume-mounted fleet's
        // credentials readable from every box.
        if owned.iter().any(|o| o == m || inside(o, m)) {
            continue;
        }
        walls.push(wall(
            Mount::Tmpfs(m.to_string()),
            vec![Check::Dir(m.to_string())],
        ));
    }
    // After every tmpfs, never between them: a bind whose destination is under a mount covered
    // later in the argument list is thrown away by the tmpfs that follows it. Two repos sharing a
    // parent directory is enough to hit that, and the symptom is one box of the pair starting fine.
    if !of.store.is_empty() {
        walls.push(wall(
            Mount::Bind {
                from: of.store.to_string(),
                to: of.store.to_string(),
            },
            vec![Check::Dir(of.store.to_string())],
        ));
    }
    // And the repo's shared working files, which for a store skein manages sit BESIDE the store
    // (`store/shared-home`), under the same cover, so they are bound back the same way (SKEIN-1324,
    // docs/decisions/shared-home-outside-claude.md). The shape is box-self.sh's
    // `skein_shared_home`: `store/data`. A store of any other shape keeps them inside itself and
    // needs nothing more. Never a link.
    if let Some(shared) = managed_shared_home(of.store) {
        walls.push(wall(
            Mount::Bind {
                from: shared.clone(),
                to: shared.clone(),
            },
            vec![Check::RealDir(shared)],
        ));
    }
    // And, for a box of a repo that lives only on this machine, the repo's master copy
    // (SKEIN-1660): the bare repository that is `origin` in its checkout, where a GitHub repo's box
    // has a URL, so a push from inside the box has somewhere to land. skein names it only for such
    // a box (`repos::box_master_copy`). It is not the repo's mirror, which stays under the cover
    // for every box: skein runs git in a mirror, and only ever fetches from a master copy, because
    // the boxes bound it can write its config. Only the shape skein makes, `repos/<id>/master`, and
    // never a link.
    //
    // Its `config` is bound again over that, read-only (SKEIN-1674). skein has just set
    // `receive.denyNonFastForwards` and `receive.denyDeletes` in it (`repos::guard_master_copy`),
    // and a push to a path is received by git run in this box, which obeys that file; read-only,
    // the box cannot unset them, and as a mount point it cannot be renamed over or removed. A
    // master copy whose `config` is not a plain file is not bound at all: no push lands rather than
    // an unrefused one.
    if master_shaped(of.master) {
        let config = format!("{}/config", of.master);
        let when = vec![
            Check::RealDir(of.master.to_string()),
            Check::RealFile(config.clone()),
        ];
        walls.push(wall(
            Mount::Bind {
                from: of.master.to_string(),
                to: of.master.to_string(),
            },
            when.clone(),
        ));
        walls.push(wall(
            Mount::RoBind {
                from: config.clone(),
                to: config,
            },
            when,
        ));
    }
    walls
}

/// The repo's old download cache, bound back so it can be cleaned (slice 8b).
fn repo_cache(store: &str) -> Vec<Wall> {
    // --- This repo's old download cache on the host, still bound so it can be cleaned (SKEIN-1350)
    //
    // Kept once per repo at `store/cache` beside `store/data` (`kit::repo_cache_dir`) until
    // SKEIN-1431 moved every cache into the repo's tools area below. No tool is pointed at it any
    // more and nothing here removes it. It is still bound back, at its own path and after every
    // tmpfs, because skein lists it as cleanable and a box's agent removes what skein listed from
    // inside the box (`skein_clean`, SKEIN-1356): a covered box would otherwise find nothing there
    // to remove. Only a store of the managed shape has one, only as a real directory, never a link.
    let Some(dir) = managed_store_dir(store) else {
        return Vec::new();
    };
    let cache = format!("{dir}/cache");
    vec![wall(
        Mount::Bind {
            from: cache.clone(),
            to: cache.clone(),
        },
        vec![Check::RealDir(cache)],
    )]
}

/// The covers over `/run` (slice 8b), for every box but the workshop box.
fn run_covers(runtime_dir: &str) -> Vec<Wall> {
    // --- /run: what the cover never reached (docs/decisions/a-box-is-covered-not-enumerated.md, R11)
    //
    // Every cover above is about paths skein chose. `/run` is not one of them, and three things
    // live there that every box shares because every box is the same uid:
    //
    //   * `/run/user/<uid>` — the per-user runtime directory, one for the whole sandbox. A private
    //     tmpfs, with exactly ONE named hole in it: `cc-socks`, bound back by the peer-network
    //     block below. The original argument for the cover was "empty today, which is exactly when
    //     to close it — a private tmpfs costs nothing now and stops it becoming a channel the first
    //     time something puts a socket in it". Something did: the agent runtime's inbox sockets.
    //     That retires the premise, not the requirement — the cover stays, and what changes is that
    //     the one channel through it is declared, reasoned about and tested rather than discovered
    //     later.
    //   * `/run/secrets` — world-writable and sticky. Same treatment, and no hole.
    //   * `/run/docker.sock` — **deliberately left reachable**, and R11 of
    //     docs/decisions/a-box-is-covered-not-enumerated.md says why: skein points
    //     the sandbox's dockerd at the workload cgroup precisely so containers a box starts are
    //     accounted for. Covering it would remove a capability the design supports. What it grants
    //     — a container in this sandbox, as root, with any bind mount — is written down there
    //     rather than here.
    //
    // `$SKEIN_RUNTIME_DIR` names the same directory under another name, and nothing in production
    // sets it. It is here because the cover and its one hole are only worth as much as the test
    // that runs them, and the honest test plants a file in the runtime directory and asks a real
    // bwrap namespace whether it is there — which against `/run/user/1000` means writing into the
    // live fleet's own runtime directory, beside the inbox sockets of running agents. Named the way
    // `$SKEIN_FLEET_ROOT` is, set by the host or by nobody, never by a box: a box cannot reach the
    // launcher's environment any more than it can reach `$SKEIN_BOX_PRIVILEGED`.
    // `the_walls_test_seams_default_to_the_paths_production_has` reads both with their variables
    // unset, so the seam cannot quietly become the production value.
    let mut walls = Vec::new();
    if !runtime_dir.is_empty() {
        walls.push(wall(
            Mount::Tmpfs(runtime_dir.to_string()),
            vec![Check::Dir(runtime_dir.to_string())],
        ));
    }
    walls.push(wall(
        Mount::Tmpfs("/run/secrets".to_string()),
        vec![Check::Dir("/run/secrets".to_string())],
    ));
    walls
}

/// Where the kernel's cgroup tree is mounted, which every box sees through `--dev-bind / /`.
pub const CGROUP_MOUNT: &str = "/sys/fs/cgroup";

/// The cgroup tree, read-only for every box but the workshop one (SKEIN-2026).
///
/// **Why.** Every box runs as agent, and a cgroup file agent owns is one any box could write:
/// raise a ceiling, end another box's processes through its `cgroup.kill` (which the kernel does
/// for the writer, outside the Landlock signal scope, src/scope.rs), or move a process out of its
/// own cgroup. Rootless Docker made the containers' cgroups agent's (systemd delegates agent's user
/// manager's subtree to it), and SKEIN-2020 puts the boxes' own there too. The boxes' cgroups under
/// `/skein` are root's today, so on a fleet without rootless Docker this changes nothing a box could
/// do; it is there so that nothing ever has to be root's for a box to leave it alone.
///
/// **Nothing in a box writes a cgroup.** The launcher places the box before `exec bwrap`, and
/// skein-server does the rest from outside; a box only reads them (its MCP server reads
/// `/proc/self/cgroup` and `cgroup.procs`), and a read-only bind leaves every read as it was.
///
/// **What it does not depend on, and what it does.** A box that makes a user namespace of its own
/// inherits this mount read-only and locked, so it cannot remount it writable. A cgroup2 it mounts
/// fresh in a cgroup namespace of its own is rooted at the box's own cgroup, and the kernel
/// (`nsdelegate`, which systemd mounts the tree with) refuses writes at that root except to
/// `cgroup.procs`, `cgroup.threads` and `cgroup.subtree_control`, so it can neither lift its own
/// ceiling nor reach another box's. The same files reached through `/proc/<pid>/root` or `cwd` of
/// an agent process outside the box are the kernel's to refuse: every box is in a user namespace of
/// bwrap's making, and a ptrace-class access to a process of another user namespace needs
/// CAP_SYS_PTRACE there, which a box has none of; a scoped box's Landlock domain refuses it again.
/// tests/isolation_bwrap/cgroupwall.rs proves each.
///
/// A bind rather than `--remount-ro`, because bwrap makes a bind read-only recursively and a
/// cgroup v1 tree is many mounts. The path is a constant, so it always renders.
fn cgroup_cover() -> Vec<Wall> {
    vec![wall(
        Mount::RoBind {
            from: CGROUP_MOUNT.to_string(),
            to: CGROUP_MOUNT.to_string(),
        },
        vec![Check::Dir(CGROUP_MOUNT.to_string())],
    )]
}

/// A rootless daemon's socket, bound back through the `/run` cover (SKEIN-2016).
///
/// In the fleet image Docker is rootless, and its socket is in agent's runtime directory, which
/// [`run_covers`] hides behind a tmpfs; `/run/docker.sock` is a link to it there, so without this a
/// box's `docker` would find nothing. The one socket, not the directory: everything else in it stays
/// private per box. Only where it is a socket, so a sandbox with a rootful daemon at
/// `/run/docker.sock` (sbx) binds nothing, and never for a visiting box, which reaches no Docker.
///
/// What a box reaches through it is a daemon that is agent, not root: a container it starts can do
/// what agent can and no more (image/README.md, "Docker"). R11 of
/// docs/decisions/a-box-is-covered-not-enumerated.md is still the reason it is reachable at all.
fn rootless_docker(of: &CoverOf) -> Vec<Wall> {
    if of.visiting || of.runtime_dir.is_empty() {
        return Vec::new();
    }
    let sock = format!("{}/docker.sock", of.runtime_dir);
    vec![wall(
        Mount::Bind {
            from: sock.clone(),
            to: sock.clone(),
        },
        vec![Check::Socket(sock)],
    )]
}

/// A visiting box's Docker socket, covered (slice 8b).
fn visiting_docker() -> Vec<Wall> {
    // A visiting box reaches no Docker (see `visiting`): an empty read-only file over the socket,
    // as the shell-environment file below is covered, so connecting to it is refused.
    let sock = "/run/docker.sock".to_string();
    vec![wall(
        Mount::EmptyFile(sock.clone()),
        vec![Check::Socket(sock)],
    )]
}

/// The peer network, both halves or neither (slice 8b).
fn peer_network(of: &CoverOf) -> Vec<Wall> {
    // --- The peer network: discovery and transport, together, for every box
    // (docs/decisions/a-box-is-covered-not-enumerated.md, R11) ---------------------------------------
    //
    // Claude Code's session-to-session messaging is TWO shared paths, and skein controls them
    // separately: `ListAgents` finds a session by reading `~/.claude/sessions/<pid>.json`
    // (DISCOVERY), and `SendMessage` reaches it over the inbox socket that session opened in the
    // runtime directory's `cc-socks/` (TRANSPORT). Both are sandbox-wide, so both are shadowed —
    // discovery by the private `$HOME` this box gets, transport by the `/run` cover directly above
    // — unless something binds them back. This block is that something, and it is one block on
    // purpose.
    //
    // **Every box, of every repo, and no switch** (SKEIN-1618, the owner on 2026-12-09). Neither
    // path has a repo in it: the registry is the sandbox's and so is the socket directory, so a box
    // of one repo finds and reaches a running box of another exactly as it does one of its own.
    // That is the one thing that crosses the wall between repos, and the model says so in as many
    // words: a box does not see another repo's checkout, store, memory, `~/shared` or tokens, and
    // "messaging between boxes stays open" (docs/decisions/repos-are-the-trust-boundary.md).
    // Nothing else comes through with it: these two directories hold a registration and a socket
    // per session and nothing of any repo's, and `tests/isolation_bwrap/network.rs` asks a real
    // namespace both questions at once.
    //
    // There was a per-repo switch here, `SKEIN_BOX_PEERS`, which took a repo's boxes off the
    // network. It had no control anywhere but a hand-edited file, and it is gone with its variable:
    // an old host that still sets it is not read.
    //
    // **They are never independently bound.** Skein ran the half-open configuration for months:
    // registry shared, sockets tmpfs'd away. Every box advertised an inbox nothing could reach,
    // peers addressed it because the registry said it was there, and neither end was told — the
    // sender's message went out over Anthropic's servers instead, needing a claude.ai login this
    // fleet should not need to talk to itself, unavailable on Bedrock, Vertex and Foundry, and
    // offline for any box whose connection had dropped. Half-open is worse than either whole state,
    // because the cost lands on a sender who did nothing wrong and has no way to find out why.
    // Hence: both binds or neither, and a failure to prepare either half leaves the other one
    // unbound rather than advertising.
    //
    // **What an open peer network costs, stated here rather than discovered later.** Every box in a
    // fleet is the same uid, so the socket's own protection — the runtime restricts it to the
    // operating system user — separates nothing here. The mount is the only boundary and it is
    // deliberately open, and with `crossSessionInbound: accept` seeded above there is no approval
    // gate left between boxes: any box can put text of its choosing in front of any other box's
    // agent, and that agent may hold credentials the sender does not, a token for another repo
    // among them. What the receiving side still does is real but partial — it says the message came
    // from another session rather than from you, grants it no approval and no configuration change,
    // and never runs commands out of its text. That is why a relayed human review travels as a
    // NOTICE whose authoritative copy stays in the read-only owner inbox no box can write
    // (SKEIN-382), and why anything else delivered over this socket owes the same split.
    //
    // Deliberately NOT under the privileged check, unlike every cover above it: the workshop box is
    // on the same network as every other box. Both sources created before either is bound: bwrap
    // resolves a source against the original filesystem and fails the whole namespace on one that
    // is missing, so the first box to start in a fresh sandbox would otherwise get discovery and no
    // transport — the exact half-state. Neither half for a visiting box (see `visiting`): another
    // machine's code puts no text in front of this machine's agents.
    if of.visiting || of.home.is_empty() || of.runtime_dir.is_empty() {
        return Vec::new();
    }
    let sessions = format!("{}/{}", of.home, super::binds::PEER_SESSIONS);
    let socks = format!("{}/cc-socks", of.runtime_dir);
    let both = vec![
        Check::Ensured(sessions.clone()),
        Check::Ensured(socks.clone()),
    ];
    vec![
        wall(
            Mount::Bind {
                from: sessions.clone(),
                to: sessions,
            },
            both.clone(),
        ),
        wall(
            Mount::Bind {
                from: socks.clone(),
                to: socks,
            },
            both,
        ),
    ]
}

/// The sandbox's persistent-environment file, covered (slice 8b).
fn shell_env_cover(file: &str) -> Vec<Wall> {
    // --- The file the sandbox has every bash source (SKEIN-1491) ---------------------------------
    //
    // `/etc/sandbox-persistent.sh` belongs to the sandbox, not to skein. `/etc/profile.d` and
    // `/etc/bash.bashrc` source it in every login and every interactive shell, and export
    // `BASH_ENV` naming it, so every non-interactive bash sources it too. It is owned by the uid
    // every box runs as, and `--dev-bind / /` left it writable in every box: one line appended by
    // one box ran in every later bash of every box of every repository.
    //
    // So a box gets an EMPTY, READ-ONLY file there instead of the sandbox's. Empty and not the
    // sandbox's own copy read-only, for two reasons. A box started before this cover existed could
    // write the real file, and what it wrote is still in it. And a box is given the sandbox's
    // environment by its list (`place::INHERITED_ENV`), a list of names, and this file would be a
    // second way in that the list does not govern. Measured in this sandbox on 2026-11-17: the file
    // is 0 bytes, so nothing a box has today comes from it.
    //
    // `--ro-bind-data` copies what the descriptor holds, which is nothing, into a file bwrap keeps
    // itself and binds read-only, so there is no source file a box could reach by another path.
    // Only where the file exists as a regular file: bwrap would otherwise create the mount point,
    // and with `/` bound whole that is a write into the sandbox's own `/etc`. Where it is absent
    // there is nothing for a profile to source, and `/etc` is not a directory a box can make it in.
    //
    // Not for the workshop box, which is given the sandbox as it is (as the `/run` cover above is
    // not). `tests/fleet_launch/shellenv.rs` writes to the file from inside a real box and reads it
    // back.
    if file.is_empty() {
        return Vec::new();
    }
    vec![wall(
        Mount::EmptyFile(file.to_string()),
        vec![Check::RealFile(file.to_string())],
    )]
}

/// A field a line can carry: not empty, and no tab or newline to split it.
fn renderable(field: &str) -> bool {
    !field.is_empty() && !field.contains(['\t', '\n'])
}

/// The walls as the launcher reads them (`SKEIN_BOX_WALLS`): one per line, `<op>`, the source,
/// the destination, then each check as `<kind>:<path>`, separated by tabs. A wall that cannot be
/// written so is left out when it gives the box something, and is `refuse` when it covers.
pub fn render_walls(walls: &[Wall]) -> String {
    let mut out = String::new();
    for w in walls {
        let (op, from, to) = match &w.mount {
            Mount::Tmpfs(at) => ("tmpfs", at, at),
            Mount::RemountRo(at) => ("remount-ro", at, at),
            Mount::EmptyFile(at) => ("empty", at, at),
            Mount::RoBind { from, to } => ("ro-bind", from, to),
            Mount::Bind { from, to } => ("bind", from, to),
        };
        // A cover at a path that is not whole, or climbs, could land beside what it must cover.
        let climbs = !to.starts_with('/') || to.split('/').any(|step| step == "..");
        let fits = !(w.mount.covers() && climbs)
            && renderable(from)
            && renderable(to)
            && w.when.iter().all(|c| renderable(c.rendered().1));
        if !fits {
            if w.mount.covers() {
                out.push_str("refuse\ta path it must cover cannot be handed to the launcher\t-\n");
            }
            continue;
        }
        out.push_str(&format!("{op}\t{from}\t{to}"));
        for check in &w.when {
            let (kind, path) = check.rendered();
            out.push_str(&format!("\t{kind}:{path}"));
        }
        out.push('\n');
    }
    out
}

/// **The walls as [`render_walls`] wrote them, read back** (SKEIN-1518, slice 9 step 4): what
/// `skein box-start --bwrap` applies, from `SKEIN_BOX_WALLS`. Fields are split at tabs, and an
/// empty one is not a field, as the launcher's `read -a` split them; a blank line is not a wall.
///
/// A line that is not a wall stops the start, in a sentence naming it: `refuse` (a cover skein
/// could not write as a line), fewer than three fields, a check or a mount skein does not know. A
/// cover left out is a path left uncovered.
pub fn read_walls(box_name: &str, text: &str) -> Result<Vec<Wall>, String> {
    let mut walls = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').filter(|f| !f.is_empty()).collect();
        if fields.is_empty() {
            continue;
        }
        if fields.len() < 3 || fields[0] == "refuse" {
            return Err(format!(
                "skein: {box_name}'s walls could not be applied ({}), so it does not start",
                fields.join(" ")
            ));
        }
        let mut when = Vec::new();
        for field in &fields[3..] {
            let check = match field.split_once(':') {
                Some((kind, p)) if !p.is_empty() => match kind {
                    "dir" => Some(Check::Dir(p.into())),
                    "own" => Some(Check::RealDir(p.into())),
                    "file" => Some(Check::RealFile(p.into())),
                    "socket" => Some(Check::Socket(p.into())),
                    "mkdir" => Some(Check::Ensured(p.into())),
                    "made" => Some(Check::Made(p.into())),
                    _ => None,
                },
                _ => None,
            };
            when.push(check.ok_or_else(|| {
                format!(
                    "skein: {box_name}'s walls ask a check skein does not know ({field}), so it \
                     does not start"
                )
            })?);
        }
        let (from, to) = (fields[1].to_string(), fields[2].to_string());
        let mount = match fields[0] {
            "tmpfs" => Mount::Tmpfs(from),
            "remount-ro" => Mount::RemountRo(from),
            "empty" => Mount::EmptyFile(from),
            "bind" => Mount::Bind { from, to },
            "ro-bind" => Mount::RoBind { from, to },
            op => {
                return Err(format!(
                    "skein: {box_name}'s walls name a mount skein does not know ({op}), so it \
                     does not start"
                ))
            }
        };
        walls.push(Wall { mount, when });
    }
    Ok(walls)
}

/// What is at `path`, links followed, or `None` when nothing is: looked for again once before that
/// is believed, as [`crate::util::read_settled`] does and for its reason.
fn there(path: &str) -> Result<Option<std::fs::Metadata>, String> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let mut seen = std::fs::metadata(path);
    if matches!(&seen, Err(e) if e.kind() == NotFound) {
        std::thread::sleep(crate::util::SETTLE);
        seen = std::fs::metadata(path);
    }
    match seen {
        Ok(m) => Ok(Some(m)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(None),
        Err(e) => Err(format!("{path} could not be looked at: {e}")),
    }
}

/// What holds in this sandbox for one check, asked as the launcher's walls block asked it, with the
/// two that make a directory making it first (SKEIN-1518, slice 9 step 3).
///
/// `Ok(false)` is that nothing is there, which is an ordinary answer: a sandbox with no rootless
/// Docker has no `/run/user/<uid>`, one with no secrets no `/run/secrets`, the fleet image no
/// `/etc/sandbox-persistent.sh`, and a store can be gone from under its mount. So is something that
/// is not a socket where a socket is asked for. `Err` says why it cannot be told, why a directory to
/// be made was not, or that what is there is not what the wall can be mounted on.
fn holds(check: &Check) -> Result<bool, String> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let is = |p: &str, right: fn(&std::fs::Metadata) -> bool, kind: &str| match there(p)? {
        None => Ok(false),
        Some(m) if right(&m) => Ok(true),
        Some(_) => Err(format!("{p} is not {kind}")),
    };
    let not_link = |p: &str| match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => Err(format!("{p} is a link")),
        Ok(_) => Ok(true),
        Err(e) => Err(format!("{p} could not be looked at: {e}")),
    };
    let dir = |p: &str| is(p, |m| m.is_dir(), "a directory");
    let made = |p: &str| {
        let made = std::fs::create_dir_all(p);
        match (dir(p)?, made) {
            (true, _) => Ok(true),
            (false, Err(e)) => Err(format!("{p} could not be made: {e}")),
            (false, Ok(())) => Err(format!("{p} was made and is not there")),
        }
    };
    match check {
        Check::Dir(p) => dir(p),
        Check::RealDir(p) => Ok(dir(p)? && not_link(p)?),
        Check::RealFile(p) => Ok(is(p, |m| m.is_file(), "a regular file")? && not_link(p)?),
        Check::Socket(p) => Ok(there(p)?.is_some_and(|m| m.file_type().is_socket())),
        Check::Ensured(p) => made(p),
        Check::Made(p) => {
            let is_there = made(p);
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700));
            is_there
        }
    }
}

/// Whether `mount`, coming after `before`, takes something away from the box: a cover
/// ([`Mount::covers`]), or a read-only bind of a path over itself where the box already has it, as
/// the cgroup tree and a master copy's `config` are bound. The same bind over a tmpfs gives the box
/// what the tmpfs hid.
fn hides(mount: &Mount, before: &[Mount]) -> bool {
    let already_there = |at: &str| {
        before
            .iter()
            .rev()
            .find(|m| m.at() == at || inside(at, m.at()))
            .is_none_or(|m| !matches!(m, Mount::Tmpfs(_)))
    };
    mount.covers() || matches!(mount, Mount::RoBind { from, to } if from == to && already_there(to))
}

/// **The walls applied: the mounts bwrap is given, in the order it must apply them** (SKEIN-1518,
/// slice 9 step 3). Each wall whose checks all hold in this sandbox, in the order [`cover`] decided
/// them. A wall that gives the box something and whose checks fail is left out, which narrows the
/// box. **One that hides something ([`hides`]) is left out only when nothing is there to hide**: when
/// a check cannot be answered, or what is there cannot be covered, the box does not start, in a
/// sentence naming the wall and why.
///
/// Every check of a wall is asked, even after one has failed, as the launcher's loop asked them:
/// a check can make a directory, and that is made whether or not the wall is applied.
///
/// What a start runs (step 4): `skein box-start --bwrap` reads the walls skein handed over
/// ([`read_walls`]) and applies them here (`fleet::binds::wall_binds`).
pub fn apply(box_name: &str, walls: &[Wall]) -> Result<Vec<Mount>, String> {
    let mut mounts = Vec::new();
    for w in walls {
        let held: Vec<Result<bool, String>> = w.when.iter().map(holds).collect();
        if held.iter().all(|h| *h == Ok(true)) {
            mounts.push(w.mount.clone());
        } else if let Some(why) = held.iter().find_map(|h| h.as_ref().err()) {
            if hides(&w.mount, &mounts) {
                return Err(format!(
                    "skein: {box_name}'s wall over {} could not be applied ({why}), so it does not \
                     start",
                    w.mount.at()
                ));
            }
        }
    }
    Ok(mounts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The walls skein hands over are read back as it wrote them, and a line that is not a wall
    /// stops the start** (SKEIN-1518, slice 9 step 4).
    ///
    /// [`cover`] for a covered box and a visiting one, rendered and read back: every wall, in its
    /// order, with every check. Then the lines a start must refuse, each with the sentence it is
    /// refused in: `refuse`, a line too short to be a wall, a check and a mount skein does not
    /// know. A blank line and a tab doubled are not walls and not faults, as `read -a` took them.
    ///
    /// What makes it fail: a field read into the wrong place, a wall or a check dropped or
    /// reordered, or a line that cannot be applied let through rather than refused.
    #[test]
    fn the_walls_are_read_back_as_written_and_a_line_that_is_not_one_stops_the_start() {
        for visiting in [false, true] {
            let walls = cover(&CoverOf {
                name: "web-main",
                fleet_root: "/boxes",
                root: "/boxes/web-main",
                state: "/host/.skein/boxes/web-main",
                mounts: MOUNTS,
                store: STORE,
                master: MASTER,
                visiting,
                home: "/home/agent",
                runtime_dir: "/run/user/1000",
                shell_env_file: "/etc/sandbox-persistent.sh",
                ..Default::default()
            });
            assert!(walls.len() > 5, "{walls:?}");
            assert!(walls.iter().any(|w| !w.when.is_empty()));
            assert_eq!(
                read_walls("web-main", &render_walls(&walls)).as_ref(),
                Ok(&walls),
                "visiting {visiting}"
            );
        }
        assert_eq!(
            read_walls("web-main", "\ntmpfs\t/a\t\t/a\tdir:/a\n\n"),
            Ok(vec![wall(
                Mount::Tmpfs("/a".into()),
                vec![Check::Dir("/a".into())]
            )])
        );
        for (line, why) in [
            (
                "refuse\ta path it must cover cannot be handed to the launcher\t-",
                "skein: web-main's walls could not be applied (refuse a path it must cover cannot \
                 be handed to the launcher -), so it does not start",
            ),
            (
                "tmpfs\t/a",
                "skein: web-main's walls could not be applied (tmpfs /a), so it does not start",
            ),
            (
                "tmpfs\t/a\t/a\tpipe:/a",
                "skein: web-main's walls ask a check skein does not know (pipe:/a), so it does not \
                 start",
            ),
            (
                "tmpfs\t/a\t/a\tdir:",
                "skein: web-main's walls ask a check skein does not know (dir:), so it does not \
                 start",
            ),
            (
                "overlay\t/a\t/a",
                "skein: web-main's walls name a mount skein does not know (overlay), so it does \
                 not start",
            ),
        ] {
            let text = format!("tmpfs\t/b\t/b\n{line}\n");
            assert_eq!(read_walls("web-main", &text), Err(why.to_string()), "{line}");
        }
    }

    /// **Every check of a wall is asked, even after one has failed** (SKEIN-1518, slice 9 step 4),
    /// as the launcher's loop asked them: a wall whose source is missing still makes the
    /// directory its `made:` names, and is left out.
    ///
    /// What makes it fail: [`apply`] stopping at the first check that fails.
    #[test]
    fn every_check_of_a_wall_is_asked_even_after_one_has_failed() {
        let dir = crate::testutil::tempdir();
        let base: &std::path::Path = dir.as_ref();
        let at = |rel: &str| base.join(rel).to_string_lossy().into_owned();
        let walls = vec![
            wall(
                Mount::Tmpfs(at("gone")),
                vec![Check::Dir(at("gone")), Check::Made(at("made"))],
            ),
            wall(Mount::Tmpfs(at("made")), vec![Check::Dir(at("made"))]),
        ];
        assert_eq!(
            apply("web-main", &walls),
            Ok(vec![Mount::Tmpfs(at("made"))])
        );
    }

    /// **A wall that hides something is applied, or the box does not start and says which wall and
    /// why; one with nothing to hide, and one that gives the box something, is left out.**
    ///
    /// The path that cannot be looked at is a link to itself, which the kernel refuses to follow for
    /// any uid; the directory that cannot be made is under a file.
    ///
    /// What would make it fail: [`apply`] leaving out a cover whose check it could not ask, or that
    /// is over something of another kind; a read-only bind over what the box already has taken for a
    /// gift; or a start refused for a path that is not there or for a bind that gives something.
    #[test]
    fn a_wall_that_hides_is_applied_or_the_box_does_not_start() {
        let dir = crate::testutil::tempdir();
        let base: &std::path::Path = dir.as_ref();
        let at = |rel: &str| base.join(rel).to_string_lossy().into_owned();
        std::fs::write(at("file"), "").unwrap();
        std::fs::create_dir(at("dir")).unwrap();
        std::os::unix::fs::symlink(at("loop"), at("loop")).unwrap();
        std::os::unix::fs::symlink(at("file"), at("link")).unwrap();
        let ro = |p: &str| Mount::RoBind {
            from: at(p),
            to: at(p),
        };
        let refused = |walls: &[Wall], over: &str, why: &str| {
            let said = apply("web-main", walls).expect_err(over);
            let start = format!(
                "skein: web-main's wall over {} could not be applied ({}",
                at(over),
                at(why)
            );
            assert!(
                said.starts_with(&start) && said.ends_with("), so it does not start"),
                "{said}"
            );
        };
        for (mount, check, why) in [
            (Mount::Tmpfs(at("loop")), Check::Dir(at("loop")), "loop"),
            (Mount::RemountRo(at("loop")), Check::Dir(at("loop")), "loop"),
            (
                Mount::EmptyFile(at("loop")),
                Check::Socket(at("loop")),
                "loop",
            ),
            (ro("loop"), Check::Dir(at("loop")), "loop"),
            (Mount::Tmpfs(at("file")), Check::Dir(at("file")), "file"),
            (
                Mount::EmptyFile(at("link")),
                Check::RealFile(at("link")),
                "link",
            ),
            (
                Mount::Tmpfs(at("file/x")),
                Check::Made(at("file/x")),
                "file/x",
            ),
        ] {
            let over = mount.at()[at("").len()..].to_string();
            refused(&[wall(mount, vec![check])], &over, why);
        }

        // Nothing there to hide, and nothing given.
        let none = |walls: &[Wall]| assert_eq!(apply("web-main", walls), Ok(vec![]), "{walls:?}");
        none(&[wall(Mount::Tmpfs(at("gone")), vec![Check::Dir(at("gone"))])]);
        none(&[wall(
            Mount::Tmpfs(at("file/x")),
            vec![Check::Dir(at("file/x"))],
        )]);
        none(&[wall(
            Mount::EmptyFile(at("file")),
            vec![Check::Socket(at("file"))],
        )]);
        none(&[wall(
            Mount::Bind {
                from: at("loop"),
                to: at("loop"),
            },
            vec![Check::RealDir(at("loop"))],
        )]);
        // A read-only bind back over a cover gives the box what the cover hid.
        let covered = [
            wall(Mount::Tmpfs(at("dir")), vec![Check::Dir(at("dir"))]),
            wall(ro("dir/x"), vec![Check::Dir(at("loop"))]),
        ];
        assert_eq!(
            apply("web-main", &covered),
            Ok(vec![Mount::Tmpfs(at("dir"))])
        );
    }

    /// **The walls' two test seams default to the paths production has** (SKEIN-572,
    /// SKEIN-1491): `$SKEIN_RUNTIME_DIR` to `/run/user/<uid>`, the runtime directory the `/run`
    /// cover hides, and `$SKEIN_SHELL_ENV_FILE` to `/etc/sandbox-persistent.sh`, the file a box may
    /// neither write nor run. Each exists so `tests/isolation_bwrap/network.rs` and
    /// `tests/fleet_launch/shellenv.rs` can plant files of their own and ask a real namespace about
    /// them, and every one of those tests runs through the seam. So the seam is honest only while,
    /// unset, it is the path production has: nothing in production sets either.
    ///
    /// What would make it fail: a fallback changed in [`runtime_dir`] or [`shell_env_file`].
    #[test]
    fn the_walls_test_seams_default_to_the_paths_production_has() {
        let _g = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        env.unset("SKEIN_RUNTIME_DIR").unset("SKEIN_SHELL_ENV_FILE");
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        for (seam, got, production) in [
            (
                "SKEIN_RUNTIME_DIR",
                runtime_dir(),
                format!("/run/user/{uid}"),
            ),
            (
                "SKEIN_SHELL_ENV_FILE",
                shell_env_file(),
                "/etc/sandbox-persistent.sh".to_string(),
            ),
        ] {
            assert_eq!(
                got, production,
                "with `{seam}` unset, the walls name a path production does not have, so the cover \
                 and every test of it are aimed somewhere production never looks"
            );
        }
    }

    fn covered<'a>(mounts: &'a str, store: &'a str, master: &'a str) -> CoverOf<'a> {
        CoverOf {
            name: "web-main",
            fleet_root: "/boxes",
            root: "/boxes/web-main",
            state: "/host/.skein/boxes/web-main",
            mounts,
            store,
            master,
            ..Default::default()
        }
    }

    const MOUNTS: &str = "/host/.skein\n/host/code\n/host/.skein/repos\n";
    const STORE: &str = "/host/.skein/repos/web/store/data";
    const MASTER: &str = "/host/.skein/repos/web/master";

    /// **Nothing under the fleet's `.skein` is bound writable but this box's own drop-boxes and
    /// outbox** (SKEIN-516 Rule 1, SKEIN-1517). `.skein` holds the launcher, the credential
    /// helper, the grants and the decisions, and every box can read it; what a box may write there
    /// is exactly the ability to ask, under its own name, and the outbox of no other box.
    ///
    /// What would make it fail: `.skein` bound read-write rather than read-only, a drop-box queue
    /// bound whole rather than this box's directory in it, or another box's outbox or reports
    /// bound back. A box's reports (SKEIN-1896) are what it says of itself, so they are its own too.
    #[test]
    fn nothing_under_the_fleets_skein_is_writable_but_this_boxs_own_asks() {
        for mounts in [MOUNTS, ""] {
            let walls = cover(&covered(mounts, STORE, MASTER));
            assert!(
                walls.iter().any(|w| w.mount
                    == Mount::RoBind {
                        from: "/boxes/.skein".into(),
                        to: "/boxes/.skein".into()
                    }),
                "the fleet's .skein is not bound back read-only: {walls:?}"
            );
            let writable: Vec<&str> = walls
                .iter()
                .filter_map(|w| match &w.mount {
                    Mount::Bind { to, .. }
                        if to == "/boxes/.skein" || inside(to, "/boxes/.skein") =>
                    {
                        Some(to.as_str())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                writable,
                [
                    "/boxes/.skein/jobs/requests/web-main",
                    "/boxes/.skein/ports/requests/web-main",
                    "/boxes/.skein/claims/requests/web-main",
                    "/boxes/.skein/outbox/web-main",
                    "/boxes/.skein/reports/web-main",
                ],
                "a box may write under .skein only where it asks or reports, under its own name"
            );
        }
    }

    /// **No cover comes after a bind of something beneath it.** bwrap applies its arguments in
    /// turn, so a tmpfs over a directory after a bind inside it throws the bind away: the box comes
    /// up without its root, its state or its store (SKEIN-219).
    ///
    /// What would make it fail: the ancestor mounts covered with the others, after the binds, or
    /// the store bound back before every mount is covered.
    #[test]
    fn every_cover_comes_before_what_is_bound_back_beneath_it() {
        let walls = cover(&covered(MOUNTS, STORE, MASTER));
        for (i, later) in walls.iter().enumerate() {
            let Mount::Tmpfs(over) = &later.mount else {
                continue;
            };
            for earlier in &walls[..i] {
                if let Mount::Bind { to, .. } | Mount::RoBind { to, .. } = &earlier.mount {
                    assert!(
                        !(to == over || inside(to, over)),
                        "{over} is covered after {to} is bound back beneath it: {walls:?}"
                    );
                }
            }
        }
        // The store and the master copy are bound back, under the mounts that cover them.
        let at: Vec<&str> = walls.iter().map(|w| w.mount.at()).collect();
        for want in [STORE, MASTER, "/host/.skein/repos/web/store/shared-home"] {
            assert!(at.contains(&want), "{want} is not bound back: {at:?}");
        }
    }

    /// The workshop box is covered by nothing but the two `private/` directories; a box with no
    /// manifest gets every wall but the ones written over the manifest, and nothing of its store.
    #[test]
    fn the_workshop_box_is_covered_only_at_private_and_an_unmatched_box_keeps_the_covers_skein_chose(
    ) {
        let workshop = CoverOf {
            privileged: true,
            ..covered(MOUNTS, STORE, MASTER)
        };
        let walls = cover(&workshop);
        let covering: Vec<&str> = walls
            .iter()
            .filter(|w| w.mount.covers())
            .map(|w| w.mount.at())
            .collect();
        let home = dirname(&dirname(workshop.state));
        assert_eq!(
            covering,
            [
                format!("{}/.skein/private", workshop.fleet_root),
                format!("{home}/private")
            ],
            "{walls:?}"
        );
        let unmatched = cover(&covered("", "", ""));
        assert!(unmatched
            .iter()
            .any(|w| w.mount == Mount::Tmpfs("/boxes".into())));
        assert!(unmatched
            .iter()
            .all(|w| !w.mount.at().starts_with("/host/.skein/repos")));
    }

    /// **`private/` is covered however skein's home is written, and a cover at a path that climbs or
    /// is not whole stops the start.**
    ///
    /// What would make it fail: the cover left out for a home with an empty step or a `.` in it.
    #[test]
    fn private_is_covered_however_the_home_is_written() {
        let walls = |state: &str| {
            cover(&CoverOf {
                privileged: true,
                state,
                ..covered(MOUNTS, STORE, MASTER)
            })
        };
        for home in [
            "/host/.skein",
            "/host//.skein",
            "/host/./.skein",
            "/host/.skein/",
        ] {
            let state = crate::state::boxes::of_box(std::path::Path::new(home), "web-one");
            let walls = walls(&state.to_string_lossy());
            let private = Mount::Tmpfs("/host/.skein/private".into());
            assert!(
                walls.iter().any(|w| w.mount == private),
                "{home}: {walls:?}"
            );
            assert!(!render_walls(&walls).contains("refuse"), "{home}");
        }
        for state in ["/host/../x/boxes/web-one", "host/.skein/boxes/web-one"] {
            assert!(render_walls(&walls(state)).contains("refuse"), "{state}");
        }
    }

    /// **The covers past the fleet's own paths (slice 8b): `/run`, the shell-environment file, the
    /// peer network both halves or neither, and a visiting box's Docker.**
    ///
    /// What would make it fail: the `/run` or shell-environment cover given to the workshop box or
    /// dropped from an ordinary one; the peer network taken from the workshop box (it is on the
    /// network like every box) or given to a visiting one; one half of it bound without the other
    /// being made; a visiting box's Docker socket left open.
    #[test]
    fn every_box_but_the_workshop_box_loses_run_and_the_shell_file_and_only_a_visitor_loses_peers()
    {
        let of = |privileged: bool, visiting: bool| CoverOf {
            privileged,
            visiting,
            home: "/home-of-sandbox",
            runtime_dir: "/run/user/1000",
            shell_env_file: "/etc/sandbox-persistent.sh",
            ..covered(MOUNTS, STORE, MASTER)
        };
        let has = |walls: &[Wall], m: &Mount| walls.iter().any(|w| &w.mount == m);
        let run = Mount::Tmpfs("/run/user/1000".into());
        let secrets = Mount::Tmpfs("/run/secrets".into());
        let shell = Mount::EmptyFile("/etc/sandbox-persistent.sh".into());
        let docker = Mount::EmptyFile("/run/docker.sock".into());
        let socks = "/run/user/1000/cc-socks".to_string();
        let sessions = "/home-of-sandbox/.claude/sessions".to_string();
        let peer = |at: &str| Mount::Bind {
            from: at.into(),
            to: at.into(),
        };

        let ordinary = cover(&of(false, false));
        for m in [&run, &secrets, &shell, &peer(&socks), &peer(&sessions)] {
            assert!(
                has(&ordinary, m),
                "an ordinary box lacks {m:?}: {ordinary:?}"
            );
        }
        assert!(!has(&ordinary, &docker), "{ordinary:?}");
        for w in &ordinary {
            if let Some(rel) = w.mount.at().strip_prefix("/home-of-sandbox/") {
                assert!(
                    crate::fleet::binds::covered_in_home()
                        .any(|c| std::path::Path::new(rel).starts_with(c)),
                    "{rel} is mounted in the home and not listed as covered"
                );
            }
        }
        // Both halves wait on both being made, and the socket directory is bound after `/run` is
        // covered, or the tmpfs would throw it away.
        for w in ordinary
            .iter()
            .filter(|w| w.mount == peer(&socks) || w.mount == peer(&sessions))
        {
            assert_eq!(
                w.when,
                [
                    Check::Ensured(sessions.clone()),
                    Check::Ensured(socks.clone())
                ]
            );
        }
        let at = |m: &Mount| ordinary.iter().position(|w| &w.mount == m).unwrap();
        assert!(at(&run) < at(&peer(&socks)));
        // A rootless daemon's socket, the one thing in the runtime directory every box shares, bound
        // back after the cover and only where it is a socket (SKEIN-2016). Without it a box's docker
        // finds nothing behind /run/docker.sock; bound before the cover, the tmpfs throws it away.
        let rootless = "/run/user/1000/docker.sock".to_string();
        assert!(at(&run) < at(&peer(&rootless)), "{ordinary:?}");
        assert!(ordinary
            .iter()
            .any(|w| w.mount == peer(&rootless) && w.when == [Check::Socket(rootless.clone())]));

        let workshop = cover(&of(true, false));
        for m in [&run, &secrets, &shell] {
            assert!(!has(&workshop, m), "the workshop box got {m:?}");
        }
        assert!(has(&workshop, &peer(&socks)) && has(&workshop, &peer(&sessions)));

        // The cgroup tree, read-only for every box but the workshop one, visiting boxes included
        // (SKEIN-2026).
        let cgroups = Mount::RoBind {
            from: CGROUP_MOUNT.into(),
            to: CGROUP_MOUNT.into(),
        };
        assert!(has(&ordinary, &cgroups), "{ordinary:?}");
        assert!(
            !has(&workshop, &cgroups),
            "the workshop box got {cgroups:?}"
        );

        let visiting = cover(&of(false, true));
        assert!(has(&visiting, &cgroups), "{visiting:?}");
        assert!(has(&visiting, &docker), "{visiting:?}");
        assert!(!has(&visiting, &peer(&rootless)), "{visiting:?}");
        assert!(!has(&visiting, &peer(&socks)) && !has(&visiting, &peer(&sessions)));
        assert!(visiting
            .iter()
            .any(|w| w.when == [Check::Socket("/run/docker.sock".into())]));
    }

    /// The shapes the launcher's `case` patterns allowed, and nothing else.
    #[test]
    fn a_store_and_a_master_copy_are_bound_back_only_in_the_shape_skein_makes() {
        assert_eq!(
            managed_shared_home("/h/.skein/repos/web/store/data").as_deref(),
            Some("/h/.skein/repos/web/store/shared-home")
        );
        for not in [
            "/h/.skein/repos/web/store/.claude",
            "/repos/web/store/data",
            "/h/.skein/repos/a/b/store/data",
            "/h/.skein/repos/web/../web/store/data",
            "/h//repos/web/store/data",
            "/h/.skein/stores/web/store/data",
            "h/repos/web/store/data",
        ] {
            assert_eq!(managed_shared_home(not), None, "{not}");
        }
        assert!(master_shaped("/h/.skein/repos/web/master"));
        for not in [
            "/repos/web/master",
            "/h/repos/master",
            "/h/repos/./w/master",
            "",
        ] {
            assert!(!master_shaped(not), "{not}");
        }
    }

    /// A path the lines cannot carry stops the start when it is a cover, and is only left out when
    /// it gives the box something.
    #[test]
    fn a_cover_that_cannot_be_rendered_refuses_and_a_bind_back_is_left_out() {
        let lines = render_walls(&[
            wall(Mount::Tmpfs("/a\tb".into()), vec![]),
            wall(
                Mount::Bind {
                    from: "/c\nd".into(),
                    to: "/c\nd".into(),
                },
                vec![],
            ),
            wall(
                Mount::Bind {
                    from: "/e".into(),
                    to: "/e".into(),
                },
                vec![Check::RealDir("/e".into())],
            ),
        ]);
        assert_eq!(
            lines,
            "refuse\ta path it must cover cannot be handed to the launcher\t-\nbind\t/e\t/e\town:/e\n"
        );
    }
}
