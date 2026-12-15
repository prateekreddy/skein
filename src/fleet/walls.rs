//! **The walls of a box, as a value** (SKEIN-1518, slice 8): the mount cover a box gets, decided in
//! Rust as a typed, ordered list of bind operations ([`Wall`]), and rendered for the launcher,
//! which applies them to bwrap in this order.
//!
//! Each wall's reasons moved with it, and are beside it in [`cover`]; they were the comments of the
//! launcher's isolation block. What moved is the deciding. Which mounts are an ancestor of the
//! box's own directories, which a later tmpfs would throw away, the shape a managed store and a
//! master copy must have, and the order the covers and the bind-backs go in were shell over
//! `SKEIN_FLEET_MOUNTS`; they are [`cover`] now, and the launcher is handed the result.
//!
//! **What stays the launcher's is what only the sandbox can answer at the start.** skein builds the
//! spec where it runs and execs the start into the sandbox, so whether a source is there, is a
//! directory and is not a link is asked by the launcher, just before bwrap, as each wall's
//! [`Check`]s. A wall whose checks fail is left out, as the shell's `[ -d ] &&` left it out. The
//! one act in the list is [`Check::Made`], the `private/` directory the launcher makes before
//! covering it, because bwrap needs a source that exists.
//!
//! **Rendered as lines the launcher reads, not as bwrap's words**, because of the checks: an
//! argument list would bind a source the launcher could no longer refuse. One wall per line, its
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
}

impl Mount {
    /// Where in the box this mount lands.
    pub fn at(&self) -> &str {
        match self {
            Mount::Tmpfs(at) | Mount::RemountRo(at) => at,
            Mount::RoBind { to, .. } | Mount::Bind { to, .. } => to,
        }
    }

    /// Whether this takes something away from the box rather than giving it something. Leaving a
    /// cover out widens what a box reaches, so a cover that cannot be rendered stops the start.
    pub fn covers(&self) -> bool {
        matches!(self, Mount::Tmpfs(_) | Mount::RemountRo(_))
    }

    /// The bwrap words this mount is.
    pub fn args(&self) -> Vec<&str> {
        match self {
            Mount::Tmpfs(at) => vec!["--tmpfs", at],
            Mount::RemountRo(at) => vec!["--remount-ro", at],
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
}

impl Check {
    fn rendered(&self) -> (&'static str, &str) {
        match self {
            Check::Dir(p) => ("dir", p),
            Check::RealDir(p) => ("own", p),
            Check::RealFile(p) => ("file", p),
            Check::Made(p) => ("made", p),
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

/// Everything [`cover`] decides from: the inputs the launcher's walls block read, by the names it
/// read them under.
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
    /// The workshop box, which gets no cover at all.
    pub privileged: bool,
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
/// `<x>/repos/<id>/store/shared-home` for a store at `<x>/repos/<id>/store/data` (or `.claude`,
/// from before SKEIN-1330). `None` for a store of any other shape, which keeps them inside itself.
pub fn managed_shared_home(store: &str) -> Option<String> {
    if !plain(store) {
        return None;
    }
    let dir = store
        .strip_suffix("/data")
        .or_else(|| store.strip_suffix("/.claude"))?;
    let repo = dir.strip_suffix("/store")?;
    let (parent, id) = repo.rsplit_once('/')?;
    let (above, repos) = parent.rsplit_once('/')?;
    (repos == "repos" && !above.is_empty() && !id.is_empty()).then(|| format!("{dir}/shared-home"))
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
/// None for the workshop box, which is given the sandbox as it is.
pub fn cover(of: &CoverOf) -> Vec<Wall> {
    if of.privileged {
        return Vec::new();
    }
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
    // skein-server runs inside is mounted at exactly such an ancestor (delivery §3 4c: the volume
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
    // request drop-boxes below are: bwrap needs a source that exists, and it cannot make one under the read-only mount it
    // just applied. Ordering, as everywhere in this block — the later, narrower mount is the one
    // that wins.
    let private = format!("{skein}/private");
    walls.push(wall(
        Mount::Tmpfs(private.clone()),
        vec![Check::Made(private)],
    ));

    // --- the three drop-boxes a box may WRITE into, inside the read-only `.skein` ----------------
    //
    // Read-only `.skein` is right for everything in it except the one thing a box is supposed to
    // put there: a request for its owner to approve. `--request-package` (which the sudo shim calls
    // on every `sudo apt-get install`) and `--request-write` (which the git shim calls on a refused
    // push, and which the handoff brief tells the agent to run by hand) both begin with `mkdir -p
    // .../requests` — under a read-only mount. Both therefore failed, always, and said so politely:
    // "skein could not file the request from here". Measured on a fleet of eleven boxes running for
    // weeks: neither request directory existed, because the only thing that creates them is the
    // half that cannot write.
    //
    // So the *directories* are bound read-write and nothing else is. They are created by the
    // launcher's drop-box loop, before it applies these walls, because that runs outside the
    // namespace where `.skein` is still writable — and because bwrap needs a source that exists. Applied after the
    // `--ro-bind` above, since bwrap takes its arguments in order and the later, narrower mount is
    // the one that wins.
    //
    // **`requests/<box>/`, not `requests/`, and the difference is who a request is from.**
    // Unmasking the queue as one shared directory is the second of the three steps architecture
    // §8.4 puts in order — "bind the artifact, make the request path per box, *then* unmask" — and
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

    // --- the outbox: every box's hidden, this box's own bound back writable (SKEIN-1517) ---------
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
    let outbox_root = format!("{skein}/outbox");
    let outbox = format!("{outbox_root}/{}", of.name);
    let there = Check::Dir(outbox_root.clone());
    walls.push(wall(Mount::Tmpfs(outbox_root.clone()), vec![there.clone()]));
    walls.push(wall(
        Mount::Bind {
            from: outbox.clone(),
            to: outbox.clone(),
        },
        vec![there.clone(), Check::RealDir(outbox)],
    ));
    walls.push(wall(Mount::RemountRo(outbox_root), vec![there]));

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
    // READ-ONLY, and the box loses nothing by it. Architecture §5 divides a box's durable state by
    // who writes it, and this directory holds two kinds:
    //
    //   * **recorded** — `claude-projects/`, the box's own conversation. Bound read-WRITE by the
    //     launcher before these walls, at `$HOME/.claude/projects`, which is where the agent actually writes it. A
    //     separate mount of the same directory, so read-only here costs nothing there.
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
    // `skein_shared_home`: `store/data`, or `store/.claude` from before SKEIN-1330. A store of any
    // other shape keeps them inside itself and needs nothing more. Never a link.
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
            Mount::RoBind { from, to } => ("ro-bind", from, to),
            Mount::Bind { from, to } => ("bind", from, to),
        };
        let fits =
            renderable(from) && renderable(to) && w.when.iter().all(|c| renderable(c.rendered().1));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn covered<'a>(mounts: &'a str, store: &'a str, master: &'a str) -> CoverOf<'a> {
        CoverOf {
            name: "web-main",
            fleet_root: "/boxes",
            root: "/boxes/web-main",
            state: "/home/u/.skein/boxes/web-main",
            mounts,
            store,
            master,
            privileged: false,
        }
    }

    const MOUNTS: &str = "/home/u/.skein\n/home/u/code\n/home/u/.skein/repos\n";
    const STORE: &str = "/home/u/.skein/repos/web/store/data";
    const MASTER: &str = "/home/u/.skein/repos/web/master";

    /// **Nothing under the fleet's `.skein` is bound writable but this box's own drop-boxes and
    /// outbox** (SKEIN-516 Rule 1, SKEIN-1517). `.skein` holds the launcher, the credential
    /// helper, the grants and the decisions, and every box can read it; what a box may write there
    /// is exactly the ability to ask, under its own name, and the outbox of no other box.
    ///
    /// What would make it fail: `.skein` bound read-write rather than read-only, a drop-box queue
    /// bound whole rather than this box's directory in it, or another box's outbox bound back.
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
                ],
                "a box may write under .skein only where it asks, under its own name"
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
        for want in [STORE, MASTER, "/home/u/.skein/repos/web/store/shared-home"] {
            assert!(at.contains(&want), "{want} is not bound back: {at:?}");
        }
    }

    /// The workshop box gets no walls; a box with no manifest gets every wall but the ones written
    /// over the manifest, and nothing of its store.
    #[test]
    fn the_workshop_box_has_no_walls_and_an_unmatched_box_keeps_the_ones_skein_chose() {
        let workshop = CoverOf {
            privileged: true,
            ..covered(MOUNTS, STORE, MASTER)
        };
        assert!(cover(&workshop).is_empty());
        let unmatched = cover(&covered("", STORE, MASTER));
        assert!(unmatched
            .iter()
            .any(|w| w.mount == Mount::Tmpfs("/boxes".into())));
        assert!(unmatched
            .iter()
            .all(|w| !w.mount.at().starts_with("/home/u/.skein/repos")));
    }

    /// The shapes the launcher's `case` patterns allowed, and nothing else.
    #[test]
    fn a_store_and_a_master_copy_are_bound_back_only_in_the_shape_skein_makes() {
        assert_eq!(
            managed_shared_home("/h/.skein/repos/web/store/.claude").as_deref(),
            Some("/h/.skein/repos/web/store/shared-home")
        );
        for not in [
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
