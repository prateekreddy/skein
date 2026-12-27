//! `skein migrate plan`: what moving this whole skein would involve. It only reads.
//!
//! Sizes come from directory listings and `lstat`, so no file is opened to measure it. A size that
//! could not be read is a range with an open end, never a zero.

use super::{available_kb, human};
use crate::fleet::{checkouts_on_disk, DOWNLOAD_CACHES};
use crate::place::place_records;
use crate::util::fleet_root;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Room a move must leave free on the disk it lands on.
pub(super) const FLOOR_KB: u64 = 10 * 1024 * 1024;
const DOCKER_TIMEOUT: Duration = Duration::from_secs(60);
const GIT_TIMEOUT: Duration = Duration::from_secs(120);
/// Tool caches outside `home/.cache`, relative to a box directory. Those inside it come from
/// [`DOWNLOAD_CACHES`], because the rest of `home/.cache` can hold an agent's own files.
const TOOL_CACHES: &[&str] = &[
    "home/.rustup",
    "home/.cargo/registry",
    "home/.npm",
    "home/.pnpm-store",
    ".pnpm-store",
    "pnpm-store",
];
/// The first bytes of a `CACHEDIR.TAG`, from the Cache Directory Tagging Specification.
const CACHEDIR_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// A size in KiB: exact when `high == Some(low)`, and `high: None` when nothing bounds it above.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Size {
    low: u64,
    high: Option<u64>,
}

impl Size {
    const ZERO: Size = Size::known(0);

    const fn known(kb: u64) -> Size {
        Size {
            low: kb,
            high: Some(kb),
        }
    }

    const fn unknown() -> Size {
        Size { low: 0, high: None }
    }

    fn plus(self, other: Size) -> Size {
        Size {
            low: self.low + other.low,
            high: self.high.zip(other.high).map(|(a, b)| a + b),
        }
    }

    /// What is left of `self` once `part`, which lies inside it, is taken out.
    fn less(self, part: Size) -> Size {
        Size {
            low: part.high.map_or(0, |high| self.low.saturating_sub(high)),
            high: self.high.map(|high| high.saturating_sub(part.low)),
        }
    }

    fn show(self) -> String {
        match (self.low, self.high) {
            (low, Some(high)) if low == high => human(low),
            (low, Some(high)) if human(low) == human(high) => format!("about {}", human(low)),
            (0, None) => "unknown".to_string(),
            (low, None) => format!("unknown (at least {})", human(low)),
            (0, Some(high)) => format!("unknown (at most {})", human(high)),
            (low, Some(high)) => format!("unknown (between {} and {})", human(low), human(high)),
        }
    }
}

/// Whether `need` plus the floor fits in `free`, in words.
fn verdict(need: Size, free: Option<u64>) -> &'static str {
    let Some(free) = free else {
        return "cannot say, because the free space could not be read";
    };
    if need.low + FLOOR_KB > free {
        "does not fit"
    } else if need.high.is_some_and(|high| high + FLOOR_KB <= free) {
        "fits"
    } else {
        "cannot say, because some sizes are unknown"
    }
}

/// A name the walk neither enters nor measures, outside a box's checkout.
fn holds_credentials(name: &OsStr, parent: &Path) -> bool {
    let text = name.to_string_lossy();
    matches!(text.as_ref(), "github-pats" | "git-tokens" | "tokens")
        || text.starts_with(".credentials")
        || text.ends_with(".pem")
        || (text == "private" && parent.file_name() == Some(OsStr::new(".skein")))
}

/// A login, by the name or the path that Claude, git, SSH, a cloud's tools and skein keep one under.
fn holds_login(name: &OsStr, parent: &Path) -> bool {
    let name = name.to_string_lossy();
    let dir = parent.file_name().map(OsStr::to_string_lossy);
    let dir = dir.as_deref().unwrap_or("");
    let above = parent.parent().and_then(Path::file_name);
    name.starts_with(".credentials")
        || matches!(name.as_ref(), ".git-credentials" | ".netrc")
        || (name == "private" && dir == ".skein")
        // Claude's account record, and possibly an API key. The launcher rebuilds what a box needs.
        || (name == ".claude.json" && matches!(dir, "home" | "fleet-home"))
        || (name == "env" && dir == "sync" && above == Some(OsStr::new(".config")))
        || (dir == ".ssh" && name.starts_with("id_") && !name.ends_with(".pub"))
        || (name == "credentials" && dir == ".aws")
        || (name == "hosts.yml" && dir == "gh" && above == Some(OsStr::new(".config")))
}

/// What never leaves this machine in a bundle, wherever it is but in a box's checkout
/// ([`stays_of_checkout`]): [`holds_credentials`], [`holds_login`] and the other secrets a box or a
/// volume keeps under a fixed name.
///
/// **A secret, not a file about secrets.** `identities.json` (SKEIN-1599) says which credential
/// serves which repository and holds no secret of its own, so it is not here and travels with the
/// rest of the settings (`state::home`), as `config.json` travels naming an App key that
/// stays behind (SKEIN-1635). Leaving it would break what does travel: `repos.json` names each
/// repository's identity by id, and with no `identities.json` beside it every one of them reads as
/// an identity that does not exist, which hands out no credential at all. A restored skein instead
/// shows each token credential as having no token stored, and the person pastes the tokens back
/// into identities that are still there.
pub(super) fn never_moves(name: &OsStr, parent: &Path) -> bool {
    if holds_credentials(name, parent) || holds_login(name, parent) {
        return true;
    }
    let name = name.to_string_lossy();
    matches!(
        name.as_ref(),
        "api-token" | "github-read-token" | "github-pats.json"
    ) || name.starts_with("fleet-agent.")
        || (name == "secret" && parent.file_name() == Some(OsStr::new("warden")))
}

/// **What of a box's checkout stays behind** (SKEIN-2159): a login, and a `.pem` not known to be
/// `public` ([`public_pem`]). Any other name there is the person's work, a folder called `tokens`
/// too. `within` is the directory it is in, relative to the checkout; a `.skein` in it is skein's
/// own place, where the whole of [`never_moves`] holds.
pub(super) fn stays_of_checkout(
    name: &OsStr,
    within: &Path,
    public: impl FnOnce() -> bool,
) -> bool {
    if within.components().any(|part| part.as_os_str() == ".skein") {
        return never_moves(name, within);
    }
    holds_login(name, within) || (name.as_bytes().ends_with(b".pem") && !public())
}

/// The most of a `.pem` that is read to say what it holds: many times every public authority's
/// certificate together.
pub(super) const PEM_CAP: u64 = 8 << 20;

/// Whether a `.pem` that reads as `text` holds something public and no private key. One that could
/// not be read, or is of no form known here, is not known to be public.
pub(super) fn public_pem(text: std::io::Result<Vec<u8>>) -> bool {
    text.is_ok_and(|text| {
        let says =
            |words: &[u8]| (text.windows(words.len())).any(|part| part.eq_ignore_ascii_case(words));
        says(b"-----BEGIN ") && !says(b"PRIVATE KEY")
    })
}

/// Where in a box's checkout `under_fleet` is, a path relative to the fleet root: empty for the
/// checkout itself, `None` for one that is in no checkout.
pub(super) fn within_checkout(under_fleet: &Path) -> Option<&Path> {
    let mut parts = under_fleet.components();
    let of = parts.next()?;
    let tree = parts.next()?;
    let a_box = !of.as_os_str().as_bytes().starts_with(b".");
    (a_box && tree.as_os_str() == "tree").then_some(parts.as_path())
}

/// **What of skein's own state is a credential, by its path in a bundle**, asked of everything about to
/// be packed and never of `state::belongs`: a row that says one travels does not make it travel.
pub(super) fn never_packed(tar: &[u8]) -> bool {
    let tar = String::from_utf8_lossy(tar);
    match tar.split('/').collect::<Vec<_>>()[..] {
        ["home", "private" | "warden", ..] | ["fleet", ".skein", "private", ..] => true,
        ["home", "boxes", _, name, ..] => matches!(name, "git-tokens" | "tracking-minted"),
        [top @ "home", name] | ["fleet", top @ ".skein", name] => {
            matches!(name, "tracking-revocations" | "git-credential-pats")
                || never_moves(OsStr::new(name), Path::new(top))
        }
        _ => false,
    }
}

/// Whether anything under `path`, which is in a checkout, holds its own git history.
pub(super) fn holds_git_history(path: &Path) -> bool {
    walk(path, Some(path), &mut Links::default()).holds_git
}

#[derive(Default)]
struct Walked {
    bytes: u64,
    complete: bool,
    holds_git: bool,
    unopened: u64,
}

impl Walked {
    fn size(&self) -> Size {
        let kb = self.bytes.div_ceil(1024);
        Size {
            low: kb,
            high: self.complete.then_some(kb),
        }
    }

    fn count(&mut self, meta: &fs::Metadata, links: &mut Links) {
        let bytes = meta.blocks() * 512;
        if meta.nlink() < 2 || meta.is_dir() || links.first_sight(meta, bytes) {
            self.bytes += bytes;
        }
    }
}

/// Hard-linked files met so far, so each counts once and a part can tell which of its files are
/// also linked from somewhere it did not walk.
#[derive(Default)]
struct Links {
    files: HashMap<(u64, u64), LinkedFile>,
    part: usize,
}

struct LinkedFile {
    found: u64,
    nlink: u64,
    bytes: u64,
    part: usize,
}

impl Links {
    fn first_sight(&mut self, meta: &fs::Metadata, bytes: u64) -> bool {
        let part = self.part;
        let mut first = false;
        self.files
            .entry((meta.dev(), meta.ino()))
            .and_modify(|file| file.found += 1)
            .or_insert_with(|| {
                first = true;
                LinkedFile {
                    found: 1,
                    nlink: meta.nlink(),
                    bytes,
                    part,
                }
            });
        first
    }

    /// KiB counted in `part` that a link outside everything walked still holds.
    fn held_elsewhere(&self, part: usize) -> Size {
        let bytes: u64 = self
            .files
            .values()
            .filter(|file| file.part == part && file.found < file.nlink)
            .map(|file| file.bytes)
            .sum();
        Size::known(bytes.div_ceil(1024))
    }
}

/// Measure `start` without following a link or leaving its filesystem. Anything it could not read
/// or would have had to cross into leaves the result incomplete. What is under `checkout` is entered
/// as a checkout's is ([`stays_of_checkout`]), and each `.pem` there counts, since none is read here.
fn walk(start: &Path, checkout: Option<&Path>, links: &mut Links) -> Walked {
    let stays = |name: &OsStr, parent: &Path| match checkout
        .and_then(|tree| parent.strip_prefix(tree).ok())
    {
        Some(within) => stays_of_checkout(name, within, || true),
        None => holds_credentials(name, parent),
    };
    let mut walked = Walked {
        complete: true,
        ..Walked::default()
    };
    if let (Some(name), Some(parent)) = (start.file_name(), start.parent()) {
        if stays(name, parent) {
            walked.unopened = 1;
            return walked;
        }
    }
    let Ok(meta) = fs::symlink_metadata(start) else {
        walked.complete = false;
        return walked;
    };
    walked.count(&meta, links);
    let device = meta.dev();
    let mut dirs = if meta.is_dir() {
        vec![start.to_path_buf()]
    } else {
        Vec::new()
    };
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            walked.complete = false;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                walked.complete = false;
                continue;
            };
            let name = entry.file_name();
            walked.holds_git |= name == ".git";
            if stays(&name, &dir) {
                walked.unopened += 1;
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                walked.complete = false;
                continue;
            };
            if meta.is_dir() {
                if meta.dev() != device {
                    walked.complete = false;
                    continue;
                }
                dirs.push(entry.path());
            }
            walked.count(&meta, links);
        }
    }
    walked
}

/// What this tree's own git reports as ignored, as paths relative to the tree.
pub(super) fn ignored_by_own_git(tree: &Path) -> Result<Vec<PathBuf>, String> {
    if !tree.is_absolute() || fs::symlink_metadata(tree).map_or(true, |m| !m.is_dir()) {
        return Err("its tree is not a plain directory".into());
    }
    if fs::symlink_metadata(tree.join(".git")).is_err() {
        return Err("its tree is not a git repository".into());
    }
    let mut command = crate::boxgit::reading(tree, tree)?;
    command
        .args(["-c", "core.excludesFile=/dev/null", "ls-files", "-z"])
        .args(["--others", "--ignored", "--exclude-standard", "--directory"]);
    let out = crate::util::bounded_output(&mut command, "git", GIT_TIMEOUT)?;
    if !out.status.success() {
        return Err("its git did not answer".into());
    }
    let mut paths = Vec::new();
    for raw in out
        .stdout
        .split(|byte| *byte == 0)
        .filter(|r| !r.is_empty())
    {
        let text = std::str::from_utf8(raw).map_err(|_| "its git gave an unreadable path")?;
        let path = PathBuf::from(text.trim_end_matches('/'));
        if !stays_inside(tree, &path) {
            return Err("its git named a path outside its tree".into());
        }
        paths.push(path);
    }
    Ok(paths)
}

/// Whether `relative` names something under `tree` with no link on the way to it.
pub(super) fn stays_inside(tree: &Path, relative: &Path) -> bool {
    let mut at = tree.to_path_buf();
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return false;
        };
        at.push(name);
        if parts.peek().is_some()
            && fs::symlink_metadata(&at).map_or(true, |m| m.file_type().is_symlink())
        {
            return false;
        }
    }
    relative.components().next().is_some()
}

/// Every tool-cache path relative to a box directory.
pub(super) fn tool_caches() -> impl Iterator<Item = String> {
    DOWNLOAD_CACHES
        .iter()
        .filter(|rel| rel.starts_with(".cache/"))
        .map(|rel| format!("home/{rel}"))
        .chain(TOOL_CACHES.iter().map(|rel| rel.to_string()))
}

/// Whether a directory says it can be made again: a valid cache tag, or Cargo's own marker of a
/// target directory. Neither may be a link, because a link is not the directory speaking.
fn declares_itself_rebuildable(dir: &Path) -> bool {
    let regular = |name: &str| {
        fs::symlink_metadata(dir.join(name)).is_ok_and(|meta| meta.file_type().is_file())
    };
    if regular(".rustc_info.json") {
        return true;
    }
    let mut start = [0; CACHEDIR_SIGNATURE.len()];
    regular("CACHEDIR.TAG")
        && fs::File::open(dir.join("CACHEDIR.TAG"))
            .and_then(|mut tag| tag.read_exact(&mut start))
            .is_ok()
        && start == CACHEDIR_SIGNATURE
}

/// Build output kept directly in `home/.cache`: the compiler cache, and each directory that
/// declares itself. A full copy carries these. skein's own directory is never one of them.
pub(super) fn declared_output(box_dir: &Path) -> Vec<String> {
    if !stays_inside(box_dir, Path::new("home/.cache/skein")) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(box_dir.join("home/.cache")) else {
        return Vec::new();
    };
    let named: Vec<String> = tool_caches().collect();
    let mut output = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let rel = format!("home/.cache/{name}");
        if name != "skein"
            && !named.contains(&rel)
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && (name == "sccache" || declares_itself_rebuildable(&entry.path()))
        {
            output.push(rel);
        }
    }
    output
}

/// Everything a thin copy leaves out of this box's home.
fn caches_of(box_dir: &Path) -> Vec<String> {
    tool_caches().chain(declared_output(box_dir)).collect()
}

/// What of a box can be made again.
struct Rebuild {
    ignored: Size,
    caches: Size,
    note: Option<String>,
}

/// The part of a box its own git ignores. A folder holding its own history is carried.
fn ignored_part(tree: &Path, links: &mut Links) -> (Size, Option<String>) {
    let ignored = match ignored_by_own_git(tree) {
        Ok(ignored) => ignored,
        Err(why) => {
            let inside = walk(tree, Some(tree), &mut Links::default()).size();
            let unknown = Size {
                low: 0,
                high: inside.high,
            };
            return (
                unknown,
                Some(format!("{why}, so how much of it is ignored is unknown")),
            );
        }
    };
    let mut sum = Size::ZERO;
    let mut with_history = 0;
    for path in ignored {
        let path = tree.join(path);
        if walk(&path, Some(tree), &mut Links::default()).holds_git {
            with_history += 1;
        } else {
            sum = sum.plus(walk(&path, Some(tree), links).size());
        }
    }
    let note = (with_history > 0).then(|| {
        format!("{with_history} ignored folder(s) hold their own git history, so they are carried")
    });
    (sum, note)
}

/// How much of a box directory is rebuildable. Only a checkout has git-ignored output.
fn rebuildable(box_dir: &Path, has_tree: bool) -> Rebuild {
    let mut links = Links::default();
    let (ignored, note) = if has_tree {
        ignored_part(&box_dir.join("tree"), &mut links)
    } else {
        (Size::ZERO, None)
    };
    links.part = 1;
    let mut caches = Size::ZERO;
    for rel in caches_of(box_dir) {
        let path = box_dir.join(&rel);
        if stays_inside(box_dir, Path::new(&rel)) && fs::symlink_metadata(&path).is_ok() {
            caches = caches.plus(walk(&path, None, &mut links).size());
        }
    }
    Rebuild {
        ignored: ignored.less(links.held_elsewhere(0)),
        caches: caches.less(links.held_elsewhere(1)),
        note,
    }
}

/// What stays carried in `home/.cache`: all of it but the tool caches, and skein's part of that.
fn cache_carried(box_dir: &Path) -> (Size, Size) {
    if !stays_inside(box_dir, Path::new("home/.cache/skein")) {
        return (Size::ZERO, Size::ZERO);
    }
    let cache = box_dir.join("home/.cache");
    if fs::symlink_metadata(&cache).map_or(true, |m| !m.is_dir()) {
        return (Size::ZERO, Size::ZERO);
    }
    let whole = walk(&cache, None, &mut Links::default()).size();
    let mut links = Links::default();
    let mut tools = Size::ZERO;
    for rel in caches_of(box_dir)
        .into_iter()
        .filter(|rel| rel.starts_with("home/.cache/"))
    {
        let path = box_dir.join(&rel);
        if stays_inside(box_dir, Path::new(&rel)) && fs::symlink_metadata(&path).is_ok() {
            tools = tools.plus(walk(&path, None, &mut links).size());
        }
    }
    let skein = cache.join("skein");
    let own = if fs::symlink_metadata(&skein).is_ok() {
        walk(&skein, None, &mut Links::default()).size()
    } else {
        Size::ZERO
    };
    (whole.less(tools), own)
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Box,
    CheckoutNoRecord,
    RecordNoCheckout,
    NoTree,
    NotADirectory,
}

struct Entry {
    name: String,
    shape: Shape,
    carry: Size,
    ignored: Size,
    caches: Size,
    cache_carried: Size,
    skein_cache: Size,
    note: Option<String>,
    on_disk: bool,
}

/// One line of terminal text from a name something else chose.
pub(super) fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

#[derive(Default)]
struct Docker {
    named: Vec<(String, Size, Vec<String>)>,
    anonymous: Vec<(String, Size, Vec<String>)>,
    images: Vec<(String, Size)>,
    untagged: usize,
}

fn docker(args: &[&str]) -> Result<String, String> {
    let mut command = Command::new(crate::fleet::docker_program());
    command.args(args).stdin(Stdio::null());
    let out = crate::util::bounded_output(&mut command, "docker", DOCKER_TIMEOUT)?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(plain(
            said.lines().next().unwrap_or("it exited with an error"),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Docker's decimal size text ("1.5GB", "0B") in KiB.
fn docker_kb(text: &str) -> Option<u64> {
    let text = text.trim();
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (number, unit) = text.split_at(split);
    let scale = match unit {
        "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => return None,
    };
    Some((number.parse::<f64>().ok()? * scale / 1024.0).ceil() as u64)
}

fn is_anonymous(volume: &str) -> bool {
    volume.len() == 64
        && volume
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Which containers mount each volume. Empty when Docker would not say.
fn volume_holders() -> BTreeMap<String, Vec<String>> {
    let mut holders: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let Ok(ids) = docker(&["ps", "-aq"]) else {
        return holders;
    };
    let ids: Vec<&str> = ids.split_whitespace().collect();
    if ids.is_empty() {
        return holders;
    }
    let format = "{{.Name}}{{range .Mounts}}{{\"\\t\"}}{{.Type}}={{.Name}}{{end}}";
    let mut args = vec!["inspect", "--format", format];
    args.extend(&ids);
    let Ok(text) = docker(&args) else {
        return holders;
    };
    for line in text.lines() {
        let mut fields = line.split('\t');
        let container = fields.next().unwrap_or("").trim_start_matches('/');
        for mount in fields {
            if let Some(volume) = mount.strip_prefix("volume=") {
                holders
                    .entry(volume.to_string())
                    .or_default()
                    .push(plain(container));
            }
        }
    }
    holders
}

/// Each volume's size, by name. Empty when Docker would not say, which reads as unknown.
fn volume_sizes() -> BTreeMap<String, u64> {
    let Ok(text) = docker(&["system", "df", "-v", "--format", "{{json .}}"]) else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&text) else {
        return BTreeMap::new();
    };
    parsed["Volumes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|volume| {
            Some((
                volume["Name"].as_str()?.to_string(),
                docker_kb(volume["Size"].as_str()?)?,
            ))
        })
        .collect()
}

/// `Err` is Docker not answering, which is never the same as Docker holding nothing.
fn ask_docker() -> Result<Docker, String> {
    let volumes = docker(&["volume", "ls", "--format", "{{.Name}}"])?;
    let images = docker(&[
        "image",
        "ls",
        "--digests",
        "--format",
        "{{.Digest}}\t{{.Repository}}:{{.Tag}}\t{{.Size}}",
    ])?;
    let sizes = volume_sizes();
    let holders = volume_holders();
    let mut found = Docker::default();
    for name in volumes.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let size = sizes
            .get(name)
            .map_or(Size::unknown(), |kb| Size::known(*kb));
        let held = holders.get(name).cloned().unwrap_or_default();
        let list = if is_anonymous(name) {
            &mut found.anonymous
        } else {
            &mut found.named
        };
        list.push((plain(name), size, held));
    }
    for line in images.lines() {
        let mut fields = line.split('\t');
        let (Some(digest), Some(image)) = (fields.next(), fields.next()) else {
            continue;
        };
        if digest != "<none>" {
            continue;
        }
        if image == "<none>:<none>" {
            found.untagged += 1;
            continue;
        }
        let size = fields
            .next()
            .and_then(docker_kb)
            .map_or(Size::unknown(), Size::known);
        found.images.push((plain(image), size));
    }
    Ok(found)
}

/// Docker's volumes and locally built images by name, for saying what a bundle does not hold.
pub(super) fn docker_names() -> Result<(Vec<String>, Vec<String>), String> {
    let found = ask_docker()?;
    let volumes = found
        .named
        .iter()
        .chain(&found.anonymous)
        .map(|(name, _, _)| name.clone())
        .collect();
    let images = found.images.iter().map(|(name, _)| name.clone()).collect();
    Ok((volumes, images))
}

fn survey(sandbox: &str) -> Result<(Vec<Entry>, u64), String> {
    let root = fleet_root();
    let checkouts: HashSet<String> = checkouts_on_disk()?.into_iter().collect();
    let mut records = BTreeMap::new();
    for (name, record) in place_records()? {
        records.insert(name.to_string(), record);
    }
    let listing = match fs::read_dir(&root) {
        Ok(listing) => Some(listing),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("listing {root}: {e}")),
    };
    let mut entries = Vec::new();
    let mut unopened = 0;
    let mut named = HashSet::new();
    for item in listing.into_iter().flatten() {
        let item = item.map_err(|e| format!("reading an entry of {root}: {e}"))?;
        let name = item.file_name().to_string_lossy().into_owned();
        named.insert(name.clone());
        let path = item.path();
        let is_dir = fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
        let walked = walk(&path, Some(&path.join("tree")), &mut Links::default());
        unopened += walked.unopened;
        let total = walked.size();
        let record = records.get(&name);
        let mut note = match record {
            Some(Err(why)) => Some(format!("its record could not be read ({})", plain(why))),
            Some(Ok(r)) if r.sandbox != sandbox => Some(format!(
                "its record names another sandbox, {}",
                plain(&r.sandbox)
            )),
            _ => None,
        };
        let placed_here = matches!(record, Some(Ok(r)) if r.sandbox == sandbox);
        let shape = if !is_dir {
            Shape::NotADirectory
        } else if checkouts.contains(&name) {
            if placed_here {
                Shape::Box
            } else {
                Shape::CheckoutNoRecord
            }
        } else if placed_here {
            Shape::RecordNoCheckout
        } else {
            Shape::NoTree
        };
        let has_tree = matches!(shape, Shape::Box | Shape::CheckoutNoRecord);
        let is_box_dir = is_dir && !name.starts_with('.');
        let rebuild = if is_box_dir {
            rebuildable(&path, has_tree)
        } else {
            Rebuild {
                ignored: Size::ZERO,
                caches: Size::ZERO,
                note: None,
            }
        };
        if let Some(said) = rebuild.note {
            note = Some(match note {
                Some(first) => format!("{first}; {said}"),
                None => said,
            });
        }
        let (cache_kept, skein_cache) = if is_box_dir {
            cache_carried(&path)
        } else {
            (Size::ZERO, Size::ZERO)
        };
        entries.push(Entry {
            name: plain(&name),
            shape,
            carry: total.less(rebuild.ignored.plus(rebuild.caches)),
            ignored: rebuild.ignored,
            caches: rebuild.caches,
            cache_carried: cache_kept,
            skein_cache,
            note,
            on_disk: true,
        });
    }
    for (name, record) in &records {
        if named.contains(name) {
            continue;
        }
        let (shape, note) = match record {
            Ok(r) if r.sandbox == sandbox => (Shape::RecordNoCheckout, None),
            Ok(r) => (
                Shape::RecordNoCheckout,
                Some(format!(
                    "its record names another sandbox, {}",
                    plain(&r.sandbox)
                )),
            ),
            Err(why) => (
                Shape::RecordNoCheckout,
                Some(format!("its record could not be read ({})", plain(why))),
            ),
        };
        entries.push(Entry {
            name: plain(name),
            shape,
            carry: Size::ZERO,
            ignored: Size::ZERO,
            caches: Size::ZERO,
            cache_carried: Size::ZERO,
            skein_cache: Size::ZERO,
            note,
            on_disk: false,
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((entries, unopened))
}

fn section(out: &mut String, title: &str, entries: &[Entry], shape: Shape) {
    let members: Vec<&Entry> = entries.iter().filter(|e| e.shape == shape).collect();
    out.push_str(&format!("\n{title} ({})\n", members.len()));
    if members.is_empty() {
        out.push_str("  none\n");
    }
    for entry in members {
        let has_parts =
            matches!(shape, Shape::Box | Shape::CheckoutNoRecord) || entry.caches != Size::ZERO;
        let sizes = match (entry.on_disk, has_parts) {
            (false, _) => "nothing on disk".to_string(),
            (true, true) => format!(
                "carry {}, {}",
                entry.carry.show(),
                rebuildable_text(entry.ignored, entry.caches)
            ),
            (true, false) => format!("carry {}", entry.carry.show()),
        };
        out.push_str(&format!("  {}: {sizes}\n", entry.name));
        if let Some(note) = &entry.note {
            out.push_str(&format!("    {note}\n"));
        }
    }
}

fn rebuildable_text(ignored: Size, caches: Size) -> String {
    format!(
        "rebuildable {} (ignored {}, tool caches {})",
        ignored.plus(caches).show(),
        ignored.show(),
        caches.show()
    )
}

fn holders_text(holders: &[String]) -> String {
    match holders.is_empty() {
        true => String::new(),
        false => format!(", used by {}", holders.join(", ")),
    }
}

fn render(
    root: &str,
    entries: &[Entry],
    unopened: u64,
    docker: &Result<Docker, String>,
    free: Option<u64>,
) -> String {
    let mut out = format!(
        "What moving this whole skein would involve\n\n{root} holds {} entries. Known only from a record: {}.\n",
        entries.iter().filter(|e| e.on_disk).count(),
        entries.iter().filter(|e| !e.on_disk).count(),
    );
    section(
        &mut out,
        "Boxes with a checkout and a record",
        entries,
        Shape::Box,
    );
    section(
        &mut out,
        "Checkouts with no record: real work that nothing lists",
        entries,
        Shape::CheckoutNoRecord,
    );
    section(
        &mut out,
        "Records with no checkout: a start would clone a new box, so never start these",
        entries,
        Shape::RecordNoCheckout,
    );
    section(
        &mut out,
        "Directories with no tree: `skein save` does not carry these",
        entries,
        Shape::NoTree,
    );
    section(
        &mut out,
        "Not directories: listed so nothing is skipped",
        entries,
        Shape::NotADirectory,
    );

    let mut carry = Size::ZERO;
    let mut ignored = Size::ZERO;
    let mut caches = Size::ZERO;
    let mut cache_kept = Size::ZERO;
    let mut skein_cache = Size::ZERO;
    for entry in entries {
        carry = carry.plus(entry.carry);
        ignored = ignored.plus(entry.ignored);
        caches = caches.plus(entry.caches);
        cache_kept = cache_kept.plus(entry.cache_carried);
        skein_cache = skein_cache.plus(entry.skein_cache);
    }
    let rebuild = ignored.plus(caches);
    out.push_str(&format!(
        "\nBox directories: {} to carry, {}.\n\
         Rebuildable is what a box's own git ignores, plus the named tool caches. Ignored files can \
         include hand-made ones such as .env.\n",
        carry.show(),
        rebuildable_text(ignored, caches)
    ));
    if cache_kept != Size::ZERO {
        out.push_str(&format!(
            "Carried from home/.cache: {}, including skein's own session files ({}). Only the \
             named tool caches there count as rebuildable.\n",
            cache_kept.show(),
            skein_cache.show()
        ));
    }

    out.push_str("\nDocker\n");
    let docker_carry = match docker {
        Err(why) => {
            out.push_str(&format!(
                "  Docker did not answer ({}). What it holds is unknown, not empty.\n",
                plain(why)
            ));
            Size::unknown()
        }
        Ok(found) => {
            let mut sum = Size::ZERO;
            if found.named.is_empty() && found.anonymous.is_empty() && found.images.is_empty() {
                out.push_str("  Docker answered: no volumes and no locally built images.\n");
            }
            for (title, list) in [
                ("Named volume", &found.named),
                ("ANONYMOUS volume", &found.anonymous),
            ] {
                for (name, size, holders) in list {
                    sum = sum.plus(*size);
                    out.push_str(&format!(
                        "  {title} {name}: {}{}\n",
                        size.show(),
                        holders_text(holders)
                    ));
                }
            }
            for (name, size) in &found.images {
                sum = sum.plus(*size);
                out.push_str(&format!(
                    "  Image with no registry digest {name}: {}\n",
                    size.show()
                ));
            }
            if found.untagged > 0 {
                out.push_str(&format!(
                    "  {} untagged image layer(s) are not counted.\n",
                    found.untagged
                ));
            }
            sum
        }
    };

    let thin = carry.plus(docker_carry);
    let full = thin.plus(rebuild);
    out.push_str(&format!(
        "\nDisk\n  Free: {}. A move must leave {} free.\n  \
         Thin copy (rebuildable left behind): needs {} plus the floor, {}.\n  \
         Full copy: needs {} plus the floor, {}.\n",
        free.map_or("unknown".to_string(), human),
        human(FLOOR_KB),
        thin.show(),
        verdict(thin, free),
        full.show(),
        verdict(full, free),
    ));

    out.push_str(
        "\nNever moves\n  Claude logins, GitHub and git tokens, service API tokens, private keys, \
         and skein's own secrets.\n",
    );
    if unopened > 0 {
        out.push_str(&format!(
            "  {unopened} credential location(s) were left unopened and are not in these sizes.\n"
        ));
    }
    out.push_str("\nNothing was changed.");
    out
}

/// The report `skein migrate plan` prints.
pub fn migrate_plan() -> Result<String, String> {
    let sandbox = crate::config::load_config()
        .fleet_sandbox
        .trim()
        .to_string();
    let (entries, unopened) = survey(&sandbox)
        .map_err(|why| format!("could not read the fleet: {why}. Nothing was changed."))?;
    let free = available_kb(&crate::config::canonical_home());
    Ok(render(
        &fleet_root(),
        &entries,
        unopened,
        &ask_docker(),
        free,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_size_is_never_read_as_a_fit() {
        let free = Some(FLOOR_KB + 100);
        assert_eq!(verdict(Size::known(100), free), "fits");
        assert_eq!(verdict(Size::known(101), free), "does not fit");
        // Fails if `verdict` treats an open-ended size as its lower bound.
        assert_eq!(
            verdict(Size { low: 1, high: None }, free),
            "cannot say, because some sizes are unknown"
        );
        // Known already to be too big, whatever the unknown part turns out to be.
        assert_eq!(
            verdict(
                Size {
                    low: 101,
                    high: None
                },
                free
            ),
            "does not fit"
        );
        assert_eq!(
            verdict(Size::known(1), None),
            "cannot say, because the free space could not be read"
        );
    }

    #[test]
    fn a_range_too_narrow_to_display_reads_as_about() {
        let gb = 1024 * 1024;
        // Fails if the range prints as `between 84.0 GB and 84.0 GB`.
        assert_eq!(
            Size {
                low: 84 * gb,
                high: Some(84 * gb + 1024)
            }
            .show(),
            "about 84.0 GB"
        );
        assert_eq!(
            Size {
                low: 84 * gb,
                high: Some(85 * gb)
            }
            .show(),
            "unknown (between 84.0 GB and 85.0 GB)"
        );
    }

    #[test]
    fn taking_an_unknown_part_out_leaves_a_range() {
        let total = Size::known(100);
        assert_eq!(total.less(Size::known(30)), Size::known(70));
        // Fails if an unbounded rebuildable size is subtracted as zero.
        assert_eq!(
            total.less(Size {
                low: 30,
                high: None
            }),
            Size {
                low: 0,
                high: Some(70)
            }
        );
    }

    #[test]
    fn docker_sizes_are_decimal_and_junk_is_not_zero() {
        assert_eq!(docker_kb("0B"), Some(0));
        assert_eq!(docker_kb("2kB"), Some(2));
        assert_eq!(docker_kb("1.5GB"), Some(1_464_844));
        assert_eq!(docker_kb("N/A"), None);
    }

    /// SKEIN-1635: the file that says which credential serves which repository travels, and the
    /// credentials it names do not.
    #[test]
    fn the_record_of_identities_moves_and_the_tokens_it_names_do_not() {
        let home = Path::new("/v/skein");
        let moves = |name: &str, parent: &Path| !never_moves(OsStr::new(name), parent);
        // Fails if `identities.json` is added to the list: `repos.json` travels naming its ids.
        assert!(moves("identities.json", home));
        assert!(moves(
            "identities.json",
            &crate::state::home::repo_store(home, "proj")
        ));
        assert!(moves("config.json", home));
        // The secrets beside it, so the test is not satisfied by a list that matches nothing.
        assert!(!moves("github-pats", home));
        assert!(!moves("github-read-token", home));
        assert!(!moves("api-token", home));
    }

    /// **In a box's checkout a name is not enough to stay behind, and a login still stays**
    /// (SKEIN-2159).
    ///
    /// What fails it: `never_moves` asked in a checkout (the first list stays); a rule of
    /// `holds_login` dropped, the rule of a `.skein` in it, or a `.pem` taken for public by default
    /// (the second goes).
    #[test]
    fn a_checkout_keeps_back_logins_and_private_keys_and_nothing_else() {
        let key = |label: &str| format!("-----BEGIN {label}-----\nMA==\n");
        let stays = |path: &str, text: &str| {
            let path = Path::new(path);
            let public = || public_pem(Ok(text.as_bytes().to_vec()));
            stays_of_checkout(path.file_name().unwrap(), path.parent().unwrap(), public)
        };
        for goes in [
            "tokens",
            "src/tokens",
            "git-tokens",
            "github-pats",
            "github-pats.json",
            "api-token",
            "github-read-token",
            "src/fleet-agent.rs",
            "warden/secret",
            "private",
            ".ssh/id_ed25519.pub",
        ] {
            assert!(!stays(goes, ""), "{goes} stayed");
        }
        assert!(!stays("certifi/cacert.pem", &key("CERTIFICATE")));
        assert!(!stays("jwt.pem", &key("PUBLIC KEY")));
        for login in [
            ".claude/.credentials.json",
            ".credentials-old",
            "home/.claude.json",
            ".git-credentials",
            ".netrc",
            ".ssh/id_ed25519",
            ".aws/credentials",
            ".config/gh/hosts.yml",
            ".config/sync/env",
            ".skein/private",
            ".skein/tokens",
            "sub/.skein/github-pats",
            ".skein/api-token",
        ] {
            assert!(stays(login, ""), "{login} went");
        }
        assert!(stays(".skein/agent.pem", &key("CERTIFICATE")));
        for private in [
            key("PRIVATE KEY"),
            key("CERTIFICATE") + &key("RSA PRIVATE KEY"),
            key("OPENSSH PRIVATE KEY"),
            "0\u{82}\u{4}".into(),
            String::new(),
        ] {
            assert!(stays("server.pem", &private), "{private:?} went");
        }
        assert!(!public_pem(Err(std::io::Error::other("unreadable"))));

        let within = |path| within_checkout(Path::new(path));
        assert_eq!(within("web-one/tree"), Some(Path::new("")));
        assert_eq!(within("web-one/tree/a/b"), Some(Path::new("a/b")));
        for other in ["web-one", "web-one/tree-2/a", ".skein/tree/a"] {
            assert_eq!(within(other), None, "{other}");
        }
    }
}
