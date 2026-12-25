//! A machine-only repo's master copy moving backwards: a branch rewritten or deleted there, which
//! the repo's mirror keeps at its old tip and reports (SKEIN-1695,
//! `docs/decisions/machine-only-history-is-recoverable.md`).
//!
//! The master copy is bound read-write into the repo's boxes, so a box that sets out to can rewrite
//! or delete a branch in it whatever `receive.denyNonFastForwards` says ([`guard_master_copy`]).
//! The owner's choice was to make that recoverable rather than prevent it: the mirror is fetched
//! from the master copy without `--prune` and without a forced refspec, so it never follows a
//! branch backwards, and each branch it refused to follow is recorded here, said on the repo's
//! page, and left until the person puts the old tip back or accepts the new history.

use super::*;

/// One branch of a machine-only repo whose master copy moved backwards: rewritten, so its tip
/// there no longer contains the tip the mirror kept, or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedBack {
    /// The branch, without `refs/heads/`.
    pub branch: String,
    /// The tip the mirror kept, which is the last one it fetched.
    pub kept: String,
    /// The master copy's tip for it now, or `None` when the master copy has no such branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
    /// When skein first saw it, RFC 3339. Kept across fetches while the branch and its kept tip
    /// stay the same, so a later fetch does not make an old rewrite look new.
    pub seen: String,
}

/// Where the record is kept: beside the mirror, under skein's own home, and never in the master
/// copy, which the repo's boxes can write.
pub fn moved_back_path(id: &str) -> PathBuf {
    crate::state::home::repo_moved_back(&skein_home(), id)
}

/// The lock a fetch of a machine-only repo's mirror and an accept of its new history share, so an
/// accept cannot land between a fetch and the record that fetch writes.
fn fetch_lock(id: &str) -> crate::state::locks::Lock {
    crate::state::locks::repo_mirror_fetch(&skein_home(), id)
}

/// What the last fetch of machine-only repo `id` found moved backwards; empty when nothing did, or
/// when the record cannot be read (it is rewritten whole by the next fetch).
pub fn moved_back(id: &str) -> Vec<MovedBack> {
    fs::read_to_string(moved_back_path(id))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// The command, run on the fleet, that puts `m`'s kept tip back on its branch in the master copy
/// of repo `id`: pushed from the mirror, which has it.
///
/// Forced, and with `receive.denyNonFastForwards` lifted for this one push, because for a
/// rewritten branch putting the old tip back is itself a rewrite. A push to a path runs
/// `receive-pack` in the master copy, which is the boxes' to write ([`master_path`] says why skein
/// never runs git there), so it is run with no hook and nothing but the master copy in reach
/// (`boxgit::far_side`), which is what makes the command as long as it is.
pub fn restore_command(id: &str, m: &MovedBack) -> String {
    let master = master_path(id);
    let lifted = ["-c", "receive.denyNonFastForwards=false"];
    format!(
        "git -C {mirror} push --receive-pack={rp} {master} {spec}",
        mirror = sh_quote(&mirror_path(id).to_string_lossy()),
        rp = sh_quote(&crate::boxgit::far_side(
            &master,
            "receive-pack",
            &lifted,
            true
        )),
        master = sh_quote(&master.to_string_lossy()),
        spec = sh_quote(&format!("+{}:refs/heads/{}", m.kept, m.branch)),
    )
}

/// The record as the repo's page reads it: each entry with the command that puts it back.
pub fn moved_back_view(id: &str) -> serde_json::Value {
    serde_json::Value::Array(
        moved_back(id)
            .iter()
            .map(|m| {
                let mut v = serde_json::to_value(m).unwrap_or_default();
                if let Some(fields) = v.as_object_mut() {
                    fields.insert(
                        "restore".into(),
                        serde_json::Value::String(restore_command(id, m)),
                    );
                }
                v
            })
            .collect(),
    )
}

/// Git in the mirror, bounded, its stdout on success.
pub(super) fn in_mirror(mirror: &Path, repo: &Repo, args: &[&str]) -> Result<String, String> {
    let mut command = Command::new("git");
    let auth = fleet_git(&mut command, repo);
    command.arg("-C").arg(mirror).args(args);
    let out = bounded_output(&mut command, "git", Duration::from_secs(120))?;
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        false => Err(git_refusal(
            &format!("reading {}'s mirror", repo.id),
            &String::from_utf8_lossy(&out.stderr),
            &auth,
        )),
    }
}

/// `<sha> <refname>` lines as branch → sha, for refs under `refs/heads/`.
fn branches(lines: &str) -> std::collections::BTreeMap<String, String> {
    lines
        .lines()
        .filter_map(|l| {
            let (sha, name) = l.split_once(char::is_whitespace)?;
            let branch = name.trim().strip_prefix("refs/heads/")?;
            Some((branch.to_string(), sha.trim().to_string()))
        })
        .collect()
}

/// The master copy's branches, as the mirror's `origin` (the master copy) lists them.
fn upstream_branches(
    mirror: &Path,
    repo: &Repo,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    in_mirror(mirror, repo, &["ls-remote", "--heads", "origin"]).map(|s| branches(&s))
}

/// Is `old` in the history of `new`? False when it is not, or when `new` is not in the mirror.
fn contains(mirror: &Path, new: &str, old: &str) -> bool {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(mirror)
        .args(["merge-base", "--is-ancestor", old, new]);
    bounded_output(&mut command, "git merge-base", Duration::from_secs(60))
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// [`fetch_mirror`] for a machine-only repo, with its lock held by the caller: fetch every branch
/// and tag that moves forward, leave every one that does not where it is, and write down which
/// branches those are.
fn fetch_keeping(repo: &Repo, mirror: &Path) -> Result<(), String> {
    let mut command = Command::new("git");
    let auth = fleet_git(&mut command, repo);
    // No `+`, so a branch or tag whose new tip does not contain the mirror's is refused and keeps
    // its old one; `--no-prune`, so one the master copy no longer has is kept too, whatever the
    // mirror's config says about pruning. `--porcelain` marks each refused ref with `!`.
    command.arg("-C").arg(mirror).args([
        "fetch",
        "--porcelain",
        "--progress",
        "--no-prune",
        "origin",
        "refs/heads/*:refs/heads/*",
        "refs/tags/*:refs/tags/*",
    ]);
    let out = transfer(&mut command, "git fetch")?;
    // git exits non-zero when any ref was refused, and that is this fetch working. Anything else
    // that failed it (the master copy unreadable) refused no ref, so it is still an error.
    let refused = String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.starts_with('!'));
    if !out.status.success() && !refused {
        return Err(git_refusal(
            &format!("fetching {}", repo.id),
            &String::from_utf8_lossy(&out.stderr),
            &auth,
        ));
    }
    // Asked of the refs themselves rather than of the fetch's output: a deleted branch appears in
    // no fetch output, and a record built this way is right however the fetch before it went.
    let upstream = upstream_branches(mirror, repo)?;
    let kept = branches(&in_mirror(
        mirror,
        repo,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads/",
        ],
    )?);
    let before = moved_back(&repo.id);
    let now = chrono::Utc::now().to_rfc3339();
    let found: Vec<MovedBack> = kept
        .into_iter()
        .filter_map(|(branch, tip)| {
            let there = upstream.get(&branch).cloned();
            match &there {
                Some(t) if *t == tip || contains(mirror, t, &tip) => return None,
                _ => {}
            }
            let seen = before
                .iter()
                .find(|b| b.branch == branch && b.kept == tip)
                .map(|b| b.seen.clone())
                .unwrap_or_else(|| now.clone());
            Some(MovedBack {
                branch,
                kept: tip,
                now: there,
                seen,
            })
        })
        .collect();
    let path = moved_back_path(&repo.id);
    if found.is_empty() {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("removing {}: {e}", path.display()))
            }
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec_pretty(&found).map_err(|e| e.to_string())?;
    write_atomic(&path, path.parent().unwrap_or(Path::new("/")), &bytes)
}

/// The fetch of a machine-only repo's mirror, under its lock.
pub(super) fn fetch_machine_only(repo: &Repo, mirror: &Path) -> Result<(), String> {
    crate::state::locks::hold(&fetch_lock(&repo.id), || fetch_keeping(repo, mirror))
}

/// **Accept the master copy's new history for `branch`**: the mirror moves to the master copy's
/// tip `now`, or drops the branch when `now` is `None`, and the old tip is no longer kept. Then the
/// mirror is fetched again, which rewrites the record.
///
/// `now` is the tip the person was shown. When the master copy has moved on from it since, nothing
/// is changed and the refusal says so, so what is accepted is only ever what was on screen. The
/// mirror's own ref is moved only from the tip it kept, for the same reason.
pub fn accept_new_history(
    repo: &Repo,
    branch: &str,
    now: Option<&str>,
) -> Result<Vec<MovedBack>, String> {
    if !repo.machine_only {
        return Err(format!(
            "{} is not a repo that lives only on this machine, so its mirror keeps no old tips.",
            repo.id
        ));
    }
    master_copy(repo)?;
    let mirror = ensure_mirror(repo)?;
    crate::state::locks::hold(&fetch_lock(&repo.id), || {
        let Some(m) = moved_back(&repo.id)
            .into_iter()
            .find(|m| m.branch == branch)
        else {
            fetch_keeping(repo, &mirror)?;
            return Err(format!(
                "{branch} is not a branch of {} whose master copy moved backwards, so there is \
                 nothing to accept. Nothing was changed.",
                repo.id
            ));
        };
        let there = upstream_branches(&mirror, repo)?.get(branch).cloned();
        if there.as_deref() != now {
            fetch_keeping(repo, &mirror)?;
            return Err(format!(
                "The master copy's {branch} has changed since this page read it, so nothing was \
                 accepted. Look again at what it says now."
            ));
        }
        let to = format!("refs/heads/{branch}");
        match &there {
            None => {
                in_mirror(&mirror, repo, &["update-ref", "-d", &to, &m.kept])?;
            }
            Some(tip) => {
                // `--refmap=` with nothing after it: a fetch that names a ref with no destination
                // otherwise also updates whatever the mirror's own config maps it to, which for a
                // `--mirror` clone is the same ref, forced (`+refs/*:refs/*`). That would move the
                // branch before the check below could ask what it was moved from.
                in_mirror(
                    &mirror,
                    repo,
                    &["fetch", "--refmap=", "--no-write-fetch-head", "origin", &to],
                )?;
                in_mirror(&mirror, repo, &["update-ref", &to, tip, &m.kept])?;
            }
        }
        fetch_keeping(repo, &mirror)?;
        Ok(moved_back(&repo.id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::testkit::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// A machine-only repo with a master copy holding `main`, `rewrite`, `gone` and `ahead`, its
    /// mirror made, and a working clone of the master copy that pushes to it as a box would.
    fn machine_only() -> (
        crate::testutil::TempDir,
        crate::testutil::EnvPins,
        Repo,
        PathBuf,
    ) {
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        no_host_credential(&home, &mut env);
        let repo = add_machine_only_repo("notes", LocalStart::Empty)
            .unwrap()
            .repo;
        let work = home.join("box-tree");
        git(
            &home,
            &[
                "clone",
                "-q",
                &master_path("notes").to_string_lossy(),
                &work.to_string_lossy(),
            ],
        );
        for b in ["rewrite", "gone", "ahead"] {
            git(&work, &["push", "-q", "origin", &format!("main:{b}")]);
        }
        fetch_mirror(&repo).unwrap();
        (home, env, repo, work)
    }

    fn tip(gitdir: &Path, branch: &str) -> String {
        git(
            gitdir,
            &[
                "--git-dir",
                &gitdir.to_string_lossy(),
                "rev-parse",
                &format!("refs/heads/{branch}"),
            ],
        )
    }

    /// The master copy changed behind its guards, as a box that set out to could change it.
    fn behind_the_guards(work: &Path, args: &[&str]) {
        // The master copy's own config refuses this push; a box gets round it the way
        // `guard_master_copy` says it can, through `--receive-pack`.
        let rp = "--receive-pack=git -c receive.denyNonFastForwards=false \
                  -c receive.denyDeletes=false receive-pack";
        let mut push = vec!["push", "-q", rp];
        push.extend_from_slice(args);
        git(work, &push);
    }

    /// **A branch rewritten in the master copy and a branch deleted there are both kept at their
    /// old tips in the mirror and recorded; a branch that only moved forward still moves**
    /// (SKEIN-1695).
    ///
    /// Broken to watch it fail: the fetch given `+` refspecs again ("the mirror followed the
    /// rewrite"); `--prune` in place of `--no-prune` ("the mirror dropped gone"); and the record
    /// left unwritten ("nothing was recorded"). Not proved here: `contains` answering false for
    /// everything passes, since a branch the fetch moved forward is equal to the master copy's
    /// tip and never reaches it. It is there for a push that lands between the fetch and the
    /// listing after it, which this test cannot time.
    #[test]
    fn a_rewritten_or_deleted_branch_is_kept_and_reported_and_a_fast_forward_still_moves() {
        let _g = env_lock();
        let (_home, _env, repo, work) = machine_only();
        let mirror = mirror_path("notes");
        let master = master_path("notes");
        let old = tip(&mirror, "rewrite");

        // Rewrite `rewrite`, delete `gone`, move `ahead` forward.
        git(
            &work,
            &["checkout", "-q", "-b", "rewrite", "origin/rewrite"],
        );
        git(
            &work,
            &[
                "commit",
                "-q",
                "--amend",
                "--allow-empty",
                "-m",
                "rewritten",
            ],
        );
        behind_the_guards(&work, &["origin", "+rewrite:rewrite", ":gone"]);
        git(&work, &["checkout", "-q", "-b", "ahead", "origin/ahead"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "forward"]);
        git(&work, &["push", "-q", "origin", "ahead:ahead"]);
        let rewritten = tip(&master, "rewrite");
        let forward = tip(&master, "ahead");
        assert_ne!(rewritten, old, "the rewrite did not reach the master copy");

        fetch_mirror(&repo).expect("a fetch that keeps old tips is not a failed fetch");

        assert_eq!(
            tip(&mirror, "rewrite"),
            old,
            "the mirror followed the rewrite"
        );
        // Listed rather than resolved: `rev-parse` of a ref that is gone fails in the helper, and
        // the failure has to land on this sentence.
        assert!(
            git(&mirror, &["branch", "--list", "gone"]).contains("gone"),
            "the mirror dropped gone"
        );
        assert_eq!(tip(&mirror, "gone"), old);
        assert_eq!(
            tip(&mirror, "ahead"),
            forward,
            "a fast-forward no longer moves the mirror"
        );
        let found = moved_back("notes");
        assert!(!found.is_empty(), "nothing was recorded");
        let got: Vec<_> = found
            .iter()
            .map(|m| (m.branch.as_str(), m.kept.as_str(), m.now.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("gone", old.as_str(), None),
                ("rewrite", old.as_str(), Some(rewritten.as_str())),
            ],
            "ahead is reported, or the record is wrong: {found:?}"
        );

        // Fetched again, the same two are reported, still from when they were first seen.
        let seen: Vec<_> = found.iter().map(|m| m.seen.clone()).collect();
        fetch_mirror(&repo).unwrap();
        let again: Vec<_> = moved_back("notes").iter().map(|m| m.seen.clone()).collect();
        assert_eq!(again, seen, "a second fetch made an old rewrite look new");

        // And the record reaches the page with a command that puts each one back.
        let view = moved_back_view("notes");
        assert_eq!(view.as_array().map(Vec::len), Some(2), "{view}");
        assert!(
            view[0]["restore"]
                .as_str()
                .unwrap()
                .contains("refs/heads/gone"),
            "{view}"
        );
    }

    /// **A repo's mirror gets its own master copy's history and no other repository's**
    /// (SKEIN-2039): every box of the repo can write the master copy, and clones the mirror.
    ///
    /// What would make it fail: git serving the master copy with another repository in reach, for
    /// the first clone or for a fetch.
    #[test]
    fn a_mirror_takes_nothing_from_a_repository_beside_its_master_copy() {
        let _g = env_lock();
        let (home, _env, repo, work) = machine_only();
        let other = home.join("other");
        git(
            &home,
            &[
                "clone",
                "-q",
                &work.to_string_lossy(),
                &other.to_string_lossy(),
            ],
        );
        git(
            &other,
            &["commit", "-q", "--allow-empty", "-m", "of another"],
        );
        let theirs = tip(&other.join(".git"), "main");
        let (mirror, master) = (mirror_path("notes"), master_path("notes"));
        let had = tip(&mirror, "main");
        let common = master.join("commondir");
        fs::write(&common, format!("{}\n", other.join(".git").display())).unwrap();
        let _ = fetch_mirror(&repo);
        assert_eq!(
            tip(&mirror, "main"),
            had,
            "the fetch served another repository"
        );
        fs::remove_dir_all(&mirror).unwrap();
        let _ = ensure_mirror(&repo);
        assert!(!mirror.join("HEAD").exists() || tip(&mirror, "main") != theirs);

        fs::remove_file(&common).unwrap();
        fetch_mirror(&repo).unwrap();
        assert_eq!(
            tip(&mirror, "main"),
            had,
            "and the master copy itself is still served"
        );
    }

    /// **The command the page shows puts the old tip back in the master copy, runs none of its
    /// hooks, and the next fetch clears the notice; accepting the new history instead moves the
    /// mirror and clears it** (SKEIN-1695).
    ///
    /// Broken to watch it fail: `boxgit::far_side` without `core.hooksPath=/dev/null` ("a hook in
    /// the master copy ran"); without `receive.denyNonFastForwards=false` (the command is refused
    /// and "the restore command failed"); `accept_new_history` not moving the mirror's ref ("the
    /// mirror did not move to the new history"); and its deletion arm doing nothing ("the mirror
    /// still has gone").
    #[test]
    fn the_old_tip_comes_back_by_the_command_shown_or_the_new_history_is_accepted() {
        let _g = env_lock();
        let (home, _env, repo, work) = machine_only();
        let mirror = mirror_path("notes");
        let master = master_path("notes");
        let old = tip(&mirror, "rewrite");
        git(
            &work,
            &["checkout", "-q", "-b", "rewrite", "origin/rewrite"],
        );
        git(
            &work,
            &[
                "commit",
                "-q",
                "--amend",
                "--allow-empty",
                "-m",
                "rewritten",
            ],
        );
        behind_the_guards(&work, &["origin", "+rewrite:rewrite", ":gone"]);
        let rewritten = tip(&master, "rewrite");
        fetch_mirror(&repo).unwrap();
        assert_eq!(moved_back("notes").len(), 2);

        // A hook a box planted in the master copy, which the restore must not run.
        let ran = home.join("hook-ran");
        for hook in ["pre-receive", "post-receive", "reference-transaction"] {
            let at = master.join("hooks").join(hook);
            crate::testutil::write_executable(
                &at,
                format!("#!/bin/sh\ntouch '{}'\n", ran.display()),
            );
        }
        let gone = moved_back("notes")
            .into_iter()
            .find(|m| m.branch == "gone")
            .unwrap();
        let out = Command::new("sh")
            .arg("-c")
            .arg(restore_command("notes", &gone))
            .output()
            .unwrap();
        assert!(out.status.success(), "the restore command failed: {out:?}");
        let rewrite = moved_back("notes")
            .into_iter()
            .find(|m| m.branch == "rewrite")
            .unwrap();
        let out = Command::new("sh")
            .arg("-c")
            .arg(restore_command("notes", &rewrite))
            .output()
            .unwrap();
        assert!(out.status.success(), "the restore command failed: {out:?}");
        assert!(!ran.exists(), "a hook in the master copy ran");
        assert_eq!(tip(&master, "gone"), old);
        assert_eq!(tip(&master, "rewrite"), old);
        fetch_mirror(&repo).unwrap();
        assert_eq!(
            moved_back("notes"),
            [],
            "the old tips are back and the notice stays"
        );
        assert!(!moved_back_path("notes").exists());

        // Now the other way out: rewrite and delete again, and accept each.
        behind_the_guards(
            &work,
            &[
                "origin",
                &format!("+{rewritten}:refs/heads/rewrite"),
                ":gone",
            ],
        );
        fetch_mirror(&repo).unwrap();
        assert_eq!(moved_back("notes").len(), 2);

        // What was on screen is all that is accepted.
        let why = accept_new_history(&repo, "rewrite", Some(&old)).unwrap_err();
        assert!(why.contains("has changed since"), "{why}");
        assert_eq!(tip(&mirror, "rewrite"), old);

        let left = accept_new_history(&repo, "rewrite", Some(&rewritten)).unwrap();
        assert_eq!(
            tip(&mirror, "rewrite"),
            rewritten,
            "the mirror did not move to the new history"
        );
        assert_eq!(
            left.iter().map(|m| m.branch.as_str()).collect::<Vec<_>>(),
            ["gone"]
        );
        let left = accept_new_history(&repo, "gone", None).unwrap();
        assert!(
            git(&mirror, &["branch", "--list", "gone"]).is_empty(),
            "the mirror still has gone"
        );
        assert_eq!(left, [], "accepting both left a notice");
        assert!(!moved_back_path("notes").exists());
    }
}
