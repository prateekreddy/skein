//! What a box changed on its branch, measured against the **remote** base.
//!
//! Computed inside the box, because that is where the box's checkout is: host-side git answered
//! from `~/.skein/repos/<id>/work`, which for a clone-mode box is a different checkout on a
//! different branch — a confidently wrong answer that looked exactly like a right one.

use crate::answer::Answer;
use crate::place::located;
use crate::registry::{locate_registry, store_for_box};
use crate::sbx::{box_liveness, Liveness};
use crate::util::valid_name;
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

/// Read the full branch-vs-base patch a box wrote to `<store>/diffs/<name>.patch`.
/// (Boxes report their own diff because `sbx run` can't exec an arbitrary command in them.)
/// A branch-vs-base patch and the ref it was measured from. Wrapped in an [`Answer`] by
/// [`box_diff`], which is where "which tree is this?" gets answered.
#[derive(Debug, Clone, Serialize)]
pub struct Diff {
    pub patch: String,
    /// The ref the diff starts from — `origin/main`, or `HEAD` when no base ref resolves (in
    /// which case the patch is uncommitted work only). Shown, because a diff whose base you
    /// can't see is a number you can't act on.
    pub base: String,
}

const DIFF_BASE_MARK: &str = "SKEIN_DIFF_BASE ";

pub(crate) const DIFF_CAP: usize = 2_000_000;

/// The most of a stored patch skein reads back. The box caps what it shows at [`DIFF_CAP`]; the file
/// it writes is its own, so this is a bound on what a poll holds rather than a measure of a diff.
const PATCH_READ_CAP: u64 = 64 << 20;

/// The base-ref ladder, most specific first: the configured base branch on the remote, then the
/// usual remote defaults, then their local counterparts as a last resort for a repo with no remote.
///
/// Remote-first is the point. The old host-side path measured against whatever the *host clone*
/// had checked out, which for a clone-mode box is a different branch of a different checkout —
/// a wrong answer that looked exactly like a right one.
pub(crate) fn diff_base_refs(repo: Option<&crate::repos::Repo>) -> Vec<String> {
    let mut refs = Vec::new();
    // The repo's own base (`Repo::base_branch`); a box of no registered repo has none.
    let configured = repo
        .map(|r| r.base_branch.trim().to_string())
        .unwrap_or_default();
    if !configured.is_empty() {
        refs.push(format!("origin/{configured}"));
    }
    for r in ["origin/main", "origin/master", "main", "master"] {
        if !refs.iter().any(|x| x == r) {
            refs.push(r.to_string());
        }
    }
    refs
}

/// Shell that resolves the base inside the box and leaves it in `$base` (empty when no ref
/// resolves) and the start of the branch range in `$range` (`HEAD` when there is no common ancestor,
/// so the answer is uncommitted work rather than an unrelated-history diff). Shared by every
/// question skein asks of a box's git, so the diff pane, the takeover brief's file list and its
/// commits agree about what "the branch" means.
///
/// The branch the box was cloned from, which the clone records as `skein.base`, is tried before
/// `refs` — the same first rung `box-diff.sh` uses, so the pane skein asks for and the diff the box
/// stores measure against the same base (SKEIN-1283).
fn base_script(refs: &[String]) -> String {
    let list = refs
        .iter()
        .map(|r| sh_quote(r))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "root=\"$(git rev-parse --show-toplevel 2>/dev/null || pwd)\"; cd \"$root\" || exit 1; \
         rec=\"$(git config --get skein.base 2>/dev/null)\"; \
         base=''; for ref in ${{rec:+\"origin/$rec\"}} {list}; do \
           if git rev-parse --verify -q \"$ref\" >/dev/null 2>&1; then base=\"$ref\"; break; fi; \
         done; \
         range=HEAD; \
         if [ -n \"$base\" ]; then mb=\"$(git merge-base HEAD \"$base\" 2>/dev/null || true)\"; \
           [ -n \"$mb\" ] && range=\"$mb\"; fi; "
    )
}

/// Shell that resolves the base inside the box and emits the patch, base first.
pub(crate) fn diff_script(refs: &[String]) -> String {
    format!(
        "{}printf '{DIFF_BASE_MARK}%s\\n' \"${{base:-HEAD}}\"; \
         git diff \"$range\" 2>/dev/null | head -c {DIFF_CAP}",
        base_script(refs)
    )
}

/// Shell that resolves the base inside the box and lists the files changed since it, one a line.
pub(crate) fn names_script(refs: &[String]) -> String {
    format!(
        "{}git diff --name-only \"$range\" 2>/dev/null",
        base_script(refs)
    )
}

/// Shell that resolves the base inside the box and lists the branch's commit subjects, newest
/// first. With no base the range is `HEAD..HEAD`, which is no commits rather than all of them.
pub(crate) fn commits_script(refs: &[String]) -> String {
    format!(
        "{}git log --format=%s -n 20 \"$range..HEAD\" 2>/dev/null",
        base_script(refs)
    )
}

/// Run one of the scripts above inside `name`'s own namespace, and only while it is running.
///
/// **Never against the box's tree from here.** The tree and its `.git` are the box's to write, and
/// skein-server runs as the same user as every box, so git run on that tree from outside the box
/// runs the box's own config with the server's reach: `core.fsmonitor` on `git diff`, and a
/// `filter.<x>.clean` that `.gitattributes` names on anything that refreshes the index. No `-c`
/// override covers the filters, whose names the box chooses. Inside the box the same config runs
/// with the box's own reach, which it already had (SKEIN-1252).
fn in_box_lines(name: &str, script: &str) -> Option<Vec<String>> {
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

/// [`in_box_lines`] for the branch's commit subjects — the takeover brief's and the session tab's
/// fallback when the box has not yet written its own `.commits` file.
pub(crate) fn in_box_commits(name: &str) -> Option<Vec<String>> {
    let refs = diff_base_refs(crate::repos::repo_for_box(name).as_ref());
    in_box_lines(name, &commits_script(&refs))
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
pub fn box_unpushed(name: &str) -> Option<Unpushed> {
    if !valid_name(name) {
        return None;
    }
    parse_unpushed(&in_box_lines(name, UNPUSHED_SCRIPT)?)
}

/// Split the box's answer into (base, patch). A patch line can say anything, so only the *first*
/// line is ever read as the marker.
pub(crate) fn split_diff(raw: &str) -> (String, String) {
    match raw.split_once('\n') {
        Some((first, rest)) if first.starts_with(DIFF_BASE_MARK) => (
            first[DIFF_BASE_MARK.len()..].trim().to_string(),
            rest.to_string(),
        ),
        _ => ("HEAD".into(), raw.to_string()),
    }
}

/// The branch-vs-base patch for a box.
///
/// Computed **inside the box**, because that is where the box's checkout is. Host-side git was
/// answering from `~/.skein/repos/<id>/work` — a different clone on a different branch — which is
/// silently wrong for every clone-mode box and empty for one whose host clone has no working tree.
/// On demand only, never per tick: it forks a git inside a sandbox.
pub fn box_diff(name: &str) -> Option<Answer<Diff>> {
    if !valid_name(name) {
        return None;
    }
    if box_liveness(name) == Some(Liveness::Running) {
        let refs = diff_base_refs(crate::repos::repo_for_box(name).as_ref());
        if let Ok(raw) = located(name).and_then(|p| p.exec(&diff_script(&refs), DIFF_TIMEOUT)) {
            let (base, mut patch) = split_diff(&raw);
            if patch.len() > DIFF_CAP {
                // Not `String::truncate`: it panics on a byte index inside a character, and a diff
                // is the likeliest place to meet one — any non-ASCII line the cap happens to land in.
                patch = clip_bytes(&patch, DIFF_CAP).to_string();
                patch.push_str("\n\n# … diff truncated by skein (too large to render) …\n");
            }
            // `Place::exec`, which for a placed box is an
            // `nsenter` into its namespace — §2.3's `enter`, and the reason this is on-demand only.
            return Some(Answer::from_box(
                Diff { patch, base },
                crate::source::Source::Enter,
            ));
        }
    }
    // The box can't be asked — fall back to what it wrote at its last turn end, and say so, so a
    // stale patch is never mistaken for the current tree.
    let path = store_for_box(name)?
        .join("diffs")
        .join(format!("{name}.patch"));
    let patch = crate::boxfile::read_text(&path, PATCH_READ_CAP).ok()?;
    // *When* it was written is the whole question for a stored answer: "at its last turn end" is
    // reassuring if that was a minute ago and misleading if it was yesterday.
    let written = file_ago(&path).unwrap_or_default();
    (!patch.trim().is_empty()).then(|| {
        Answer::from_store(
            Diff {
                patch,
                base: String::new(),
            },
            "the box isn't running — this is the patch it wrote at its last turn end",
        )
        .at(written)
    })
}

const DIFF_TIMEOUT: Duration = Duration::from_secs(30);

/// The diff± badge for a fleet row: the shortstat the box itself wrote at its last turn end.
///
/// The box's own number, never the host's. Host-side git ran against whatever `dir` resolved to
/// here — for a clone-mode box that's a different checkout on a different branch — so it produced
/// a plausible wrong number for exactly the boxes the badge matters most for. Free, because the
/// box already wrote it to `<store>/diffs/<name>.json`; this runs on every fleet tick and must
/// never fork anything.
pub(crate) fn read_diffstat_file(name: &str) -> Option<DiffStat> {
    let path = store_for_box(name)?
        .join("diffs")
        .join(format!("{name}.json"));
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

/// The files a box changed on its branch: asked of the box itself while it runs, else parsed from
/// the patch it reported at its last turn end. Feeds the takeover brief, which is the only thing
/// that still needs a file list. Never `git` against the box's tree from here — see
/// [`in_box_lines`].
pub fn changed_files(name: &str) -> Vec<String> {
    if !valid_name(name) {
        return vec![];
    }
    let refs = diff_base_refs(crate::repos::repo_for_box(name).as_ref());
    if let Some(files) = in_box_lines(name, &names_script(&refs)) {
        return files;
    }
    // clone-mode fallback: pull the file list out of the patch the box reported.
    let mut files = Vec::new();
    if let Some(reg) = locate_registry()
        .ok()
        .and_then(|r| r.parent().map(|p| p.to_path_buf()))
    {
        let path = reg.join("diffs").join(format!("{name}.patch"));
        if let Ok(patch) = crate::boxfile::read_text(&path, PATCH_READ_CAP) {
            for line in patch.lines() {
                if let Some(rest) = line.strip_prefix("+++ b/") {
                    let f = rest.trim();
                    if !f.is_empty() && f != "/dev/null" {
                        files.push(f.to_string());
                    }
                }
            }
        }
    }
    files.sort();
    files.dedup();
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::testutil::*;
    #[allow(unused_imports)]
    use std::{env, fs};

    // A diff is only meaningful against a base you can name, and the base has to be the REMOTE
    // branch — measuring against a local ref is how the old host-side path produced a confident
    // wrong answer for every clone-mode box.
    #[test]
    fn the_diff_base_ladder_prefers_the_configured_remote_branch() {
        let repo = |base: &str| crate::repos::Repo {
            base_branch: base.into(),
            ..Default::default()
        };
        assert_eq!(
            diff_base_refs(None),
            ["origin/main", "origin/master", "main", "master"],
            "remote refs first; the local ones are a last resort for a repo with no remote"
        );
        assert_eq!(
            diff_base_refs(Some(&repo(""))),
            diff_base_refs(None),
            "a repo that names no base is the remote defaults"
        );
        assert_eq!(
            diff_base_refs(Some(&repo("develop")))
                .first()
                .map(String::as_str),
            Some("origin/develop"),
            "a repo whose base branch is `develop` must not be diffed against main"
        );
        assert_eq!(
            diff_base_refs(Some(&repo("main"))),
            ["origin/main", "origin/master", "main", "master"],
            "configuring the default must not duplicate it in the ladder"
        );
        // The script names every ref it will try, so a base that never resolves is visible in the
        // command rather than being silently swallowed into `HEAD`.
        let script = diff_script(&diff_base_refs(None));
        assert!(script.contains("origin/main"), "{script}");
        assert!(script.contains("merge-base"), "{script}");
        assert!(
            script.contains("show-toplevel"),
            "the diff runs at the box's repo root, not wherever the shell landed: {script}"
        );
    }

    // The box answers with the base on the first line and the patch after it. A patch can contain
    // anything — including that marker — so only the first line may ever be read as one.
    #[test]
    fn the_base_is_read_from_the_first_line_and_only_the_first_line() {
        let (base, patch) = split_diff("SKEIN_DIFF_BASE origin/main\ndiff --git a/x b/x\n+ok\n");
        assert_eq!(base, "origin/main");
        assert_eq!(patch, "diff --git a/x b/x\n+ok\n");
        // A patch that quotes the marker must not move the base.
        let (base, patch) = split_diff("SKEIN_DIFF_BASE HEAD\n+SKEIN_DIFF_BASE origin/evil\n");
        assert_eq!(base, "HEAD");
        assert!(patch.contains("origin/evil"), "kept in the patch, not read");
        // No marker at all (an old box, or a shell that died early) is a patch with an unknown
        // base — reported as HEAD rather than guessed at.
        let (base, patch) = split_diff("diff --git a/x b/x\n");
        assert_eq!(base, "HEAD");
        assert_eq!(patch, "diff --git a/x b/x\n");
        assert_eq!(split_diff("").0, "HEAD");
    }

    // What a destroy would take (SKEIN-1313), run with real git in a scratch repo: commits on every
    // local branch that no remote-tracking ref has, and every path `git status` lists. Fails if the
    // count is of HEAD alone (the commit on `other` is missed: 2, not 3), if a pushed commit is
    // counted (4), if untracked files are left out (1 change, not 2), or if a directory git cannot
    // read answers "0 and 0" — nothing to lose — rather than nothing.
    #[test]
    fn a_box_counts_the_commits_no_remote_has_and_its_uncommitted_paths() {
        use std::process::Command;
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

    // The scripts the box runs for the takeover brief, run here with real git in a scratch repo:
    // the file list must hold both the branch's commits and its uncommitted edits, and the commits
    // must be the branch's only. Fails if `$range` stops being the merge-base (a diff against `HEAD`
    // loses `b.txt`; a log of all of `HEAD` gains "on main").
    #[test]
    fn the_box_lists_its_branch_files_and_commits_against_the_base() {
        use std::process::Command;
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
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@t"]);
        git(&["config", "user.name", "t"]);
        fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "on main"]);
        git(&["checkout", "-q", "-b", "feat"]);
        fs::write(dir.join("b.txt"), "two\n").unwrap();
        git(&["add", "b.txt"]);
        git(&["commit", "-q", "-m", "on the branch"]);
        fs::write(dir.join("a.txt"), "one, edited\n").unwrap();

        let run = |script: String| {
            let out = Command::new("sh")
                .args(["-c", &script])
                .current_dir(&*dir)
                .output()
                .expect("sh runs");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let refs = diff_base_refs(None);
        let names = run(names_script(&refs));
        assert_eq!(names.lines().collect::<Vec<_>>(), ["a.txt", "b.txt"]);
        let commits = run(commits_script(&refs));
        assert_eq!(commits.lines().collect::<Vec<_>>(), ["on the branch"]);

        // A box cloned from a base that is neither `main` nor `master` records it, and the host's
        // questions use it first, as the box's own `box-diff.sh` does (SKEIN-1283): measured
        // against `main` the branch would also own "on develop" and `c.txt`.
        git(&["checkout", "-q", "-b", "develop", "main"]);
        fs::write(dir.join("c.txt"), "three\n").unwrap();
        git(&["add", "c.txt"]);
        git(&["commit", "-q", "-m", "on develop"]);
        git(&["update-ref", "refs/remotes/origin/develop", "develop"]);
        git(&["checkout", "-q", "-b", "feat2"]);
        fs::write(dir.join("d.txt"), "four\n").unwrap();
        git(&["add", "d.txt"]);
        git(&["commit", "-q", "-m", "on feat2"]);
        git(&["config", "skein.base", "develop"]);
        // `a.txt` is still the uncommitted edit from above, carried across the checkouts.
        assert_eq!(
            run(names_script(&refs)).lines().collect::<Vec<_>>(),
            ["a.txt", "d.txt"]
        );
        assert_eq!(
            run(commits_script(&refs)).lines().collect::<Vec<_>>(),
            ["on feat2"]
        );
    }

    #[test]
    fn a_boxs_changed_files_are_read_from_the_patch_it_reported() {
        let _g = env_lock();
        let dir = tempdir();
        // `changed_files` looks the box up through `repos.json` before it falls back to the patch,
        // so it resolves `config::skein_home` — which refuses an unpinned test rather than
        // answering with the real `~/.skein` (SKEIN-626). Unpinned it read the owner's live
        // `~/.skein/repos.json`, and it only ever passed because a neighbour had left the variable
        // set. An empty home is the right fixture: the repo lookup must miss, or the patch fallback
        // this test is about is never reached.
        env::set_var("SKEIN_HOME", &dir);
        // `changed_files` asks whether the box is running before anything else, which reads the
        // fleet's placement records and `sbx ls`: both pinned to nothing here.
        let mut pins = env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_LS_CMD", "false");
        let reg = dir.join("sandboxes.json");
        // dirs aren't git repos here → changed_files falls back to parsing the reported patches
        fs::write(
            &reg,
            r#"{"box-a":{"branch":"a","dir":"/nope-a","lastSeen":"","status":""},
               "box-b":{"branch":"b","dir":"/nope-b","lastSeen":"","status":""}}"#,
        )
        .unwrap();
        fs::create_dir_all(dir.join("diffs")).unwrap();
        fs::write(
            dir.join("diffs").join("box-a.patch"),
            "+++ b/src/shared.rs\n+++ b/src/only_a.rs\n",
        )
        .unwrap();
        fs::write(
            dir.join("diffs").join("box-b.patch"),
            "+++ b/src/shared.rs\n+++ b/src/only_b.rs\n",
        )
        .unwrap();
        env::set_var("SKEIN_REGISTRY", &reg);
        env::remove_var("SKEIN_SHARED");

        assert_eq!(
            changed_files("box-a"),
            vec!["src/only_a.rs", "src/shared.rs"]
        );
        assert_eq!(
            changed_files("box-b"),
            vec!["src/only_b.rs", "src/shared.rs"]
        );
        env::remove_var("SKEIN_REGISTRY");
        env::remove_var("SKEIN_HOME");
    }

    // The board reads `<store>/diffs/<name>.json` on every poll, and the box writes that directory.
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
        fs::create_dir_all(dir.join("diffs")).unwrap();
        let fifo = dir.join("diffs").join("fifo-box.json");
        crate::boxfile::plant_fifo(&fifo);
        let stat =
            crate::boxfile::within(&fifo, "the diff badge", || read_diffstat_file("fifo-box"));
        assert_eq!(stat, None);
    }
}
