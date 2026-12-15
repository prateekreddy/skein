//! What a box has on its branches: the diffstat badge it reports, and the work no remote has yet.
//!
//! Asked inside the box, because that is where the box's checkout is: host-side git answered
//! from `~/.skein/repos/<id>/work`, which for a clone-mode box is a different checkout on a
//! different branch — a confidently wrong answer that looked exactly like a right one.

use crate::place::located;
use crate::sbx::{box_liveness, Liveness};
use crate::util::*;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Diff summary a box reports for its branch-vs-base work (written by box-diff.sh).
#[derive(Debug, Default, Clone, PartialEq, Deserialize, Serialize)]
pub struct DiffStat {
    #[serde(default)]
    pub files: u32,
    #[serde(default)]
    pub ins: u32,
    #[serde(default)]
    pub del: u32,
}

/// Run a script inside `name`'s own namespace, and only while it is running.
///
/// **Never against the box's tree from here.** The tree and its `.git` are the box's to write, and
/// skein-server runs as the same user as every box, so git run on that tree from outside the box
/// runs the box's own config with the server's reach: `core.fsmonitor` on `git diff`, and a
/// `filter.<x>.clean` that `.gitattributes` names on anything that refreshes the index. No `-c`
/// override covers the filters, whose names the box chooses. Inside the box the same config runs
/// with the box's own reach, which it already had (SKEIN-1252).
fn in_box_lines(name: &Name, script: &str) -> Option<Vec<String>> {
    if box_liveness(name) != Some(Liveness::Running) {
        return None;
    }
    let out = located(name).and_then(|p| p.exec(script, Duration::from_secs(15)));
    let lines: Vec<String> = out
        .ok()?
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    (!lines.is_empty()).then_some(lines)
}

/// What a box holds that no remote has: the work a destroy takes with it (SKEIN-1313).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Unpushed {
    /// Commits on any local branch that no remote-tracking ref has: never pushed, never fetched.
    pub commits: u64,
    /// Paths `git status` lists — staged, unstaged or untracked.
    pub changes: u64,
    /// Entries in `git stash list`: work set aside that no branch holds, and no remote either.
    pub stashes: u64,
}

/// Shell that prints [`Unpushed`]'s three numbers, one a line, and nothing at all when git cannot
/// answer — so a checkout git cannot read is "could not ask", never "nothing to lose".
pub(crate) const UNPUSHED_SCRIPT: &str =
    "cd \"$(git rev-parse --show-toplevel 2>/dev/null || pwd)\" || exit 1; \
     c=\"$(git rev-list --count --branches --not --remotes 2>/dev/null)\" || exit 1; \
     s=\"$(git status --porcelain 2>/dev/null)\" || exit 1; \
     k=\"$(git stash list 2>/dev/null)\" || exit 1; \
     printf '%s\\n%s\\n%s\\n' \"$c\" \"$(printf '%s' \"$s\" | grep -c .)\" \"$(printf '%s' \"$k\" | grep -c .)\"";

/// [`Unpushed`] for a checkout read from OUTSIDE its box — a stopped box's tree, from the fleet's
/// side (SKEIN-1596) — without running a byte of the box's own git config.
///
/// [`in_box_lines`] says why git is never pointed at a box's tree from here: the tree's `.git/config`
/// is the box's to write, and `git status` there runs its `core.fsmonitor` and the
/// `filter.<x>.clean` its `.gitattributes` names, with skein's reach. So git is not pointed at that
/// `.git` at all. It runs on a scratch repository of skein's own: its config is `git init`'s, with
/// no system or global file, and the box's repository reaches it only as data — the refs, their
/// logs, `HEAD`, the index and `info/exclude` copied in as plain files (regular files only, so a
/// link the box planted is not followed), and the box's objects as an alternate. A filter the
/// box's `.gitattributes` names then has no definition, and an undefined driver runs nothing.
/// Submodules are not entered, since each has a config of its own.
///
/// Anything it cannot read the box's way says so on stderr and prints nothing: a reftable, a `.git`
/// that is a file or a link, a `HEAD` that names no commit. Never "0 and 0" for a checkout it
/// could not see.
pub(crate) fn checkout_unpushed_script(tree: &str) -> String {
    format!("{}{CHECKOUT_UNPUSHED_TAIL}", checkout_scratch(tree))
}

/// What [`checkout_unpushed_script`] counts once [`checkout_scratch`] has set the scratch
/// repository up and checked the box's `HEAD` names a commit.
const CHECKOUT_UNPUSHED_TAIL: &str = r#"c="$(git rev-list --count --branches --not --remotes)" || exit 1
w="$(git -c core.fsmonitor=false -c core.hooksPath=/dev/null --no-optional-locks status --porcelain --ignore-submodules=all)" || exit 1
k=0
if git rev-parse -q --verify refs/stash >/dev/null; then k="$(git rev-list --walk-reflogs --count refs/stash)" || exit 1; fi
printf '%s\n%s\n%s\n' "$c" "$(printf '%s' "$w" | grep -c .)" "$k"
"#;

/// The scratch repository [`checkout_unpushed_script`] describes, set up over a stopped box's
/// `tree` and left as the current directory with `GIT_DIR` pointing at it: the box's refs, logs,
/// `HEAD` and index copied in as plain files, its objects reached as an alternate, and its own
/// config never read. Shared by the two questions asked of a stopped box's checkout from outside
/// it, what it holds that no remote has and the bundle of it (SKEIN-1658), so they read the same
/// refs the same way.
fn checkout_scratch(tree: &str) -> String {
    format!(
        r#"t={tree}; g="$t/.git"
plain() {{ [ -f "$1" ] && [ ! -L "$1" ]; }}
{{ [ -d "$g" ] && [ ! -L "$g" ]; }} || {{ echo "$t has no .git directory skein can read" >&2; exit 1; }}
[ ! -e "$g/reftable" ] || {{ echo "its refs are kept as a reftable, which skein does not read from outside the box" >&2; exit 1; }}
{{ plain "$g/HEAD" && plain "$g/index"; }} || {{ echo "$g has no HEAD or index skein can read" >&2; exit 1; }}
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_CONFIG GIT_CONFIG_COUNT GIT_CONFIG_PARAMETERS GIT_NAMESPACE
s="$(mktemp -d)" || exit 1
trap 'rm -rf "$s"' EXIT
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null HOME="$s"
git init -q --template= "$s/w" || exit 1
d="$s/w/.git"
cd "$g" || exit 1
find refs logs/refs -type f 2>/dev/null | while IFS= read -r f; do mkdir -p "$d/${{f%/*}}" && cat "$f" > "$d/$f" || exit 1; done || exit 1
mkdir -p "$d/info" || exit 1
for f in HEAD packed-refs index info/exclude; do if plain "$f"; then cat "$f" > "$d/$f" || exit 1; fi; done
mkdir -p "$d/objects/info" && printf '%s
' "$g/objects" > "$d/objects/info/alternates" || exit 1
export GIT_DIR="$d" GIT_WORK_TREE="$t"
cd "$t" || exit 1
git rev-parse -q --verify HEAD >/dev/null || {{ echo "its HEAD names no commit skein can read" >&2; exit 1; }}
"#,
        tree = sh_quote(tree),
    )
}

/// "Save to this Mac" (SKEIN-1658): a git bundle, on stdout, of every local branch with a commit
/// no remote-tracking ref has — the same `--branches --not --remotes` [`Unpushed::commits`]
/// counts, so the button is offered for exactly the work the dialog says would be lost.
///
/// **Whole branches, with their history, and no prerequisites**, so the file opens with a bare
/// `git clone <file>` on a machine that has nothing else of the repo. A bundle cut at what the
/// remote already has would be smaller and would open only into a clone of that remote, which is
/// not what someone saving work before a removal has to hand. `HEAD` rides along when it names one
/// of the saved branches, so the clone checks that branch out.
///
/// Uncommitted changes and stashes are not in it: a bundle carries refs and the commits they
/// reach, and the page says so beside the button. A box with nothing to save says why on stderr
/// and exits 1, so the route answers in words rather than with an empty file.
const BUNDLE_TAIL: &str = r#"b=""
for r in $(git for-each-ref --format='%(refname)' refs/heads); do
  [ -z "$(git rev-list -n 1 "$r" --not --remotes)" ] || b="$b $r"
done
[ -n "$b" ] || { echo "every branch in it is already on a remote, so there is nothing to save" >&2; exit 1; }
h="$(git symbolic-ref -q HEAD)" || h=""
case "$b " in *" $h "*) [ -z "$h" ] || b="HEAD$b" ;; esac
git bundle create - $b
"#;

/// [`BUNDLE_TAIL`] asked of a running box, inside it, from the top of its checkout — the way
/// [`UNPUSHED_SCRIPT`] asks it what it has not pushed.
pub(crate) fn bundle_script() -> String {
    format!("cd \"$(git rev-parse --show-toplevel 2>/dev/null || pwd)\" || exit 1\n{BUNDLE_TAIL}")
}

/// [`BUNDLE_TAIL`] for a stopped box, read from outside it through [`checkout_scratch`]: the box's
/// objects reached as an alternate and its config never read, as [`checkout_unpushed_script`]
/// reads the same checkout. `git bundle` packs what the alternate holds, so the file is whole.
pub(crate) fn checkout_bundle_script(tree: &str) -> String {
    format!("{}{BUNDLE_TAIL}", checkout_scratch(tree))
}

/// The branches a git bundle holds, read from its header: `# v2 git bundle` (or v3, whose
/// capability lines start `@`), then one `<sha> <ref>` line per ref, then a blank line before the
/// pack. `None` when `raw` does not start as a bundle, names no branch, or needs commits it does
/// not carry (a `-<sha>` prerequisite line), since any of those would not open with `git clone`.
pub(crate) fn bundle_branches(raw: &[u8]) -> Option<Vec<String>> {
    let end = raw.windows(2).position(|w| w == b"\n\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = head.lines();
    if !matches!(lines.next()?, "# v2 git bundle" | "# v3 git bundle") {
        return None;
    }
    let mut branches = Vec::new();
    for line in lines {
        if line.starts_with('@') {
            continue;
        }
        if line.starts_with('-') {
            return None;
        }
        let (_, name) = line.split_once(' ')?;
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            branches.push(branch.to_string());
        }
    }
    (!branches.is_empty()).then_some(branches)
}

/// [`UNPUSHED_SCRIPT`]'s and [`checkout_unpushed_script`]'s answer, or `None` when it is not three
/// numbers.
pub(crate) fn parse_unpushed(lines: &[String]) -> Option<Unpushed> {
    match lines {
        [c, s, k] => Some(Unpushed {
            commits: c.parse().ok()?,
            changes: s.parse().ok()?,
            stashes: k.parse().ok()?,
        }),
        _ => None,
    }
}

/// [`Unpushed`] for a box, asked of the box itself; `None` when it is not running or git there
/// could not answer. Never read from a file the box wrote earlier: a stale "nothing to lose" in
/// front of a destroy is worse than "could not ask".
pub fn box_unpushed(name: &Name) -> Option<Unpushed> {
    parse_unpushed(&in_box_lines(name, UNPUSHED_SCRIPT)?)
}

/// The diff± badge for a fleet row: the shortstat the box itself wrote at its last turn end.
///
/// The box's own number, never the host's. Host-side git ran against whatever `dir` resolved to
/// here — for a clone-mode box that's a different checkout on a different branch — so it produced
/// a plausible wrong number for exactly the boxes the badge matters most for. Free, because the
/// box already wrote it to its own reports' `diff.json`; this runs on every fleet tick and must
/// never fork anything. Not the repo's store, where it was until SKEIN-1948: any box of the repo
/// can write that, so any of them could set this box's badge.
pub(crate) fn read_diffstat_file(name: &str) -> Option<DiffStat> {
    let path = crate::reports::report(Name::new(name)?.as_str(), crate::reports::DIFF);
    // Through `boxfile`, because this runs on every board poll and the box writes this directory:
    // a FIFO here parked a blocking-pool thread per poll per tab (SKEIN-1257).
    let s = crate::boxfile::read_text(&path, crate::boxfile::SIGNAL_CAP).ok()?;
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    let get = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let stat = DiffStat {
        files: get("files"),
        ins: get("ins"),
        del: get("del"),
    };
    (stat.files != 0 || stat.ins != 0 || stat.del != 0).then_some(stat)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::testutil::*;
    #[allow(unused_imports)]
    use std::{env, fs};

    // What a destroy would take (SKEIN-1313), run with real git in a scratch repo: commits on every
    // local branch that no remote-tracking ref has, and every path `git status` lists. Fails if the
    // count is of HEAD alone (the commit on `other` is missed: 2, not 3), if a pushed commit is
    // counted (4), if untracked files are left out (1 change, not 2), or if a directory git cannot
    // read answers "0 and 0" — nothing to lose — rather than nothing.
    #[test]
    fn a_box_counts_the_commits_no_remote_has_and_its_uncommitted_paths() {
        use std::process::Command;
        // Under the env lock although it sets nothing: every `git` here reads `GIT_DIR` and the
        // rest of git's environment, and a test in this binary points `GIT_DIR` elsewhere while it
        // holds the lock (SKEIN-1853).
        let _g = env_lock();
        let dir = tempdir();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&*dir)
                .args(args)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        let run = |at: &std::path::Path| {
            let out = Command::new("sh")
                .args(["-c", UNPUSHED_SCRIPT])
                .current_dir(at)
                .output()
                .expect("sh runs");
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        git(&["commit", "-q", "--allow-empty", "-m", "pushed"]);
        git(&["update-ref", "refs/remotes/origin/main", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        git(&["branch", "other", "origin/main"]);
        git(&["checkout", "-q", "other"]);
        git(&["commit", "-q", "--allow-empty", "-m", "on another branch"]);
        fs::write(dir.join("tracked.txt"), "one\n").unwrap();
        git(&["add", "tracked.txt"]);
        git(&["commit", "-q", "-m", "tracked"]);
        git(&["update-ref", "refs/remotes/origin/other", "HEAD"]);
        git(&["commit", "-q", "--allow-empty", "-m", "three"]);
        fs::write(dir.join("stashed.txt"), "set aside\n").unwrap();
        git(&["stash", "push", "-q", "--include-untracked"]);
        fs::write(dir.join("tracked.txt"), "edited\n").unwrap();
        fs::write(dir.join("new.txt"), "new\n").unwrap();

        let want = Some(Unpushed {
            commits: 3,
            changes: 2,
            stashes: 1,
        });
        assert_eq!(parse_unpushed(&run(&dir)), want);
        // The same checkout read from outside it, the way a stopped box's is (SKEIN-1596): the
        // same three numbers, or the person is told different things about one tree depending on
        // whether the box happens to be running.
        assert_eq!(parse_unpushed(&from_outside(&dir)), want);

        let not_git = tempdir();
        assert_eq!(run(&not_git), Vec::<String>::new());
        assert_eq!(from_outside(&not_git), Vec::<String>::new());
        assert_eq!(parse_unpushed(&[]), None);
        assert_eq!(parse_unpushed(&["x".into(), "1".into()]), None);
        assert_eq!(parse_unpushed(&["1".into(), "1".into()]), None);
    }

    /// **"Save to this Mac" bundles every branch no remote has, and the file opens with a bare
    /// `git clone`** (SKEIN-1658), asked inside a running box and read from a stopped one's
    /// checkout from outside it. Real git, a scratch repository: `main` has a commit past
    /// `origin/main`, `pushed` is exactly its remote, and `feature`, checked out, has a commit and a
    /// file no remote has.
    ///
    /// What would make this fail: a bundle of `HEAD` alone (`main` is missing from it), one that
    /// includes a pushed branch (`pushed` is in the clone), one cut at the remote with `--not
    /// --remotes` on the bundle itself (the clone refuses its prerequisites, and
    /// [`bundle_branches`] says `None`), the stopped box's scratch repository not reaching the
    /// box's objects (the bundle is empty or refused), `HEAD` left out (the clone checks nothing
    /// out, so `feature.txt` is not there), or a box with nothing to save answered with an empty
    /// file rather than a reason.
    #[test]
    fn a_save_bundles_each_branch_no_remote_has_and_the_file_clones_on_its_own() {
        use std::process::Command;
        // Under the env lock although it sets nothing: every `git` here reads `GIT_DIR` and the
        // rest of git's environment, and a test in this binary points `GIT_DIR` elsewhere while it
        // holds the lock (SKEIN-1853).
        let _g = env_lock();
        let dir = tempdir();
        let git = |at: &std::path::Path, args: &[&str]| -> String {
            let out = Command::new("git")
                .arg("-C")
                .arg(at)
                .args(args)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}: {out:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "user.email", "t@t"]);
        git(&dir, &["config", "user.name", "t"]);
        git(&dir, &["commit", "-q", "--allow-empty", "-m", "pushed"]);
        git(&dir, &["update-ref", "refs/remotes/origin/main", "main"]);
        git(&dir, &["branch", "pushed"]);
        git(
            &dir,
            &["update-ref", "refs/remotes/origin/pushed", "pushed"],
        );
        git(
            &dir,
            &["commit", "-q", "--allow-empty", "-m", "main, not pushed"],
        );
        git(&dir, &["checkout", "-q", "-b", "feature"]);
        fs::write(dir.join("feature.txt"), "only here\n").unwrap();
        git(&dir, &["add", "feature.txt"]);
        git(&dir, &["commit", "-q", "-m", "feature, not pushed"]);

        let run = |script: &str| {
            Command::new("sh")
                .args(["-c", script])
                .current_dir(&*dir)
                .output()
                .expect("sh runs")
        };
        let tree = dir.display().to_string();
        for (from, script) in [
            ("inside the box", bundle_script()),
            ("its checkout", checkout_bundle_script(&tree)),
        ] {
            let out = run(&script);
            assert!(out.status.success(), "{from}: {out:?}");
            assert_eq!(
                bundle_branches(&out.stdout),
                Some(vec!["feature".to_string(), "main".to_string()]),
                "{from}: the bundle does not hold exactly the two branches no remote has"
            );
            let at = tempdir();
            let file = at.join("saved.bundle");
            fs::write(&file, &out.stdout).unwrap();
            let clone = at.join("clone");
            let made = Command::new("git")
                .arg("clone")
                .arg("-q")
                .arg(&file)
                .arg(&clone)
                .output()
                .expect("git runs");
            assert!(
                made.status.success(),
                "{from}: git clone of the bundle: {made:?}"
            );
            assert_eq!(
                fs::read_to_string(clone.join("feature.txt"))
                    .ok()
                    .as_deref(),
                Some("only here\n"),
                "{from}: the clone did not check the saved branch out"
            );
            assert_eq!(
                git(&clone, &["log", "-1", "--format=%s", "origin/main"]),
                "main, not pushed",
                "{from}"
            );
            assert_eq!(
                git(
                    &clone,
                    &[
                        "for-each-ref",
                        "--format=%(refname)",
                        "refs/remotes/origin/"
                    ]
                )
                .lines()
                .filter(|r| *r != "refs/remotes/origin/HEAD")
                .collect::<Vec<_>>(),
                ["refs/remotes/origin/feature", "refs/remotes/origin/main"],
                "{from}: a branch every remote already has was saved, or one was left out"
            );
        }

        // Everything pushed: a reason, not an empty file.
        git(
            &dir,
            &["update-ref", "refs/remotes/origin/feature", "feature"],
        );
        git(&dir, &["update-ref", "refs/remotes/origin/main", "main"]);
        for script in [bundle_script(), checkout_bundle_script(&tree)] {
            let out = run(&script);
            assert!(!out.status.success(), "{out:?}");
            assert!(out.stdout.is_empty(), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("nothing to save"),
                "{out:?}"
            );
        }
    }

    /// What [`bundle_branches`] refuses: anything that is not a bundle, a bundle of no branch, and
    /// one that needs commits it does not carry. Fails if any of them is read as a file to hand
    /// the person, which would not open with `git clone`.
    #[test]
    fn only_a_bundle_that_opens_on_its_own_names_its_branches() {
        let sha = "6ebb32f2b0864b8195584ee25442799c7b5145a5";
        let whole = format!("# v2 git bundle\n{sha} HEAD\n{sha} refs/heads/a b\n\nPACK");
        assert_eq!(
            bundle_branches(whole.as_bytes()),
            Some(vec!["a b".to_string()])
        );
        let v3 = format!("# v3 git bundle\n@object-format=sha1\n{sha} refs/heads/x\n\nPACK");
        assert_eq!(bundle_branches(v3.as_bytes()), Some(vec!["x".to_string()]));
        for refused in [
            format!("# v2 git bundle\n-{sha} cut here\n{sha} refs/heads/a\n\nPACK"),
            format!("# v2 git bundle\n{sha} HEAD\n\nPACK"),
            format!("{sha} refs/heads/a\n\nPACK"),
            "every branch in it is already on a remote".to_string(),
            String::new(),
        ] {
            assert_eq!(bundle_branches(refused.as_bytes()), None, "{refused:?}");
        }
    }

    /// [`checkout_unpushed_script`] run with `sh`, as the fleet side runs it, its stdout's lines.
    fn from_outside(tree: &std::path::Path) -> Vec<String> {
        let out = std::process::Command::new("sh")
            .args(["-c", &checkout_unpushed_script(&tree.display().to_string())])
            .output()
            .expect("sh runs");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// **Reading a stopped box's checkout from outside runs none of the box's git config**
    /// (SKEIN-1596, under SKEIN-1252's rule). The box wrote a `core.fsmonitor` and a clean filter
    /// that `.gitattributes` names on every file, and edited a tracked file without changing its
    /// size, so `git status` has to hash it — through the filter, if the box's config is read.
    ///
    /// What would make this fail: the script pointing git at the box's own `.git` (each program
    /// then leaves its marker — checked below, by running the in-box script on the same tree,
    /// which is the proof the fixture would catch it), or a stash, a branch or the edit read as
    /// nothing because the scratch repository did not get the refs or the index.
    #[test]
    fn a_checkout_read_from_outside_its_box_runs_none_of_the_box_s_git_config() {
        use std::process::Command;
        // Under the env lock although it sets nothing: every `git` here reads `GIT_DIR` and the
        // rest of git's environment, and a test in this binary points `GIT_DIR` elsewhere while it
        // holds the lock (SKEIN-1853).
        let _g = env_lock();
        let dir = tempdir();
        let marks = tempdir();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&*dir)
                .args(args)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        fs::write(dir.join("tracked.txt"), "aaa\n").unwrap();
        git(&["add", "tracked.txt"]);
        git(&["commit", "-q", "-m", "one"]);
        let mark = |what: &str| {
            format!(
                "touch {}",
                sh_quote(&marks.join(what).display().to_string())
            )
        };
        git(&["config", "core.fsmonitor", &mark("fsmonitor")]);
        git(&[
            "config",
            "filter.box.clean",
            &format!("{}; cat", mark("filter")),
        ]);
        git(&["config", "filter.box.process", &mark("process")]);
        fs::write(dir.join(".gitattributes"), "* filter=box\n").unwrap();
        // Same size, later mtime: only hashing the file can tell it changed.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        fs::write(dir.join("tracked.txt"), "bbb\n").unwrap();

        let said = from_outside(&dir);
        let ran: Vec<_> = fs::read_dir(&*marks)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(
            ran.is_empty(),
            "the box's own git config ran from outside it: {ran:?}"
        );

        assert_eq!(
            parse_unpushed(&said),
            Some(Unpushed {
                commits: 1,
                changes: 2,
                stashes: 0,
            }),
            "the edit and .gitattributes are the two changes, and `main` the one commit no remote has"
        );
        // Non-vacuity: the same tree read the box's way runs its config, so the fixture above
        // would catch a script that read it.
        Command::new("sh")
            .args(["-c", UNPUSHED_SCRIPT])
            .current_dir(&*dir)
            .output()
            .expect("sh runs");
        assert!(
            fs::read_dir(&*marks).unwrap().flatten().next().is_some(),
            "the box's config never runs even in the box, so this test proves nothing"
        );
    }

    // The board reads the box's `diff.json` report on every poll, and the box writes that directory.
    // Fails if the read opens the path plainly again: with no writer, the FIFO open waits for ever
    // and `within` fails after five seconds.
    #[test]
    fn a_fifo_where_the_diff_badge_is_read_is_no_badge_rather_than_a_hang() {
        let _g = env_lock();
        let dir = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_REGISTRY", dir.join("sandboxes.json"))
            .unset("SKEIN_SHARED");
        fs::write(
            dir.join("sandboxes.json"),
            r#"{"fifo-box":{"branch":"b","dir":"/nope","lastSeen":"","status":""}}"#,
        )
        .unwrap();
        fs::create_dir_all(crate::reports::box_reports_dir("fifo-box")).unwrap();
        let fifo = crate::reports::report("fifo-box", crate::reports::DIFF);
        crate::boxfile::plant_fifo(&fifo);
        let stat =
            crate::boxfile::within(&fifo, "the diff badge", || read_diffstat_file("fifo-box"));
        assert_eq!(stat, None);
    }
}
