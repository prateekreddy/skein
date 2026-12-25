//! Browsing a box's workspace from the cockpit.
//!
//! Reads **the box's own tree** over `sbx exec`, with the path resolved and escape-guarded inside
//! the box rather than here — a symlink pointing out is refused where it can actually be followed.
//! The host clone is a labelled fallback for a box that cannot be asked, never a silent substitute:
//! for a clone-mode box the two are different checkouts on different branches.

use crate::answer::Answer;
use crate::place::located;
use crate::sbx::lookup_dir;
use crate::sbx::{box_liveness, not_up, Liveness, NotUp};
use crate::util::valid_name;
use crate::util::*;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One entry in a workspace directory listing.
#[derive(Debug, Serialize)]
pub struct FileEntry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
}

/// A workspace directory listing. `path` is the normalized workspace-relative dir ("" = root).
#[derive(Debug, Serialize)]
pub struct FileListing {
    pub path: String,
    pub entries: Vec<FileEntry>,
    /// For a listing of the whole box, where its HOME and its checkout are, as paths under the
    /// box's `/` — the two places a person opening a box's files usually wants. Asked of the box,
    /// because neither is knowable from the host: a box's HOME is its private one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub places: Option<BoxPlaces>,
}

/// Where a box keeps its HOME and its checkout, relative to its own `/`.
#[derive(Debug, Serialize, PartialEq)]
pub struct BoxPlaces {
    pub home: String,
    pub checkout: String,
}

/// What a listing or a read is relative to.
///
/// `Checkout` is the box's repository checkout, the tree the Files tab always showed. `Box` is the
/// box's whole filesystem as the box sees it (SKEIN-1593): its `/`, read inside its own namespace,
/// so the cockpit can never show more than the box itself can. There is no host copy of that tree
/// to fall back to, so a `Box` read of a box that cannot be asked is a refusal, never a substitute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Checkout,
    Box,
}

impl Scope {
    /// The route's `?scope=` word: `box` for the whole box, anything else the checkout.
    pub fn from_query(word: Option<&str>) -> Scope {
        if word == Some("box") {
            Scope::Box
        } else {
            Scope::Checkout
        }
    }

    /// The guest shell's `root=` assignment. For the whole box it is empty, so `"$root/$rel"` is
    /// `/<rel>` and the containment `case` below reads `""|/*`: every absolute path, which is every
    /// path `realpath` can return. The guard then still decides the one thing left to decide, that
    /// `rel` resolved at all.
    fn root(self) -> &'static str {
        match self {
            Scope::Checkout => "root=\"$(git rev-parse --show-toplevel 2>/dev/null || pwd)\"",
            Scope::Box => "root=\"\"",
        }
    }
}

/// Cap on file bytes served to the cockpit — larger than any doc/source file a human reads,
/// small enough that a stray binary can't balloon a response. The UI shows a truncation notice.
pub const FILE_READ_CAP: usize = 2 * 1024 * 1024;

/// Is this workspace-relative path one that cannot be one, by inspection alone?
///
/// The cheap half of confinement, and it was on only one of the two paths. The host reader had it
/// inline; the reader that asks the **box** had nothing at all before the request left this
/// process, and leaned entirely on the `realpath` + prefix guard [`guest_fs_preamble_in`] emits. That
/// is the guard that catches what inspection cannot — a symlink inside the tree pointing out of it
/// — and it is the right place for that. It is the wrong place to be the *only* place, because it
/// runs inside a box and its verdict comes back as a string.
///
/// A NUL is refused for a different reason than the other two: it cannot escape anything, it
/// truncates. The script becomes an argv element eventually, and a value that ends the C string
/// early would leave a command that is not the one anybody read here.
pub(crate) fn path_leaves_the_workspace(rel: &str) -> bool {
    rel.starts_with('/') || rel.split('/').any(|c| c == "..") || rel.contains('\0')
}

/// Resolve `rel` safely inside a box's workspace. Rejects absolute paths and `..` components up
/// front, then canonicalizes and re-checks containment so a symlink inside the tree can't escape
/// it either. Returns (workspace_root, resolved_target).
pub(crate) fn resolve_in_workspace(name: &str, rel: &str) -> Result<(PathBuf, PathBuf), String> {
    if !valid_name(name) {
        return Err(crate::util::box_name_refusal(name));
    }
    let dir = lookup_dir(name).ok_or_else(|| format!("no workspace known for {name}"))?;
    let root = PathBuf::from(expand_tilde(&dir))
        .canonicalize()
        .map_err(|e| format!("workspace unavailable: {e}"))?;
    if path_leaves_the_workspace(rel) {
        return Err("invalid path".into());
    }
    let target = root
        .join(rel)
        .canonicalize()
        .map_err(|_| format!("not found: {rel}"))?;
    if !target.starts_with(&root) {
        return Err("path escapes the workspace".into());
    }
    Ok((root, target))
}

/// What is at `target`, opened to read, and only if it is under `root` ([`crate::boxfile::inside`]).
fn open_inside(root: &Path, target: &Path) -> Result<fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(target)
        .and_then(|file| crate::boxfile::inside(root, file))
        .map_err(|e| e.to_string())
}

// Reading the box itself, not the host clone. A clone-mode box works on its OWN copy of the repo:
// the host-side `dir` is a different checkout, usually on a different branch, and for a repo whose
// host clone never got a working tree it is empty — which is exactly how "the Files tab shows
// nothing" happened while the agent had a full tree three feet away. So: read the box when the box
// is up, fall back to the host clone when it isn't, and always say which one you got.

/// The guest half of a file operation: resolve `rel` against the box's repo root, refuse anything
/// that escapes it (`realpath` first, then a prefix check — a symlink out is the case that matters),
/// and emit a `SKEIN_FS` status line the host parses.
///
/// **`rel` is bound to a variable, and that is load-bearing.** It used to be spliced straight into
/// `"$root/{rel}"` with `sh_quote(rel).trim_matches('\'')` — quoted and then unquoted, inside
/// double quotes, where `$(…)` and a backtick expand and a `"` ends the word. The guard below is
/// not what stopped that and could not have been: the splice is on the `target=` line, which the
/// shell runs *first*, so the payload had already run by the time the `case` was reached and the
/// verdict it then reported was beside the point. A guard that only ever reads a value the shell
/// has finished acting on is a guard over nothing.
///
/// Bound instead, so `rel='…'` is an assignment of literal bytes and `"$root/$rel"` is a
/// parameter expansion — a shell expands the *result* of one no further, so nothing in `rel` can
/// be a command, a word break, or an end quote. The `case` guard then decides what it was written
/// to decide: whether the path, whatever it says, lands inside the root.
///
/// `scope` says what the root is: the checkout, or the whole box (see [`Scope::root`]).
pub(crate) fn guest_fs_preamble_in(scope: Scope, rel: &str) -> String {
    format!(
        "{}; rel={}; \
         target=\"$(realpath -m \"$root/$rel\" 2>/dev/null)\"; \
         case \"$target\" in \"$root\"|\"$root\"/*) ;; *) echo 'SKEIN_FS ESCAPE'; exit 0 ;; esac; ",
        scope.root(),
        sh_quote(rel)
    )
}

/// One `SKEIN_FS <word> …` status line, then the payload.
pub(crate) fn split_guest_fs(raw: &str) -> Result<(String, String), String> {
    let (head, body) = raw.split_once('\n').unwrap_or((raw.trim_end(), ""));
    let rest = head
        .trim()
        .strip_prefix("SKEIN_FS ")
        .ok_or("the box did not answer with a listing")?;
    match rest.split_once(' ').unwrap_or((rest, "")) {
        ("OK", detail) => Ok((detail.to_string(), body.to_string())),
        ("ESCAPE", _) => Err("path escapes the workspace".into()),
        // Each is the path changing under a listing the page already drew — the agent deleted or
        // replaced it — so the step is to read the folder again (SKEIN-752).
        ("NOTDIR", _) => Err(
            "not a directory: nothing is there now, or it is a file. Open the folder above it again \
             to see what is"
                .into(),
        ),
        ("NOTFILE", _) => Err(
            "not a file: nothing is there now, or it is a folder. Open its folder again to see what is"
                .into(),
        ),
        (other, _) => Err(format!("the box could not read that ({other})")),
    }
}

/// Parse `find -printf '%y\t%s\t%f\n'` output into entries. `%y` is the type of the entry itself and
/// `%Y` the type after following a symlink; we ask for both so a linked directory reads as one while
/// a link pointing nowhere still appears instead of vanishing.
pub(crate) fn parse_guest_listing(body: &str) -> Vec<FileEntry> {
    body.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\t');
            let own = parts.next()?;
            let followed = parts.next()?;
            let size: u64 = parts.next()?.parse().unwrap_or(0);
            let name = parts.next()?.to_string();
            (name != ".git" && !name.is_empty()).then_some(FileEntry {
                name,
                dir: followed == "d" || (followed.is_empty() && own == "d"),
                size,
            })
        })
        .collect()
}

pub(crate) fn sort_entries(entries: &mut [FileEntry]) {
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// List a directory inside the box itself. `Err` when the box can't be asked — the caller then
/// falls back to the host clone rather than showing nothing.
pub(crate) fn list_files_in_box(name: &Name, rel: &str) -> Result<FileListing, String> {
    list_files_in_box_in(Scope::Checkout, name, rel)
}

/// [`list_files_in_box`] relative to `scope`'s root. A whole-box listing also says where the box's
/// HOME and checkout are, on its status line: `$HOME` and the checkout are the box's own answers,
/// read in the same crossing as the listing.
pub(crate) fn list_files_in_box_in(
    scope: Scope,
    name: &Name,
    rel: &str,
) -> Result<FileListing, String> {
    let raw = located(name)?.exec(&listing_script(scope, rel), Duration::from_secs(20))?;
    listing_from_guest(scope, rel, &raw)
}

/// The guest script for one listing.
pub(crate) fn listing_script(scope: Scope, rel: &str) -> String {
    let ok = match scope {
        Scope::Checkout => "printf 'SKEIN_FS OK\\n'".to_string(),
        Scope::Box => "printf 'SKEIN_FS OK %s\\t%s\\n' \"$HOME\" \
             \"$(git rev-parse --show-toplevel 2>/dev/null || pwd)\""
            .to_string(),
    };
    format!(
        "{}[ -d \"$target\" ] || {{ echo 'SKEIN_FS NOTDIR'; exit 0; }}; {ok}; \
         find \"$target\" -maxdepth 1 -mindepth 1 -printf '%y\\t%Y\\t%s\\t%f\\n' 2>/dev/null",
        guest_fs_preamble_in(scope, rel)
    )
}

/// What the guest's answer to [`listing_script`] says, as a listing.
pub(crate) fn listing_from_guest(
    scope: Scope,
    rel: &str,
    raw: &str,
) -> Result<FileListing, String> {
    let (detail, body) = split_guest_fs(raw)?;
    let mut entries = parse_guest_listing(&body);
    sort_entries(&mut entries);
    // Under the box's `/`, so the page can open them with the same `path` it sends for anything
    // else in the whole-box tree.
    let places = (scope == Scope::Box).then(|| {
        let (home, checkout) = detail.split_once('\t').unwrap_or((detail.as_str(), ""));
        let under_root = |p: &str| p.trim().trim_start_matches('/').to_string();
        BoxPlaces {
            home: under_root(home),
            checkout: under_root(checkout),
        }
    });
    Ok(FileListing {
        path: rel.trim_matches('/').to_string(),
        entries,
        places,
    })
}

/// Read a file inside the box. The status line comes first as text, the file's raw bytes after it.
pub(crate) fn read_file_in_box(name: &Name, rel: &str) -> Result<(Vec<u8>, bool), String> {
    read_file_in_box_in(Scope::Checkout, name, rel)
}

/// [`read_file_in_box`] relative to `scope`'s root.
pub(crate) fn read_file_in_box_in(
    scope: Scope,
    name: &Name,
    rel: &str,
) -> Result<(Vec<u8>, bool), String> {
    let script = format!(
        "{}[ -f \"$target\" ] || {{ echo 'SKEIN_FS NOTFILE'; exit 0; }}; \
         printf 'SKEIN_FS OK %s\\n' \"$(wc -c <\"$target\")\"; \
         head -c {} \"$target\"",
        guest_fs_preamble_in(scope, rel),
        FILE_READ_CAP
    );
    // `bytes`, not `exec`: images and PDFs come through here, and a lossy UTF-8 conversion would
    // silently corrupt every one of them.
    let raw = located(name)?.bytes(&script, Duration::from_secs(30))?;
    let split = raw.iter().position(|b| *b == b'\n').unwrap_or(raw.len());
    let header = String::from_utf8_lossy(&raw[..split]).into_owned();
    let (size, _) = split_guest_fs(&header)?;
    let bytes = raw.get(split + 1..).unwrap_or(&[]).to_vec();
    let truncated = size.trim().parse::<usize>().unwrap_or(0) > FILE_READ_CAP;
    Ok((bytes, truncated))
}

/// List a directory inside a box's workspace — dirs first, then files, both case-insensitively
/// alphabetical. `.git` is omitted (never what a doc-reading dev wants and enormous); other
/// dotfiles show, because .env/.github/.claude are exactly the things people check.
pub(crate) fn list_host_files(name: &str, rel: &str) -> Result<FileListing, String> {
    let (root, dir) = resolve_in_workspace(name, rel)?;
    if !dir.is_dir() {
        return Err("not a directory".into());
    }
    crate::boxfile::between("listing", &dir);
    let held = open_inside(&root, &dir)?;
    let mut entries: Vec<FileEntry> = fs::read_dir(crate::boxfile::by_descriptor(&held))
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name() != ".git")
        .filter_map(|e| {
            // follow symlinks for the type: a linked directory (skein's own `.claude` store link is
            // one) must read as a directory, not as a few-byte "file". A broken link falls back to
            // the link's own metadata so it still appears rather than vanishing.
            let md = fs::metadata(e.path()).or_else(|_| e.metadata()).ok()?;
            Some(FileEntry {
                name: e.file_name().to_string_lossy().into_owned(),
                dir: md.is_dir(),
                size: md.len(),
            })
        })
        .collect();
    entries.sort_by(|a, b| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    let path = dir
        .strip_prefix(&root)
        .unwrap_or(Path::new(""))
        .to_string_lossy()
        .into_owned();
    Ok(FileListing {
        path,
        entries,
        places: None,
    })
}

/// Read a file from the box's HOST-side clone, capped at FILE_READ_CAP. Returns (bytes, truncated).
pub(crate) fn read_host_file(name: &str, rel: &str) -> Result<(Vec<u8>, bool), String> {
    use std::io::Read as _;
    let (root, at) = resolve_in_workspace(name, rel)?;
    if !at.is_file() {
        return Err("not a file".into());
    }
    crate::boxfile::between("reading", &at);
    let file = open_inside(&root, &at)?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    let len = meta.len();
    let truncated = len as usize > FILE_READ_CAP;
    let mut buf = Vec::with_capacity(len.min(FILE_READ_CAP as u64) as usize);
    file.take(FILE_READ_CAP as u64)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok((buf, truncated))
}

/// List a directory for the cockpit: the box's own tree when the box is up, the host clone when it
/// isn't. Falling back is not a silent substitution — the listing says which tree answered, because
/// for a clone-mode box those are different branches and one of them may have no working tree at all.
pub fn list_box_files(name: &str, rel: &str) -> Result<Answer<FileListing>, String> {
    list_box_files_in(Scope::Checkout, &Name::checked(name)?, rel)
}

/// Why a whole-box read was not made, when the box cannot be asked. There is no host copy of a
/// box's whole tree, so this is the answer rather than a fallback.
pub(crate) const WHOLE_BOX_NEEDS_IT_RUNNING: &str =
    "the whole box can be read only while it is running, from inside it — start it, or read its checkout";

/// [`WHOLE_BOX_NEEDS_IT_RUNNING`], of a box skein could not tell about.
pub(crate) const WHOLE_BOX_CANNOT_TELL: &str =
    "skein could not tell whether this box is running, and the whole box is read from inside it — try again, or read its checkout";

/// `Err` with why, when box `name` cannot be asked for a path outside its checkout.
fn whole_box_can_be_read(name: &Name) -> Result<(), String> {
    match not_up(name) {
        None => Ok(()),
        Some(NotUp::NotRunning) => Err(WHOLE_BOX_NEEDS_IT_RUNNING.into()),
        Some(NotUp::CannotTell) => Err(WHOLE_BOX_CANNOT_TELL.into()),
    }
}

/// [`list_box_files`] relative to `scope`'s root. The whole box is read inside the box or not at
/// all: the host clone is the checkout, and offering it as "the whole box" would be the silent
/// substitution this module's header refuses.
pub fn list_box_files_in(
    scope: Scope,
    name: &Name,
    rel: &str,
) -> Result<Answer<FileListing>, String> {
    if scope == Scope::Box {
        if path_leaves_the_workspace(rel) {
            return Err("invalid path".into());
        }
        whole_box_can_be_read(name)?;
        return list_files_in_box_in(Scope::Box, name, rel)
            .map(|listing| Answer::from_box(listing, crate::source::Source::Enter));
    }
    // Before either reader, so the box path and the host path refuse the same paths in the same
    // words. `resolve_in_workspace` has always checked this for the host clone; the box path
    // reached `sbx` without it, so the two answered differently about the same request depending
    // on whether the box happened to be up.
    if path_leaves_the_workspace(rel) {
        return Err("invalid path".into());
    }
    if box_liveness(name) == Liveness::Running {
        match list_files_in_box(name, rel) {
            // Same reach as the diff: `list_files_in_box` runs its `find` inside the box's
            // namespace, so the listing is `enter` and the host fallback below is `file`.
            Ok(listing) => {
                return Ok(annotate(Answer::from_box(
                    listing,
                    crate::source::Source::Enter,
                )))
            }
            // A refusal by the box (escape, not-a-directory) is an answer; only an inability to ask
            // it falls through to the host clone.
            Err(e) if e.contains("escapes") || e.contains("not a directory") => return Err(e),
            Err(_) => {}
        }
    }
    let listing = list_host_files(name, rel)?;
    let why = match not_up(name) {
        None => "read from the host clone — the box could not be asked",
        Some(NotUp::NotRunning) => "read from the host clone — this box isn't running",
        Some(NotUp::CannotTell) => {
            "read from the host clone — skein could not tell whether this box is running"
        }
    };
    Ok(annotate(Answer::from_host(listing, why)))
}

/// An empty directory and a checkout that was never populated look identical, and the second is the
/// one that makes a dev say "files don't work". Only the root can tell them apart: a repo root with
/// nothing but `.git` is a clone with no working tree.
pub(crate) fn annotate(mut answer: Answer<FileListing>) -> Answer<FileListing> {
    if !answer.value.entries.is_empty() || !answer.value.path.is_empty() {
        return answer;
    }
    answer.note = if answer.note.is_empty() {
        "this workspace has no files in it".into()
    } else {
        format!("{} — and it has no files in it", answer.note)
    };
    answer
}

/// Read a file for the cockpit, from the box when it's up and the host clone when it isn't.
pub fn read_box_file(name: &str, rel: &str) -> Result<(Vec<u8>, bool), String> {
    read_box_file_in(Scope::Checkout, &Name::checked(name)?, rel)
}

/// [`read_box_file`] relative to `scope`'s root; the whole box only from inside it.
pub fn read_box_file_in(scope: Scope, name: &Name, rel: &str) -> Result<(Vec<u8>, bool), String> {
    if scope == Scope::Box {
        if path_leaves_the_workspace(rel) {
            return Err("invalid path".into());
        }
        whole_box_can_be_read(name)?;
        return read_file_in_box_in(Scope::Box, name, rel);
    }
    if path_leaves_the_workspace(rel) {
        return Err("invalid path".into());
    }
    if box_liveness(name) == Liveness::Running {
        match read_file_in_box(name, rel) {
            Ok(v) => return Ok(v),
            Err(e) if e.contains("escapes") || e.contains("not a file") => return Err(e),
            Err(_) => {}
        }
    }
    read_host_file(name, rel)
}

#[cfg(test)]
impl FileListing {
    fn value_names(&self) -> Vec<&str> {
        self.entries.iter().map(|e| e.name.as_str()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::testutil::*;
    #[allow(unused_imports)]
    use std::{env, fs};

    #[test]
    fn a_listing_from_the_box_reads_types_the_way_the_box_sees_them() {
        // `find -printf '%y\t%Y\t%s\t%f\n'`: %y is the entry's own type, %Y the type after following
        // a symlink. A linked directory must read as a directory; a link pointing nowhere (%Y = N)
        // must still appear, because a file you can see is debuggable and one that vanished is not.
        let body = "d\td\t4096\tdocs\nf\tf\t120\tREADME.md\nl\td\t12\tlinked\nl\tN\t9\tbroken\nd\td\t4096\t.git\n";
        let mut entries = parse_guest_listing(body);
        sort_entries(&mut entries);
        let seen: Vec<(&str, bool)> = entries.iter().map(|e| (e.name.as_str(), e.dir)).collect();
        assert_eq!(
            seen,
            vec![
                ("docs", true),
                ("linked", true),
                ("broken", false),
                ("README.md", false)
            ],
            "dirs first (a symlinked dir among them), then files; .git omitted"
        );
        assert_eq!(entries[3].size, 120);
        // a line the box couldn't format is skipped rather than becoming a nameless row
        assert!(parse_guest_listing("garbage\n\n").is_empty());
    }

    #[test]
    fn the_box_answering_no_is_different_from_the_box_not_answering() {
        // OK carries its detail; a refusal is an ANSWER and must not fall through to the host clone
        // (that is how you end up reading a different branch's files and never being told).
        assert_eq!(
            split_guest_fs("SKEIN_FS OK 42\nbody").unwrap(),
            ("42".into(), "body".into())
        );
        assert_eq!(
            split_guest_fs("SKEIN_FS OK\nrows").unwrap(),
            ("".into(), "rows".into())
        );
        assert!(split_guest_fs("SKEIN_FS ESCAPE\n")
            .unwrap_err()
            .contains("escapes"));
        assert_eq!(
            split_guest_fs("SKEIN_FS NOTDIR\n").unwrap_err(),
            "not a directory: nothing is there now, or it is a file. Open the folder above it \
             again to see what is"
        );
        assert_eq!(
            split_guest_fs("SKEIN_FS NOTFILE\n").unwrap_err(),
            "not a file: nothing is there now, or it is a folder. Open its folder again to see \
             what is"
        );
        assert!(split_guest_fs("bash: sbx: command not found").is_err());
        // the preamble resolves the path and then refuses one that landed outside the root — in
        // that order, which is why nothing in `rel` may act while it is being resolved
        let pre = guest_fs_preamble_in(Scope::Checkout, "../../etc");
        assert!(pre.contains("realpath -m") && pre.contains("SKEIN_FS ESCAPE"));
    }

    /// The path reaches the box's shell inside quotes, and nowhere else.
    ///
    /// `rel` is chosen by whoever opened the Files tab — `skein-server/boxes.rs` hands the route's path
    /// segment to [`list_box_files`] and [`read_box_file`] verbatim — so it is a value from
    /// outside, spliced into a script that runs in a box.
    #[test]
    fn a_path_reaches_the_guest_script_only_inside_its_own_quotes() {
        let rel = "docs\"; touch /tmp/skein-pwned; :\"$(id)`id`";
        let pre = guest_fs_preamble_in(Scope::Checkout, rel);
        let quoted = sh_quote(rel);
        assert!(
            pre.contains(&format!("rel={quoted};")),
            "the path is bound to a variable as one single-quoted word: {pre}"
        );
        // Everything the path contributed, taken away. What is left is this module's own script,
        // and none of the caller's bytes may survive in it.
        let rest = pre.replace(&quoted, "");
        assert!(
            !rest.contains("touch") && !rest.contains("$(id)") && !rest.contains('`'),
            "nothing from the path appears outside the quotes it was wrapped in: {rest}"
        );
    }

    /// The same property, settled by a shell rather than by reading one — and the reason the
    /// containment guard could never have been the answer to it.
    ///
    /// `$(…)` expands inside double quotes, which is where the path used to land, and the splice
    /// is on the `target=` line: the shell runs that line, payload and all, and only afterwards
    /// reaches the `case` that decides whether the path was allowed. So the guard's verdict came
    /// after the damage and had nothing to do with it. This asserts the fact that verdict was
    /// standing in for: the path does not run anything, whatever it says.
    #[test]
    fn a_path_cannot_run_a_command_while_the_box_is_working_out_where_it_points() {
        let dir = crate::testutil::tempdir();
        let marker = dir.join("pwned");
        let rel = format!("$(touch {})", marker.display());
        // The preamble alone: the caller's payload, if there is one, runs during it.
        let script = format!(
            "{}printf 'SKEIN_FS OK\\n'",
            guest_fs_preamble_in(Scope::Checkout, &rel)
        );
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(&script)
            .current_dir(&*dir)
            .output()
            .expect("sh");
        assert!(
            !marker.exists(),
            "the path ran a command before anything had decided whether to allow it:\n{script}\n{out:?}"
        );
    }

    /// A path that cannot be a workspace path is refused before it reaches either reader.
    ///
    /// Both readers, and that is the point of asserting it here rather than through a fixture: the
    /// host reader has always checked this and the reader that asks the box did not, so which
    /// answer a caller got depended on whether the box was up.
    #[test]
    fn a_path_that_climbs_out_is_refused_wherever_it_would_have_been_read() {
        for bad in ["/etc/passwd", "../secrets", "a/../../b", "a\0b"] {
            assert!(
                path_leaves_the_workspace(bad),
                "{bad:?} is not a path inside a workspace"
            );
        }
        for ok in ["", "docs", "docs/a.md", "..hidden", "a..b"] {
            assert!(
                !path_leaves_the_workspace(ok),
                "{ok:?} is an ordinary path and must still open"
            );
        }
    }

    /// The whole box is the box's own `/`, read by the box's shell, and it says where the box's
    /// HOME and checkout are (SKEIN-1593).
    ///
    /// Run by a real shell standing in for the box: what the listing names is what `/` holds here,
    /// and the places are this shell's `$HOME` and the checkout it stands in. Fails on the root
    /// staying the checkout (the listing is the temp dir's, with no `tmp` in it) and on the status
    /// line losing either place.
    #[test]
    fn the_whole_box_is_listed_from_its_own_root_with_its_home_and_checkout() {
        let dir = crate::testutil::tempdir();
        fs::write(dir.join("only-in-the-checkout"), "x").unwrap();
        let run = |rel: &str| {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(listing_script(Scope::Box, rel))
                .current_dir(&*dir)
                .env("HOME", "/home/agent")
                .output()
                .expect("sh");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let root = listing_from_guest(Scope::Box, "", &run("")).unwrap();
        let names: Vec<&str> = root.value_names();
        assert!(
            names.contains(&"tmp") && !names.contains(&"only-in-the-checkout"),
            "the whole box's listing is its `/`, not the checkout: {names:?}"
        );
        let places = root
            .places
            .expect("a whole-box listing says where HOME and the checkout are");
        assert_eq!(places.home, "home/agent");
        let here = fs::canonicalize(&*dir).unwrap();
        assert_eq!(
            places.checkout,
            here.to_string_lossy().trim_start_matches('/'),
            "outside a git repo the checkout is where the box's shell stands"
        );
        // A directory under `/` opens by its path under `/`, and the checkout's own files are there.
        let inside =
            listing_from_guest(Scope::Box, &places.checkout, &run(&places.checkout)).unwrap();
        assert!(inside.value_names().contains(&"only-in-the-checkout"));
        // The checkout's listing is unchanged: its root, and no places on it.
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(listing_script(Scope::Checkout, ""))
            .current_dir(&*dir)
            .output()
            .expect("sh");
        let checkout =
            listing_from_guest(Scope::Checkout, "", &String::from_utf8_lossy(&out.stdout)).unwrap();
        assert_eq!(checkout.value_names(), vec!["only-in-the-checkout"]);
        assert!(checkout.places.is_none());
    }

    /// The whole box has no host copy, so a box that cannot be asked is refused in words rather
    /// than answered from the checkout's host clone. Fails on `list_box_files_in` falling through
    /// to `list_host_files` for `Scope::Box`.
    #[test]
    fn the_whole_box_of_a_box_that_is_not_running_is_refused_not_substituted() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home);
        let ws = home.join("ws");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("README.md"), "# hi").unwrap();
        // The box's checkout, as its placement record names it (SKEIN-1954).
        pins.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        crate::testutil::placed_with_tree("bx", &ws.to_string_lossy());
        // Its directory has no socket, so it is known to be stopped.
        fs::create_dir_all(home.join("fleet/bx")).unwrap();
        register_store(&home, &["bx"]);
        assert!(
            list_box_files("bx", "").is_ok(),
            "the checkout still falls back to the host clone"
        );
        assert_eq!(
            list_box_files_in(Scope::Box, &crate::util::Name::new("bx").unwrap(), "").unwrap_err(),
            WHOLE_BOX_NEEDS_IT_RUNNING
        );
        assert_eq!(
            read_box_file_in(
                Scope::Box,
                &crate::util::Name::new("bx").unwrap(),
                "README.md"
            )
            .unwrap_err(),
            WHOLE_BOX_NEEDS_IT_RUNNING
        );
        assert!(
            list_box_files_in(Scope::Box, &crate::util::Name::new("bx").unwrap(), "/etc").is_err()
        );
        assert_eq!(Scope::from_query(Some("box")), Scope::Box);
        assert_eq!(Scope::from_query(Some("checkout")), Scope::Checkout);
        assert_eq!(Scope::from_query(None), Scope::Checkout);
    }

    #[test]
    fn an_empty_root_says_whether_the_checkout_is_the_problem() {
        // The bug this whole path exists for: a host clone holding nothing but `.git` listed as
        // "empty", so the Files tab looked broken while the box had a full tree.
        let empty = |path: &str| FileListing {
            path: path.into(),
            entries: vec![],
            places: None,
        };
        let bare = annotate(Answer::from_host(empty(""), ""));
        assert_eq!(bare.note, "this workspace has no files in it");
        // an empty SUBdirectory is just an empty directory — no alarming note
        let sub = annotate(Answer::from_box(
            empty("docs"),
            crate::source::Source::Enter,
        ));
        assert!(sub.note.is_empty());
        // and a fallback keeps its own explanation, with the emptiness appended
        let fell_back = annotate(Answer::from_host(
            empty(""),
            "read from the host clone — this box isn't running",
        ));
        assert!(fell_back.note.contains("isn't running") && fell_back.note.contains("no files"));
    }

    #[test]
    fn file_api_lists_reads_and_guards_the_workspace() {
        let _g = env_lock();
        let dir_tmp = tempdir();
        // Pinned, because `config::skein_home` refuses an unpinned test rather than answering
        // with the real `~/.skein` — where this fixture's state would otherwise land (SKEIN-626).
        std::env::set_var("SKEIN_HOME", &dir_tmp);
        let dir = dir_tmp.join("ws");
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap(); // must be hidden from listings
        fs::write(dir.join("README.md"), "# hi").unwrap();
        fs::write(dir.join("docs").join("a.txt"), "aaa").unwrap();
        // a symlink pointing OUTSIDE the workspace must not be traversable
        let _ = std::os::unix::fs::symlink("/etc", dir.join("esc"));
        // one pointing INSIDE it is an ordinary directory, and must list as one
        let _ = std::os::unix::fs::symlink(dir.join("docs"), dir.join("linked"));
        let reg = dir.parent().unwrap().join("sandboxes.json");
        fs::write(&reg, "{}").unwrap();
        // The box's checkout, as its placement record names it (SKEIN-1954).
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_FLEET_ROOT", dir_tmp.join("fleet"));
        crate::testutil::placed_with_tree("bx", &dir.to_string_lossy());
        register_store(&dir_tmp, &["bx"]);

        let l = list_box_files("bx", "").unwrap();
        assert!(
            l.note.contains("host clone"),
            "the box is not running, so this is the host clone and has to say so: {:?}",
            l.note
        );
        let names: Vec<&str> = l.value.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(!names.contains(&".git"), ".git must be omitted");
        assert_eq!(names[0], "docs", "dirs sort first");
        assert!(names.contains(&"README.md"));
        let (bytes, truncated) = read_box_file("bx", "README.md").unwrap();
        assert!(!truncated);
        assert_eq!(bytes, b"# hi");
        assert_eq!(list_box_files("bx", "docs").unwrap().value.entries.len(), 1);
        // a symlinked directory reads as a directory (type follows the link), and opens
        assert!(l.value.entries.iter().any(|e| e.name == "linked" && e.dir));
        assert_eq!(
            list_box_files("bx", "linked").unwrap().value.entries.len(),
            1
        );
        // traversal / absolute / symlink-escape / bad-name are all rejected
        assert!(read_box_file("bx", "../sandboxes.json").is_err());
        assert!(read_box_file("bx", "/etc/passwd").is_err());
        assert!(list_box_files("bx", "esc").is_err());
        assert!(read_box_file("../bx", "README.md").is_err());

        std::env::remove_var("SKEIN_HOME");
    }

    /// **What the Files tab reads or lists is what was opened, and that is in the checkout**
    /// (SKEIN-2039), when a directory on the way becomes a link after the path was looked at.
    ///
    /// **What would make it fail**: opening the path again and not asking where it led.
    #[test]
    fn a_file_or_listing_is_only_ever_from_inside_the_checkout() {
        use crate::boxfile::swap::link_at;
        let _g = env_lock();
        let home = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let (tree, beside) = (home.join("tree"), home.join("beside"));
        for (dir, says) in [(tree.join("docs"), "inside"), (beside.clone(), "beside")] {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("a.txt"), says).unwrap();
        }
        crate::testutil::placed_with_tree("bx", &tree.to_string_lossy());
        assert_eq!(read_host_file("bx", "docs/a.txt").unwrap().0, b"inside");
        assert_eq!(list_host_files("bx", "docs").unwrap().entries.len(), 1);
        for stage in ["reading", "listing"] {
            let swapping = link_at(stage, tree.join("docs"), beside.clone());
            let refused = match stage {
                "reading" => read_host_file("bx", "docs/a.txt").err(),
                _ => list_host_files("bx", "docs").err(),
            };
            drop(swapping);
            assert!(refused.is_some(), "{stage} went beside the checkout");
            fs::remove_file(tree.join("docs")).unwrap();
            fs::rename(tree.join("docs.aside"), tree.join("docs")).unwrap();
        }
    }

    /// **A box's word about where its checkout is does not move its Files tab** (SKEIN-1954).
    ///
    /// The box writes its own registry entry, and its `dir` once decided which host directory the
    /// Files tab listed when the box could not be asked, and which `.skein/journal.md` the row's
    /// `next` clause was read from. So a box could point its own tab, and the person reading it,
    /// at any directory skein can read. The placement record, which skein writes, says where it is.
    ///
    /// **What would make it fail**: `sbx::lookup_dir` reading the registry entry's `dir` first
    /// again (the listing is `elsewhere`'s, `secret.txt` reads, and the journal is the claimed
    /// one); or the placement not read at all (no listing: `no workspace known`).
    #[test]
    fn a_boxs_claim_about_its_checkout_does_not_move_its_files_tab() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let tree = home.join("tree");
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join("README.md"), "# mine").unwrap();
        let elsewhere = home.join("elsewhere");
        fs::create_dir_all(elsewhere.join(".skein")).unwrap();
        fs::write(elsewhere.join("secret.txt"), "not this box's").unwrap();
        fs::write(
            elsewhere.join(".skein/journal.md"),
            "did: x / next: claimed / blocked-on: nothing\n",
        )
        .unwrap();
        crate::testutil::placed_with_tree("bx", &tree.to_string_lossy());
        // What the box says about itself, in its own registry entry.
        fs::create_dir_all(crate::reports::box_reports_dir("bx")).unwrap();
        fs::write(
            crate::reports::report("bx", crate::reports::REGISTRY),
            format!(
                r#"{{"branch":"b","dir":"{}","lastSeen":""}}"#,
                elsewhere.display()
            ),
        )
        .unwrap();

        let listing = list_box_files("bx", "").expect("the placed checkout lists");
        let names: Vec<&str> = listing
            .value
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(
            names,
            ["README.md"],
            "the Files tab listed what the box claimed"
        );
        assert!(
            read_box_file("bx", "secret.txt").is_err(),
            "the Files tab read a file out of the directory the box claimed"
        );
        assert_eq!(
            crate::digest::read_journal("bx"),
            None,
            "the row's journal was read out of the directory the box claimed"
        );
        crate::place::forget_place("bx");
    }
}
