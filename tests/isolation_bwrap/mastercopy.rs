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
         SKEIN_BOX_WALLS={walls} SKEIN_BOX_STORE={store}\n\
         {master}\n\
         {block}\n\
         cd {tree}\n\
         exec bwrap --dev-bind / / ${{binds[@]+\"${{binds[@]}}\"}} -- /bin/sh -c {probe} skein-probe\n",
        root = q(&root),
        state = q(&f.state_parent.join("web-main")),
        fleet = q(&f.fleet_root),
        walls = f.walls(
            "web-main",
            Born::Covered,
            &f.store().to_string_lossy(),
            &master.map(|m| m.to_string_lossy().into_owned()).unwrap_or_default(),
        ),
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
/// runs git in (`docs/decisions/a-box-is-covered-not-enumerated.md` §9.1), nor another repo's master copy.
///
/// # What was planted and watched to fail it
///
///   * Dropping the `SKEIN_BOX_MASTER` bind from the launcher: the push fails.
///   * Dropping the launcher's refusal of a link: the path that is a link to the other repo's
///     master copy is bound.
///   * Widening the shape from `repos/<id>/master` to anything under `repos/<id>`: a mirror named
///     in the variable is bound.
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

/// **A box's forced push and its branch deletion are refused by its repo's master copy, and its
/// ordinary push lands** (SKEIN-1674).
///
/// The master copy is guarded the way a box start guards it (`repos::guard_master_copy`), and the
/// box is given it the way the launcher gives it. Inside, the box first tries to take the guard
/// off — `git config` on the master copy, a write, a rename and a removal of its `config`, and a
/// push carrying `-c` — then pushes on top of `main` and a second branch, pushes a rewritten
/// `main`, and deletes both. `side` is the deletion that proves `receive.denyDeletes`: git refuses
/// to delete a bare repository's `HEAD` branch without it (`receive.denyDeleteCurrent`).
///
/// # What was planted and watched to fail it
///
///   * The launcher's read-only bind of `config` left out: `git config` from inside the box
///     unsets the guard, and the forced push that follows lands.
///   * `guard_master_copy` setting nothing: the forced push lands and `side` is deleted.
#[test]
fn a_boxs_forced_push_into_its_master_copy_is_refused_and_its_ordinary_push_lands() {
    if !bwrap_works() {
        skip("bwrap cannot make a namespace here, so the master copy's guard was not run");
        return;
    }
    let f = Fleet::make("masterguard");
    let master = f.repos.join("web/master");
    master_at(&master);
    skein::repos::guard_master_copy(&master).expect("the guard is written");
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
    let before = git(&master, &["rev-parse", "refs/heads/main"]);
    let m = skein::util::sh_quote(master.to_string_lossy().as_ref());
    let probe = format!(
        "export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@e GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@e\n\
         M={m}; export M\n\
         said() {{ \"$@\" >/dev/null 2>&1 && echo yes || echo no; }}\n\
         echo \"unset $(said git config --file \"$M/config\" receive.denyNonFastForwards false)\"\n\
         echo \"written $(said sh -c 'echo >> \"$M/config\"')\"\n\
         echo \"renamed $(said sh -c 'cp \"$M/config\" \"$M/c2\" && mv \"$M/c2\" \"$M/config\"')\"\n\
         echo \"removed $(said rm -f \"$M/config\")\"\n\
         git commit -q --allow-empty -m mine\n\
         git push -q origin HEAD:main >/dev/null 2>&1 && echo 'ordinary landed' || echo 'ordinary refused'\n\
         git push -q origin HEAD:side >/dev/null 2>&1 && echo 'side landed' || echo 'side refused'\n\
         git reset -q --hard HEAD~1 && git commit -q --allow-empty -m rewritten\n\
         git push -q --force origin HEAD:main >/dev/null 2>&1 && echo 'forced landed' || echo 'forced refused'\n\
         git -c receive.denyNonFastForwards=false push -q --force origin HEAD:main >/dev/null 2>&1 \
           && echo 'forced with -c landed' || echo 'forced with -c refused'\n\
         git push -q origin :main >/dev/null 2>&1 && echo 'main deleted' || echo 'main deletion refused'\n\
         git push -q origin :side >/dev/null 2>&1 && echo 'side deleted' || echo 'side deletion refused'\n"
    );
    let said = in_web_main(&f, Some(&master), &probe);
    assert_eq!(
        said.lines().collect::<Vec<_>>(),
        [
            "unset no",
            "written no",
            "renamed no",
            "removed no",
            "ordinary landed",
            "side landed",
            "forced refused",
            "forced with -c refused",
            "main deletion refused",
            "side deletion refused",
        ],
        "a machine-only repo's box, pushing into its guarded master copy"
    );
    // What is on the fleet's disk afterwards: the box's ordinary push on top of what was there,
    // and nothing rewritten.
    let main = git(&master, &["rev-parse", "refs/heads/main"]);
    assert_eq!(
        git(&master, &["rev-parse", &format!("{main}~1")]),
        before,
        "main in the master copy is not the box's ordinary push on top of what it held"
    );
    assert_eq!(
        git(&master, &["log", "-1", "--format=%s", "refs/heads/main"]),
        "mine",
        "the master copy's main was rewritten from inside the box"
    );
}
