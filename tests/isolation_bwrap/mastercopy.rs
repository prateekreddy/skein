//! The master copy of a repo that lives only on this machine: bound read-write into that repo's
//! boxes and into no other box, while every mirror stays covered.

use super::*;

/// Run git outside any box, as the fleet side does, and refuse to go on if it failed.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@e")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@e")
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A bare repository with one commit on `main` at `at`, the shape `repos::add_machine_only_repo`
/// leaves.
fn master_at(at: &Path) {
    fs::create_dir_all(at).unwrap();
    git(
        at,
        &["init", "-q", "--bare", "--initial-branch", "main", "."],
    );
    let tree = git(at, &["hash-object", "-t", "tree", "-w", "/dev/null"]);
    let commit = git(at, &["commit-tree", &tree, "-m", "start"]);
    git(at, &["update-ref", "refs/heads/main", &commit]);
}

/// The box `web-main`, covered, with `master` handed to the launcher as `SKEIN_BOX_MASTER` (or
/// not handed, for `None`), running `probe` in its checkout.
fn in_web_main(f: &Fleet, master: Option<&Path>, probe: &str) -> String {
    let q = |p: &Path| skein::util::sh_quote(p.to_string_lossy().as_ref());
    let root = f.fleet_root.join("web-main");
    let runner = format!(
        "set -uo pipefail\n\
         binds=()\n\
         box=web-main\n\
         root={root}\n\
         state={state}\n\
         export SKEIN_FLEET_ROOT={fleet} SKEIN_BOX_PRIVILEGED=0 \
         SKEIN_FLEET_MOUNTS={mounts} SKEIN_BOX_STORE={store}\n\
         {master}\n\
         {block}\n\
         cd {tree}\n\
         exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} -- /bin/sh -c {probe} skein-probe\n",
        root = q(&root),
        state = q(&f.state_parent.join("web-main")),
        fleet = q(&f.fleet_root),
        mounts = skein::util::sh_quote(&f.mounts(Born::Covered)),
        store = q(&f.store()),
        master = match master {
            Some(m) => format!("export SKEIN_BOX_MASTER={}", q(m)),
            None => "unset SKEIN_BOX_MASTER".to_string(),
        },
        block = isolation_block(),
        tree = q(&root.join("tree")),
        probe = skein::util::sh_quote(probe),
    );
    let out = box_runner("bash")
        .arg("-c")
        .arg(&runner)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("bash");
    assert!(
        out.status.success(),
        "the box did not start: {}\n--- script ---\n{runner}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// **A box of a repo that lives only on this machine pushes to its repo's master copy, and no box
/// reaches a mirror, its own repo's included** (SKEIN-1660).
///
/// `origin` in the box's checkout is the master copy's path, as `fleet::clone_script` leaves it.
/// The same box started without `SKEIN_BOX_MASTER`, which is every box of a repo with a remote,
/// finds nothing at that path and its push fails. Neither box sees the repo's mirror, which skein
/// runs git in (`docs/architecture.md` §9.1), nor another repo's master copy.
///
/// # What would make this fail
///
///   * Dropping the `SKEIN_BOX_MASTER` bind from the launcher: the push fails ("pushed no").
///   * Binding it for every box, handed a master copy or not: the second box sees it ("master
///     there").
///   * Binding the repo's whole directory, or the mirror with the master copy: "mirror there".
///   * Binding the whole workspace back: the other repo's master copy is read ("other there").
///   * Following a link: the master copy path that is a link to the other repo's is bound
///     ("linked there").
#[test]
fn a_machine_only_repos_box_pushes_to_its_master_copy_and_no_other_box_reaches_a_mirror() {
    if !bwrap_works() {
        skip("bwrap cannot make a namespace here, so the master copy's bind was not run");
        return;
    }
    let f = Fleet::make("mastercopy");
    let master = f.repos.join("web/master");
    let mirror = f.repos.join("web/mirror");
    let other = f.repos.join("other/master");
    master_at(&master);
    master_at(&mirror);
    master_at(&other);
    let tree = f.fleet_root.join("web-main/tree");
    fs::remove_dir_all(&tree).unwrap();
    git(
        &f.fleet_root,
        &[
            "clone",
            "-q",
            &master.to_string_lossy(),
            &tree.to_string_lossy(),
        ],
    );
    let probe = format!(
        "export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e\n\
         [ -e {master}/HEAD ] && echo 'master there' || echo 'master gone'\n\
         [ -e {mirror}/HEAD ] && echo 'mirror there' || echo 'mirror gone'\n\
         [ -e {other}/HEAD ] && echo 'other there' || echo 'other gone'\n\
         echo x >> made-in-the-box && git add -A && git commit -q -m box >/dev/null 2>&1\n\
         git push -q origin HEAD:main >/dev/null 2>&1 && echo 'pushed yes' || echo 'pushed no'\n",
        master = skein::util::sh_quote(master.to_string_lossy().as_ref()),
        mirror = skein::util::sh_quote(mirror.to_string_lossy().as_ref()),
        other = skein::util::sh_quote(other.to_string_lossy().as_ref()),
    );

    let handed = in_web_main(&f, Some(&master), &probe);
    assert_eq!(
        handed.lines().collect::<Vec<_>>(),
        ["master there", "mirror gone", "other gone", "pushed yes"],
        "a machine-only repo's box, handed its master copy"
    );
    assert_eq!(
        git(&master, &["rev-list", "--count", "refs/heads/main"]),
        "2",
        "the push from inside the box did not reach the master copy on the fleet's disk"
    );

    let not_handed = in_web_main(&f, None, &probe);
    assert_eq!(
        not_handed.lines().collect::<Vec<_>>(),
        ["master gone", "mirror gone", "other gone", "pushed no"],
        "a box that was handed no master copy"
    );

    // Not through a link, and only the shape skein makes: `repos/<id>/master`. So not a mirror
    // either, if skein were ever to name one.
    let linked = f.repos.join("linked/master");
    fs::create_dir_all(linked.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&other, &linked).unwrap();
    let through = in_web_main(
        &f,
        Some(&linked),
        &format!(
            "[ -e {}/HEAD ] && echo 'linked there' || echo 'linked gone'",
            skein::util::sh_quote(linked.to_string_lossy().as_ref())
        ),
    );
    assert_eq!(through.trim(), "linked gone");
    let odd = in_web_main(
        &f,
        Some(&mirror),
        &format!(
            "[ -e {}/HEAD ] && echo 'mirror there' || echo 'mirror gone'",
            skein::util::sh_quote(mirror.to_string_lossy().as_ref())
        ),
    );
    assert_eq!(odd.trim(), "mirror gone");
}
