//! A box's checkout: the clone, standing a review box at a commit, where a change starts,
//! repairing `origin`, and which branch is the base.

use super::*;
use crate::boxfile::Beneath;
use crate::boxgit;
use std::path::{Path, PathBuf};

/// The shell that prepares a box's checkout inside the fleet sandbox.
///
/// Clones from the **remote** at `base`, and stays there. A box is made on its repo's base branch and
/// is not tied to a branch (rebuild 0.3): `branch` is empty for every new box, and the agent checks
/// out whatever it works on. A non-empty `branch` is a caller that names one — `skein start --branch`,
/// or a restart of a box whose tree is gone, which is put back on the branch it was recorded on —
/// and only then is it created over the base with `checkout -B`. Boxes used to
/// be cloned from the host's own clone, which meant a new box inherited whatever was stale or
/// half-committed there; from the remote it starts from the same base the diff is taken against.
///
/// Refuses rather than reuses when the tree is already populated: a box root left behind by a
/// previous box of the same name would otherwise silently give the new one someone else's work.
///
/// **The checkout becomes `tree` only once it is whole** (SKEIN-2073): it is made in `tree.new`
/// beside it, and the rename is the last step. A start asks only whether `tree/.git` is there, which
/// git makes before it fetches anything, so a clone into `tree` itself that was killed part-way was
/// kept as the box's checkout. What an earlier try left in `tree.new` is removed first; nothing but
/// this writes there. A `tree` that already has a `.git` is never judged here or removed, because an
/// unfinished one cannot be told from one with work in it by what a start can cheaply ask: a start
/// keeps it, one a clone cut off before SKEIN-2073 included.
///
/// `upstream` repairs the case where cloning and pushing want different sources, which is now
/// **every** repo rather than only an adopted one. The clone comes from the repo's mirror
/// ([`clone_source`]), a path on the volume — and `git clone <path>` sets `origin` to that path, so
/// a box left unrepaired would push into skein's own mirror instead of the repository it came from.
///
/// That was already the shape of the bug when the clone source was the host's checkout: pushing
/// appeared to work until a box shared the checked-out branch, at which point git refused with
/// `receive.denyCurrentBranch` — a remote-side policy error for what is really a mis-pointed
/// remote. A bare mirror does not even refuse; it accepts the push, into a repository nobody pulls
/// from.
///
/// So: clone locally, which is fast and carries commits that have not reached the remote, then
/// point `origin` at where the repo actually lives ([`crate::repos::repo_origin_url`]). Empty only
/// for a repo with no upstream anywhere — an adopted checkout with no origin — where the mirror is
/// the only thing there is to push to.
///
/// The mirror is not kept as a second remote. Every box is covered from it (`fleet::walls`), so a
/// `local` naming it could never be fetched, and `git fetch --all` failed on it in every box
/// (SKEIN-2023).
pub fn clone_script(name: &Name, url: &str, base: &str, branch: &str, upstream: &str) -> String {
    let root = box_root(name);
    let tree = format!("{root}/tree");
    let tree_q = sh_quote(&tree);
    let new_q = sh_quote(&format!("{root}/tree.new"));
    let url_q = sh_quote(url);
    // An empty base is not a missing value to substitute a guess for — it is skein saying it could
    // not learn the remote's default, and a plain `git clone` asks the remote for it directly.
    //
    // When there IS a base, the clone falls back to the same plain form rather than failing. A base
    // that the remote does not have has always been possible — a configured base a given repo does
    // not use, a cached `origin/HEAD` gone stale after a rename — and the cost was severe out of all
    // proportion: a migration that stops the old sandbox, then cannot start the new box, leaves the
    // box in neither place until someone woke the old sandbox by hand. A tree cloned from the wrong base
    // is a non-event by comparison, since the branch is checked out over it immediately.
    let clone = if base.is_empty() {
        format!("git clone --single-branch {url_q} {new_q}")
    } else {
        format!(
            "git clone --single-branch --branch {base_q} {url_q} {new_q} || \
             {{ echo 'skein: no {base} on the remote; cloning its default branch instead' >&2; \
                rm -rf {new_q}; git clone --single-branch {url_q} {new_q}; }}",
            base_q = sh_quote(base),
        )
    };
    // Best-effort, and deliberately not under `set -e`: a box whose remote could not be re-pointed
    // pushes to the mirror it cloned from, which is recoverable — the commits are on the volume and
    // can be pushed on from there. Failing the whole clone over it would turn a working box into
    // no box.
    let remotes = if upstream.is_empty() {
        String::new()
    } else {
        format!(
            "; git remote set-url origin {up_q} || \
             echo 'skein: could not point origin at {upstream}; this box pushes to the mirror' >&2",
            up_q = sh_quote(upstream),
        )
    };
    // `skein.base` records the branch the clone actually stands on — the configured base, or the
    // remote's default when that fallback ran — so `box-diff.sh`, inside the box, measures the
    // branch against what it was cut from rather than guessing `main` (SKEIN-1283).
    let checkout = if branch.is_empty() {
        String::new()
    } else {
        format!("; git checkout -B {}", sh_quote(branch))
    };
    format!(
        "set -e; \
         if [ -e {tree_q}/.git ]; then echo 'skein: {name} already has a checkout; destroy the box first' >&2; exit 1; fi; \
         if [ -L {tree_q} ] || [ -e {tree_q} ] && ! rmdir {tree_q} 2>/dev/null; then echo {not_ours} >&2; exit 1; fi; \
         mkdir -p {root_q}; \
         rm -rf {new_q}; \
         {clone}; \
         cd {new_q}; \
         git config remote.origin.fetch '+refs/heads/*:refs/remotes/origin/*'; \
         git config skein.base \"$(git symbolic-ref --short HEAD)\" || true\
         {checkout}{remotes}; \
         mv {new_q} {tree_q}",
        root_q = sh_quote(&root),
        // An empty directory is nobody's work, and a rename would land inside it.
        not_ours = sh_quote(&format!(
            "skein: {tree} is not empty and has no .git, so {name}'s checkout was not made: what is \
             there may be work. Move it somewhere else, then start {name} again"
        )),
    )
}

/// [`clone_script`], run with nothing in reach but the box's own directory to write and the mirror to
/// read. The clone is made outside the box, in a directory the box can write, and a start that keeps
/// a live session can come here with the box running. A `source` that is not a path, which is a
/// mirror that could not be made, needs the network and the fleet's credential, and runs as it is.
pub(super) fn confined_clone(name: &Name, source: &str, script: &str) -> String {
    if !source.starts_with('/') {
        return script.to_string();
    }
    let root = PathBuf::from(box_root(name));
    let holds = boxgit::Holds {
        read: &[Path::new(source)],
        write: &[&root],
    };
    format!(
        "mkdir -p {} && {}",
        sh_quote(&root.to_string_lossy()),
        boxgit::confined_script(script, &holds)
    )
}

/// Point an existing box's `origin` at the repo's remote, if it is still where it cloned from, and
/// remove the `local` remote an older skein added, if it still names the mirror.
///
/// The clone-time version of this ([`clone_script`]) only helps boxes cloned after it landed. This
/// is the same repair for the ones already on disk, and it runs on every start because there is no
/// other moment that would notice.
///
/// Each half is an equality test, and that is the whole safety argument: it changes only what skein
/// itself put there. An origin someone re-pointed by hand — at a fork, at a mirror — is left exactly
/// alone, and so is a `local` someone made for anything but the mirror. The URL is read as written
/// in the config (`git config`, not `git remote get-url`), so no `insteadOf` rewrite can make a
/// hand-made one read as skein's. The removal comes first, because almost every box on disk has
/// had its origin repaired already, and the origin half ends the script there (SKEIN-2023).
///
/// It runs outside the box on a checkout the box writes, and the box may be running, since a start
/// that keeps a live session comes here too. So git is not run in the checkout: its `config` is
/// read and put back through held directories, edited in between in a copy of skein's own
/// ([`crate::boxgit`]), and one that is a link, or behind one, is passed over. git's own lock is
/// held for it, so a `git config` in the box and this one do not lose each other's change. Answers
/// what it did, a sentence each.
pub fn repair_origin(name: &Name, source: &str, upstream: &str) -> Vec<String> {
    let mut did = Vec::new();
    let wrote = edit_checkout_config(
        name,
        |_| true,
        |config| {
            if config.get(&["--get", "remote.local.url"]) == source
                && config.set(&["--remove-section", "remote.local"])
            {
                // As `git remote remove` does: a branch that followed it follows nothing.
                let follows = config.get(&["--get-regexp", r"^branch\..*\.remote$", "^local$"]);
                for key in follows.lines().filter_map(|l| l.strip_suffix(" local")) {
                    config.set(&["--unset-all", key]);
                    let merge = key.strip_suffix("remote").unwrap_or(key);
                    config.set(&["--unset-all", &format!("{merge}merge")]);
                }
                did.push(format!(
                    "{name} had a remote, local, naming the mirror it cannot reach; removed it"
                ));
            }
            if config.get(&["--get", "remote.origin.url"]) == source
                && config.set(&["remote.origin.url", upstream])
            {
                did.push(format!(
                    "{name} pushed at what it cloned from; origin now points at {upstream}"
                ));
            }
            !did.is_empty()
        },
    );
    match wrote {
        Ok(true) => did,
        _ => Vec::new(),
    }
}

/// Edit box `name`'s checkout's git config with `how`, under git's own lock, when its text is one
/// `wanted` asks for: whether it was changed. See [`repair_origin`] for why git is not run there.
fn edit_checkout_config(
    name: &Name,
    wanted: impl Fn(&str) -> bool,
    how: impl FnOnce(&boxgit::Config) -> bool,
) -> Result<bool, String> {
    let root = PathBuf::from(box_root(name));
    let read = |text: &mut String| {
        boxgit::rewrite_config(&root, boxgit::CHECKOUT_CONFIG, false, |found| {
            *text = found.to_string();
            (String::new(), 0)
        })
    };
    let mut text = String::new();
    read(&mut text)?;
    if !wanted(&text) {
        return Ok(false);
    }
    let Ok((git_dir, lock)) = Beneath::root(&root)
        .and_then(|held| held.parent_of(&["tree", ".git", "config.lock"], false))
    else {
        return Ok(false);
    };
    git_dir
        .create_new(lock)
        .map_err(|e| format!("{name}'s git config is in use: {e}"))?;
    let mut how = Some(how);
    let wrote = boxgit::rewrite_config(&root, boxgit::CHECKOUT_CONFIG, true, |text| {
        let edited = how.take().and_then(|how| boxgit::edit_config(text, how));
        match edited {
            Some(new) => (new, 1),
            None => (text.to_string(), 0),
        }
    });
    let _ = git_dir.unlink(lock);
    wrote.map(|changed| changed > 0)
}

/// Point box `name`'s checkout at the names its repositories have now: each remote whose address
/// names a repository `present` gives another name for, given the remote's name and that repository.
/// The box may be running, so it is done as [`repair_origin`] does it. Other addresses are left as
/// they are, whoever set them.
pub fn follow_renames(
    name: &Name,
    present: impl Fn(&str, &str) -> Option<String>,
) -> Result<bool, String> {
    let moved = |remote: &str, url: &str| {
        let was = crate::gitgate::slug_from_url(url)?;
        crate::gitgate::readdressed(url, &was, &present(remote, &was)?)
    };
    // The text first, since nearly every checkout has nothing to change and each edit runs git.
    let names_one = |text: &str| {
        let mut remote = String::new();
        text.lines().map(str::trim).any(|line| {
            if let Some(section) = line.strip_prefix('[') {
                let named = section.strip_prefix("remote \"");
                remote = named
                    .and_then(|r| r.split_once('"'))
                    .map_or(String::new(), |(r, _)| r.to_string());
            }
            line.split_once('=')
                .is_some_and(|(_, url)| moved(&remote, url.trim().trim_matches('"')).is_some())
        })
    };
    edit_checkout_config(name, names_one, |config| {
        let urls = config.get(&["--get-regexp", r"^remote\..*\.(url|pushurl)$"]);
        let mut changed = false;
        for (key, url) in urls.lines().filter_map(|line| line.split_once(' ')) {
            let remote = key
                .strip_prefix("remote.")
                .and_then(|k| k.rsplit_once('.'))
                .map_or("", |(remote, _)| remote);
            if let Some(new) = moved(remote, url) {
                changed |= config.set(&["--replace-all", "--fixed-value", key, &new, url]);
            }
        }
        changed
    })
}

/// What a box clones from: **the repo's mirror on the volume**, whatever the repo was registered as.
///
/// One answer instead of two, and the two it replaces were each wrong in their own way. A URL repo
/// cloned from the network — a fresh clone per box, over the wire, needing the box to hold a
/// credential for a repository it is only reading. A repo adopted in place cloned from the host's
/// own working checkout, which meant the checkout had to be mounted into the sandbox for every box
/// of that repo, and a box's clone inherited whichever branch the host had checked out.
///
/// The mirror is local, is on the volume already mounted at [`fleet_workspace`], has every branch,
/// and has no working tree to inherit anything from.
///
/// The freshness question does not go away, it moves: what a new box starts from is now the
/// mirror's last fetch rather than the host checkout's last pull. [`crate::repos::fetch_mirror`] is
/// what advances it, and a start calls it before cloning so that a box created right now
/// starts from what the remote has right now.
pub(crate) fn clone_source(repo: &Repo) -> String {
    match crate::repos::ensure_mirror(repo) {
        Ok(mirror) => mirror.to_string_lossy().into_owned(),
        // Said out loud, and then the old answer: a fleet whose mirror cannot be made should still
        // be able to start a box, and this is the one place where the difference is invisible from
        // inside the box. For a URL repo the fallback is a slower clone over the network; for a
        // path-sourced legacy entry it is that checkout, reachable only if it is still mounted.
        Err(why) => {
            eprintln!(
                "skein: {} has no mirror ({why}), so its boxes clone from the remote instead — \
                 the next box start tries to make one again",
                repo.id
            );
            repo.source.clone()
        }
    }
}

/// The branch a box's own branch is cut from.
///
/// Asked of the SAME SOURCE the clone will use — the mirror ([`clone_source`]) — because an answer
/// from anywhere else can name a branch the clone will not find. `refs/remotes/origin/HEAD` in the
/// host checkout looks like the remote's answer and is not: it is a cache written when that clone
/// was made, and it goes stale when the default is renamed on the far side. A box migration failed
/// on exactly that — the cached ref said `main`, the remote had only `master`, and
/// `git clone --branch main` refused, leaving the box's old sandbox stopped with no fleet box to
/// replace it.
///
/// So: `ls-remote --symref HEAD` against the mirror, which answers from its own refs and cannot be
/// unreachable. That makes the freshness of the answer the freshness of the mirror, which is why
/// a start fetches it first; the local guesses remain the fallback for a repo with no mirror
/// at all, and `main` is never assumed.
pub fn base_branch(repo: &Repo) -> String {
    // No `-C`: this only ever ran `ls-remote` against a source named in full, and the working
    // directory was the adopted repo's checkout, which no longer exists. Two candidates came off
    // that checkout — `refs/remotes/origin/HEAD` and its current branch — and both were caches of
    // the remote that the `ls-remote` below asks directly and cannot get stale.
    let git = |args: &[&str]| -> Option<String> {
        let (out, _, code) = run_capture("git", args).ok()?;
        let out = out.trim().to_string();
        (code == 0 && !out.is_empty()).then_some(out)
    };

    // What this repo's base might be called. Only the configured one now — the user's own answer.
    let mut wanted: Vec<String> = Vec::new();
    let configured = repo.base_branch.trim().to_string();
    if !configured.is_empty() {
        wanted.push(configured);
    }

    // One round trip settles all of them: `HEAD` comes back as `ref: refs/heads/<default>` — the
    // remote's own name for its default, whatever it is — and each candidate comes back only if the
    // remote really has it. Naming the refs explicitly keeps the reply small on a repo with
    // thousands of branches.
    let source = clone_source(repo);
    let mut argv: Vec<String> = ["ls-remote", "--symref", &source, "HEAD"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    argv.extend(wanted.iter().map(|b| format!("refs/heads/{b}")));
    let listing = git(&argv.iter().map(String::as_str).collect::<Vec<_>>());

    if let Some(listing) = listing {
        // The first candidate the remote actually has wins — that is how a configured base of
        // `develop` is honoured on the repos that have one without breaking the repos that do not.
        if let Some(found) = wanted.iter().find(|b| {
            listing
                .lines()
                .any(|line| line.split_whitespace().nth(1) == Some(&format!("refs/heads/{b}")))
        }) {
            return found.clone();
        }
        // None of them exist there — so take the remote's own default, which always does.
        if let Some(default) = listing
            .lines()
            .find_map(|line| line.strip_prefix("ref:"))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|r| r.rsplit_once('/').map(|(_, b)| b.to_string()))
        {
            return default;
        }
    }

    // Offline, or a source that cannot be reached: fall back to the local guesses in the same order
    // and let the clone's own fallback cover a wrong one. Empty rather than `main` when there is
    // nothing to go on at all — a guess that names a branch fails the clone outright, while naming
    // none asks git for the remote's default and cannot be wrong.
    wanted.into_iter().next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boxfile::swap::link_at;
    use crate::testutil::*;

    /// A box pushes to the repo's remote. For an entry whose `source` is a path the clone came from
    /// that checkout — fast, and it carried commits the host had not pushed — but `git clone
    /// <path>` names that path `origin`, and a box whose origin is a directory on someone's laptop
    /// is a box that cannot open a PR. It also fails outright the moment the box works on the branch
    /// the host has checked out, which is the normal state of affairs for skein's own box.
    #[test]
    fn a_box_cloned_from_the_host_still_pushes_to_the_remote() {
        let _g = env_lock();
        let dir = tempdir();
        // A fixture fleet root: `util::fleet_root` refuses an unpinned test rather than answering
        // `/boxes`, which on any machine running skein is the live fleet (SKEIN-690). Nothing
        // asserted below carries the root, so a fixture is the whole of what this needs.
        std::env::set_var("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let script = clone_script(
            &crate::util::Name::new("web-main").unwrap(),
            "/Users/you/work/web",
            "main",
            "feat/auth",
            "git@github.com:o/r.git",
        );
        assert!(
            script.contains("git clone --single-branch --branch 'main' '/Users/you/work/web'"),
            "still cloned locally — the point is the push target, not the fetch: {script}"
        );
        assert!(
            script.contains("git remote set-url origin 'git@github.com:o/r.git'"),
            "origin must be the remote the repo actually pushes to: {script}"
        );
        let after_checkout = script.split("git checkout -B").nth(1).unwrap_or_default();
        assert!(
            after_checkout.contains("set-url"),
            "re-pointing before the branch exists would leave a box with no checkout: {script}"
        );

        // A URL source already clones from where it pushes; touching origin there could only break it.
        let direct = clone_script(
            &crate::util::Name::new("web-main").unwrap(),
            "git@github.com:o/r.git",
            "main",
            "feat/auth",
            "",
        );
        assert!(
            !direct.contains("remote set-url") && !direct.contains("remote add"),
            "nothing to repair when the source is the remote: {direct}"
        );

        // And the same repair for the boxes already on disk, which will never be re-cloned.
        let root = PathBuf::from(box_root(&Name::new("web-main").unwrap()));
        std::fs::create_dir_all(root.join("tree/.git")).unwrap();
        let config = root.join("tree/.git/config");
        for (was, now) in [
            ("/Users/you/work/web", "git@github.com:o/r.git"),
            // Only the URL skein put there; a hand-set origin is someone's deliberate choice.
            ("git@github.com:me/fork.git", "git@github.com:me/fork.git"),
        ] {
            std::fs::write(&config, format!("[remote \"origin\"]\n\turl = {was}\n")).unwrap();
            repair_origin(
                &Name::new("web-main").unwrap(),
                "/Users/you/work/web",
                "git@github.com:o/r.git",
            );
            assert_eq!(
                std::fs::read_to_string(&config).unwrap(),
                format!("[remote \"origin\"]\n\turl = {now}\n")
            );
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    // A box that already has a checkout is refused, not reused. Silently adopting the tree left by a
    // previous box of the same name would hand the new one someone else's uncommitted work.
    #[test]
    fn preparing_a_checkout_starts_from_the_remote_base_and_never_reuses_a_tree() {
        // **Pinned, because the root below is `fleet_root()`'s, not a constant.** Without this the
        // test asserts on whatever `$SKEIN_FLEET_ROOT` happens to be when it runs: it passed alone
        // and failed under the full suite, on a clean tree, because a neighbour that legitimately
        // sets the variable was still holding it (SKEIN-471). Pinned at a fixture rather than at
        // `/boxes`, which a test may not pin (SKEIN-676): what is asserted is where the root lands
        // in the script, and any root shows that.
        let _g = crate::testutil::env_lock();
        let fixture = crate::testutil::tempdir();
        let root = fixture.to_str().unwrap();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_FLEET_ROOT", root);
        let script = clone_script(
            &crate::util::Name::new("web-main").unwrap(),
            "git@github.com:o/r.git",
            "main",
            "feat/auth",
            "",
        );
        // The quoting closes before `/.git`, which the shell concatenates back into one word.
        assert!(script.contains(&format!("if [ -e '{root}/web-main/tree'/.git ]")));
        assert!(script.contains("exit 1"));
        assert!(
            script.contains("git clone --single-branch --branch 'main' 'git@github.com:o/r.git'"),
            "from the remote at the base branch, and only that branch — the same base the diff is \
             taken against"
        );
        assert!(
            script.contains("git checkout -B 'feat/auth'"),
            "a branch a caller names — a restart putting a lost tree back — is one argument, not a \
             path"
        );
        // A new box names no branch, and then nothing is checked out over the base (rebuild 0.3).
        let fresh = clone_script(
            &crate::util::Name::new("web-main").unwrap(),
            "git@github.com:o/r.git",
            "main",
            "",
            "",
        );
        assert!(
            !fresh.contains("git checkout"),
            "a box made with no branch must stay on the base it cloned: {fresh}"
        );
        // A base the remote does not have must not be fatal. It cost a real migration: the old
        // sandbox was already stopped, the clone refused `--branch main` on a repo whose default is
        // `master`, and the box existed in neither place until someone woke the old sandbox by hand.
        assert!(
            script.contains("|| {") && script.matches("git clone").count() == 2,
            "a wrong base must fall back to the remote's default, not strand the box: {script}"
        );
        // And when skein could not learn the base at all, it asks the remote instead of guessing.
        let blind = clone_script(
            &crate::util::Name::new("web-main").unwrap(),
            "git@github.com:o/r.git",
            "",
            "feat/auth",
            "",
        );
        assert!(
            blind.contains("git clone --single-branch 'git@github.com:o/r.git'")
                && !blind.contains("--branch '"),
            "no base means let git use the remote's default — still one branch, just not a named \
             one: {blind}"
        );
    }

    /// **Two boxes of one repo, made with no branch, both stand on the base — and a box with a
    /// branch named still gets it.** Run, not read: the script goes through `sh` against a real
    /// repository, because the property is where `HEAD` ends up and a string match on the script
    /// would pass over a checkout spelled any other way.
    ///
    /// What would make it fail: `clone_script` checking out a branch it was not given — an empty
    /// `git checkout -B ''` fails the script outright (`the clone script failed`), and a branch
    /// derived from the box name lands `HEAD` on `swift-otter` rather than `main`. Dropping the
    /// named-branch arm instead fails the last assertion.
    #[test]
    fn two_boxes_made_with_no_branch_both_stand_on_the_base() {
        let _g = env_lock();
        let dir = tempdir();
        // Restored from `Drop`, so a failing assertion below cannot leave the root set for the
        // next test (SKEIN-696).
        let mut env = env_pins();
        env.set("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(&dir));
        let run = |script: &str| {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .output()
                .expect("sh")
        };
        let git = "git -c user.email=t@example.com -c user.name=test -c init.defaultBranch=main";
        let remote = dir.join("remote.git");
        let seed = dir.join("seed");
        let made = run(&format!(
            "set -e; git init --bare -q -b main {r}; {git} init -q {s}; cd {s}; \
             echo hello > README.md; {git} add -A; {git} commit -qm seed; \
             {git} remote add origin {r}; {git} push -q origin main",
            r = remote.display(),
            s = seed.display(),
        ));
        if !made.status.success() {
            crate::testutil::skip("no usable git here");
            return;
        }
        let source = remote.to_string_lossy().into_owned();
        let head = |name: &str| {
            let tree = format!("{}/tree", box_root(&crate::util::Name::new(name).unwrap()));
            String::from_utf8_lossy(
                &run(&format!("git -C {tree} symbolic-ref --short HEAD")).stdout,
            )
            .trim()
            .to_string()
        };
        for (name, branch) in [
            ("web-swift-otter", ""),
            ("web-calm-heron", ""),
            ("web-named", "feat/x"),
        ] {
            let cloned = run(&clone_script(
                &crate::util::Name::new(name).unwrap(),
                &source,
                "main",
                branch,
                "",
            ));
            assert!(
                cloned.status.success(),
                "the clone script failed for {name}: {}",
                String::from_utf8_lossy(&cloned.stderr)
            );
        }
        assert_eq!(head("web-swift-otter"), "main");
        assert_eq!(head("web-calm-heron"), "main");
        assert_eq!(
            head("web-named"),
            "feat/x",
            "a named branch is still honoured"
        );
    }

    /// **A clone cut off part-way is not a checkout, and the next start makes a whole one**
    /// (SKEIN-2073). The first `git` makes the directory's `.git`, as git does before it fetches, and
    /// then kills the shell running the clone, as the clone's time limit does.
    ///
    /// What would make it fail: `clone_script` cloning into `tree` itself (the cut-off clone leaves
    /// `tree/.git`); it not removing what the first try left (the second clone is refused); the
    /// rename before the checkout is finished (the branch or `origin` is not set); files with no
    /// `.git` being removed or cloned into (the last).
    #[test]
    fn a_clone_cut_off_part_way_never_becomes_the_checkout() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(&dir));
        let run = |script: &str, path: &str| {
            std::process::Command::new("sh")
                .args(["-c", script])
                .env("PATH", path)
                .output()
                .expect("sh")
        };
        let path = std::env::var("PATH").unwrap();
        let remote = dir.join("remote.git");
        let made = run(
            &format!(
                "set -e; git init --bare -q -b main {r}; cd {r}; \
                 b=$(echo hello | git hash-object -w --stdin); \
                 t=$(printf '100644 blob %s\tREADME.md\n' $b | git mktree); \
                 c=$(git -c user.email=t@example.com -c user.name=t commit-tree $t -m seed); \
                 git update-ref refs/heads/main $c",
                r = remote.display()
            ),
            &path,
        );
        assert!(made.status.success(), "{made:?}");
        let name = Name::new("web-main").unwrap();
        let root = PathBuf::from(box_root(&name));
        let script = |branch: &str| {
            let remote = remote.to_string_lossy();
            clone_script(&name, &remote, "main", branch, "git@github.com:o/r.git")
        };

        let stub = dir.join("stub");
        std::fs::create_dir_all(&stub).unwrap();
        let git = stub.join("git");
        std::fs::write(
            &git,
            "#!/bin/sh\nfor into in \"$@\"; do :; done\nmkdir -p \"$into/.git\"\nkill -9 $PPID\n",
        )
        .unwrap();
        std::fs::set_permissions(&git, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let cut = run(&script("feat/x"), &format!("{}:{path}", stub.display()));
        assert!(!cut.status.success(), "the clone was not cut off: {cut:?}");
        assert!(
            root.join("tree.new/.git").exists() || root.join("tree/.git").exists(),
            "the clone was cut off before it made anything"
        );
        assert!(
            !root.join("tree").exists(),
            "a clone cut off part-way is the box's checkout"
        );

        let whole = run(&script("feat/x"), &path);
        assert!(whole.status.success(), "{whole:?}");
        let tree = root.join("tree");
        assert_eq!(
            std::fs::read_to_string(tree.join("README.md")).unwrap(),
            "hello\n"
        );
        let head = std::fs::read_to_string(tree.join(".git/HEAD")).unwrap();
        assert_eq!(head.trim(), "ref: refs/heads/feat/x");
        let config = std::fs::read_to_string(tree.join(".git/config")).unwrap();
        assert!(config.contains("url = git@github.com:o/r.git"), "{config}");
        assert!(!root.join("tree.new").exists());

        std::fs::remove_dir_all(tree.join(".git")).unwrap();
        let kept = run(&script(""), &path);
        assert!(
            !kept.status.success()
                && String::from_utf8_lossy(&kept.stderr).contains("is not empty and has no .git"),
            "{kept:?}"
        );
        assert!(
            tree.join("README.md").exists(),
            "files with no .git were removed"
        );
    }

    /// **No box keeps a `local` remote naming the mirror, and a `local` someone made stays**
    /// (SKEIN-2023). The mirror is under every box's cover, so such a remote can never be fetched,
    /// and `git fetch --all` failed on it. Run, not read: the scripts go through `sh` against real
    /// repositories, because the property is which remotes the checkout ends with.
    ///
    /// What would make it fail: `clone_script` adding `local` again (the new box's remotes); the
    /// removal put after origin's early exit, so a box whose origin was already repaired keeps it
    /// (the repaired box's); the equality test dropped, so a hand-made `local` goes too (the last).
    #[test]
    fn no_box_keeps_a_local_remote_naming_the_mirror_and_a_hand_made_one_stays() {
        let _g = env_lock();
        let dir = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(&dir));
        let run = |script: &str| {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(script)
                .output()
                .expect("sh")
        };
        let git = "git -c user.email=t@example.com -c user.name=test -c init.defaultBranch=main";
        let mirror = dir.join("mirror.git");
        let upstream = dir.join("upstream.git");
        let seed = dir.join("seed");
        let made = run(&format!(
            "set -e; git init --bare -q -b main {m}; git init --bare -q -b main {u}; \
             {git} init -q {s}; cd {s}; echo hello > README.md; {git} add -A; \
             {git} commit -qm seed; {git} push -q {m} main",
            m = mirror.display(),
            u = upstream.display(),
            s = seed.display(),
        ));
        if !made.status.success() {
            crate::testutil::skip("no usable git here");
            return;
        }
        let source = mirror.to_string_lossy().into_owned();
        let up = upstream.to_string_lossy().into_owned();
        let tree = |name: &str| format!("{}/tree", box_root(&Name::new(name).unwrap()));
        let in_tree = |name: &str, args: &str| {
            let out = run(&format!("cd {} && git {args}", sh_quote(&tree(name))));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let remotes = |name: &str| {
            in_tree(name, "remote")
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let clone = |name: &str| {
            let out = run(&clone_script(
                &Name::new(name).unwrap(),
                &source,
                "main",
                "",
                &up,
            ));
            assert!(
                out.status.success(),
                "the clone script failed for {name}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let repair = |name: &str| {
            repair_origin(&Name::new(name).unwrap(), &source, &up);
        };

        // A box made now.
        clone("web-new");
        assert_eq!(remotes("web-new"), ["origin"], "a new box has no `local`");
        assert_eq!(in_tree("web-new", "remote get-url origin"), up);

        // A box an older skein made: origin repaired long ago, `local` naming the mirror.
        clone("web-old");
        in_tree(
            "web-old",
            &format!("remote add local {}", sh_quote(&source)),
        );
        assert_eq!(
            remotes("web-old"),
            ["local", "origin"],
            "the old box, as it was left"
        );
        repair("web-old");
        assert_eq!(
            remotes("web-old"),
            ["origin"],
            "skein's own `local` is removed at start"
        );

        // One older still, whose origin was never repaired: both halves at one start.
        clone("web-older");
        in_tree(
            "web-older",
            &format!("remote set-url origin {}", sh_quote(&source)),
        );
        in_tree(
            "web-older",
            &format!("remote add local {}", sh_quote(&source)),
        );
        repair("web-older");
        assert_eq!(remotes("web-older"), ["origin"]);
        assert_eq!(in_tree("web-older", "remote get-url origin"), up);

        // A `local` someone made for something else is theirs.
        clone("web-theirs");
        let theirs = seed.to_string_lossy().into_owned();
        in_tree(
            "web-theirs",
            &format!("remote add local {}", sh_quote(&theirs)),
        );
        repair("web-theirs");
        assert_eq!(
            remotes("web-theirs"),
            ["local", "origin"],
            "a hand-made `local` stays"
        );
        assert_eq!(
            in_tree("web-theirs", "config --get remote.local.url"),
            theirs
        );
    }

    /// **The start's repair runs nothing a checkout names, and changes only that checkout**
    /// (SKEIN-2039): it runs outside the box, on a repository the box writes.
    ///
    /// **What would make it fail**: git run there with the checkout's hooks; a `config` or a `.git`
    /// that is a link written through; the config of the repository a `commondir` names, or a file
    /// the config includes, taken for the checkout's own.
    #[test]
    fn the_origin_repair_runs_no_hook_and_follows_no_link() {
        use std::fs;
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let sh = |script: &str| {
            let out = std::process::Command::new("bash")
                .args(["-c", script])
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(out.status.success(), "{script}: {out:?}");
        };
        let ran = dir.join("ran");
        let make = |at: &std::path::Path| {
            fs::create_dir_all(at).unwrap();
            sh(&format!(
                "cd {} && git init -q && \
                 git -c user.email=t@e.c -c user.name=t commit -q --allow-empty -m x && \
                 git remote add origin /m && git remote add local /m && \
                 git update-ref refs/remotes/local/main HEAD",
                sh_quote(&at.to_string_lossy())
            ));
            let hooks = at.join(".git/hooks");
            fs::create_dir_all(&hooks).unwrap();
            let hook = format!(
                "#!/bin/sh\necho ran >> {}\n",
                sh_quote(&ran.to_string_lossy())
            );
            crate::testutil::write_executable(hooks.join("reference-transaction"), hook);
        };
        let tree = |name: &str| {
            std::path::PathBuf::from(format!("{}/tree", box_root(&Name::new(name).unwrap())))
        };
        let config = |at: &std::path::Path| fs::read_to_string(at.join(".git/config")).unwrap();
        let repair =
            |name: &str| repair_origin(&Name::new(name).unwrap(), "/m", "git@github.com:o/r.git");

        make(&tree("web-one"));
        repair("web-one");
        assert!(!ran.exists(), "the checkout's hook ran");
        let now = config(&tree("web-one"));
        assert!(now.contains("git@github.com:o/r.git"), "{now}");
        assert!(!now.contains("local"), "{now}");

        let beside = dir.join("beside");
        make(&beside);
        let before = config(&beside);
        for part in [".git/config", ".git"] {
            let own = tree(if part == ".git" {
                "web-git"
            } else {
                "web-config"
            });
            make(&own);
            let _ = fs::rename(own.join(part), own.join("aside"));
            std::os::unix::fs::symlink(beside.join(part), own.join(part)).unwrap();
            repair(if part == ".git" {
                "web-git"
            } else {
                "web-config"
            });
            assert_eq!(config(&beside), before, "{part} was written through");
        }
        make(&tree("web-common"));
        let common = tree("web-common").join(".git/commondir");
        fs::write(&common, format!("{}\n", beside.join(".git").display())).unwrap();
        assert_eq!(repair("web-common").len(), 2, "its own config is repaired");
        assert_eq!(config(&beside), before, "another repository was changed");
        assert!(config(&tree("web-common")).contains("git@github.com:o/r.git"));

        make(&tree("web-include"));
        let own = tree("web-include").join(".git/config");
        let including = format!(
            "[include]\n\tpath = {}\n",
            beside.join(".git/config").display()
        );
        fs::write(&own, &including).unwrap();
        assert_eq!(repair("web-include"), Vec::<String>::new());
        assert_eq!(fs::read_to_string(&own).unwrap(), including);
        assert_eq!(config(&beside), before, "an included file was changed");

        // A box running meanwhile puts a link in place of what was looked at.
        for stage in ["reading", "writing"] {
            let name = format!("web-{stage}");
            make(&tree(&name));
            let own = tree(&name).join(".git");
            let swapping = link_at(stage, own.clone(), beside.join(".git"));
            repair(&name);
            drop(swapping);
            assert!(own.is_symlink(), "nothing was swapped at {stage}");
            assert_eq!(config(&beside), before, "written through at {stage}");
        }

        assert!(!ran.exists(), "a checkout's hook ran");
        for name in ["web-one", "web-common", "web-include"] {
            assert!(
                !tree(name).join(".git/config.lock").exists(),
                "{name}'s lock was left"
            );
        }
    }

    /// **A clone skein makes for a box writes in that box's directory and nowhere else**
    /// (SKEIN-2039): the box can be running, and its directory is its own to write.
    ///
    /// **What would make it fail**: the script run with the rest of the disk in reach.
    #[test]
    fn a_confined_clone_writes_only_in_its_boxs_own_directory() {
        use std::fs;
        if !bwrap_works() {
            crate::testutil::skip("no bwrap namespace here");
            return;
        }
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        let sh = |script: &str| {
            std::process::Command::new("bash")
                .args(["-c", script])
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap()
        };
        let mirror = dir.join("mirror");
        let mirror = mirror.to_str().unwrap();
        let seeded = sh(&format!(
            "set -e; git init -q --bare -b main {mirror}; cd {mirror}; \
             t=$(git hash-object -t tree -w /dev/null); \
             c=$(git -c user.email=t@e.c -c user.name=t commit-tree $t -m x); \
             git update-ref refs/heads/main $c"
        ));
        assert!(seeded.status.success(), "{seeded:?}");
        let clone = |name: &str| {
            let name = Name::new(name).unwrap();
            let script = clone_script(&name, mirror, "main", "", "git@github.com:o/r.git");
            sh(&confined_clone(&name, mirror, &script))
        };

        let made = clone("web-new");
        assert!(made.status.success(), "{made:?}");
        let root = |name: &str| PathBuf::from(box_root(&Name::new(name).unwrap()));
        let config = fs::read_to_string(root("web-new").join("tree/.git/config")).unwrap();
        assert!(config.contains("git@github.com:o/r.git"), "{config}");

        let beside = dir.join("beside");
        fs::create_dir_all(&beside).unwrap();
        fs::create_dir_all(root("web-led")).unwrap();
        std::os::unix::fs::symlink(&beside, root("web-led").join("tree")).unwrap();
        clone("web-led");
        assert_eq!(
            fs::read_dir(&beside).unwrap().count(),
            0,
            "written beside the box"
        );
    }

    // The base is a ladder, not a guess: the branch the user configured, then the local caches of
    // the remote's default — and every rung is checked against the remote before it is used, so a
    // configured `develop` is honoured on the repos that have one without breaking those that don't.
    #[test]
    fn the_base_branch_is_whatever_the_remote_actually_has() {
        use std::fs;
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);

        // A real repository whose default branch is `master`, which is the case that failed.
        let origin = home.join("origin");
        fs::create_dir_all(&origin).unwrap();
        let git = |dir: &std::path::Path, args: &[&str]| {
            let ok = std::process::Command::new("git")
                .current_dir(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@e")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@e")
                .output()
                .unwrap();
            assert!(ok.status.success(), "git {args:?}: {ok:?}");
        };
        git(&origin, &["init", "-b", "master"]);
        fs::write(origin.join("f"), "x").unwrap();
        git(&origin, &["add", "-A"]);
        git(&origin, &["commit", "-m", "one"]);

        let repo = Repo {
            id: "bridge".into(),
            source: origin.to_string_lossy().into_owned(),
            store: String::new(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };

        assert_eq!(
            base_branch(&repo),
            "master",
            "the remote's own default, never an assumed `main`"
        );

        // A configured base the repo does not have must not be taken at face value: a typo, or a
        // branch since deleted, would otherwise make every new box fail to clone.
        let repo = Repo {
            base_branch: "main".into(),
            ..repo
        };
        assert_eq!(
            base_branch(&repo),
            "master",
            "no `main` here — fall through"
        );

        // A configured base the repo DOES have wins, ahead of the remote's default — once the
        // mirror has been told the branch exists.
        git(&origin, &["branch", "develop"]);
        let repo = Repo {
            base_branch: "develop".into(),
            ..repo
        };
        // The staleness this question now has, stated rather than discovered: the answer comes from
        // the mirror, so a branch created since its last fetch is one the mirror has never heard of.
        // a start fetches before it asks, which is why this is a property and not a bug.
        assert_eq!(
            base_branch(&repo),
            "master",
            "an unfetched mirror cannot know about a branch made a moment ago"
        );
        crate::repos::fetch_mirror(&repo).unwrap();
        assert_eq!(base_branch(&repo), "develop", "the user's own answer leads");

        std::env::remove_var("SKEIN_HOME");
    }
}
