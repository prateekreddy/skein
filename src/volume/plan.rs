//! What of a skein a backup or a move never carries, and what it can leave to be made again. It only
//! reads.

use crate::fleet::DOWNLOAD_CACHES;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Room a backup must leave free on the fleet's own disk.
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

/// A name that is a credential's, or a place for them, outside a box's checkout.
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

/// Whether anything under `path`, which is in a checkout, holds its own git history. No link is
/// followed, no other filesystem entered, and nothing that stays behind ([`stays_of_checkout`]).
pub(super) fn holds_git_history(path: &Path) -> bool {
    let Ok(top) = fs::symlink_metadata(path) else {
        return false;
    };
    let mut dirs = vec![path.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if name == ".git" {
                return true;
            }
            let within = dir.strip_prefix(path).unwrap_or(&dir);
            let inside = |meta: fs::Metadata| meta.is_dir() && meta.dev() == top.dev();
            if !stays_of_checkout(&name, within, || true) && entry.metadata().is_ok_and(inside) {
                dirs.push(entry.path());
            }
        }
    }
    false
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

/// One line of terminal text from a name something else chose.
pub(super) fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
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

fn is_anonymous(volume: &str) -> bool {
    volume.len() == 64
        && volume
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Docker's volumes and locally built images by name, for saying what a bundle does not hold.
/// `Err` is Docker not answering, which is never the same as Docker holding nothing.
pub(super) fn docker_names() -> Result<(Vec<String>, Vec<String>), String> {
    let volumes = docker(&["volume", "ls", "--format", "{{.Name}}"])?;
    let format = "{{.Digest}}\t{{.Repository}}:{{.Tag}}";
    let images = docker(&["image", "ls", "--digests", "--format", format])?;
    let mut volumes: Vec<String> = volumes
        .lines()
        .map(|line| plain(line.trim()))
        .filter(|name| !name.is_empty())
        .collect();
    // The named ones first: an anonymous one says nothing to a person.
    volumes.sort_by_key(|name| is_anonymous(name));
    let images = images
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (digest, image) = (fields.next()?, fields.next()?);
            // One with a digest is a registry's, and one with no tag is a layer of another.
            (digest == "<none>" && image != "<none>:<none>").then(|| plain(image))
        })
        .collect();
    Ok((volumes, images))
}

#[cfg(test)]
mod tests {
    use super::*;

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
