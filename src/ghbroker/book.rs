//! What the broker knows about each box: the key it is known by, the placeholders it holds, and the
//! real token behind each placeholder.
//!
//! **Two halves, one per side of the wall.**
//!
//! * **In the box**, `git-tokens/` keeps exactly the layout the credential helper and the `gh` shim
//!   already read (`<owner>%2F<name>`, `read/<owner>%2F<name>`, `read/<owner>`, `read/_any`), and each file holds a
//!   placeholder instead of a token: [`PREFIX`] and 64 hex characters from the kernel. Neither the
//!   helper nor the shim changes; what they hand git and gh is now worthless anywhere but the broker.
//! * **Outside every box**, under `private/ghbroker/boxes/<box>/`, the real token for each of those
//!   files sits at the same relative name under `tokens/`, and `key` is the box's proxy key, which
//!   the box's start puts in the box's `HTTPS_PROXY` so the broker knows which box a connection is from.
//!
//! **The box-side file is what says a placeholder is live.** [`resolve`] looks the offered value up
//! among the files in the box's own `git-tokens/`, which the box sees read-only, and only then
//! reads the real token at the same name. So every withdrawal `gitgate::refresh_tokens` already
//! makes (a file removed when a grant ends, a credential is forgotten or a repository is archived)
//! is also the placeholder's revocation, with nothing more to keep in step. [`sweep`] then removes
//! the host-side tokens left behind, so they do not outlive the files they stood behind.
//!
//! **A placeholder is per box and per file.** It is kept across refreshes, so a git process that
//! read it a moment before a rotation still works, and made again whenever its file was gone. A
//! placeholder offered through another box's proxy key is looked for among that other box's files,
//! where it is not, so a value copied out of one box is worthless in the next.

use super::hosts::About;
use crate::secret::Secret;
use std::path::{Path, PathBuf};

/// What every placeholder starts with, so the broker can tell one from a token somebody set on
/// purpose, and a person reading a box's files can tell what it is.
pub const PREFIX: &str = "skein_ph_";

/// What a placeholder may be swapped in for: the repository, owner or reach its file was placed for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    /// A token for one repository, `owner/name` in lower case: one to push with, or one that only
    /// reads. Which it is, GitHub holds the token to; the broker sends the one that was placed.
    Repo(String),
    /// A read token for one owner's installation, lower case.
    Owner(String),
    /// The optional read-only token, which may read anything it reaches.
    Any,
}

/// Whether a request is within a [`Scope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Within {
    Yes,
    No,
    /// It is if GitHub's repository with this number is, which only GitHub can say.
    IfRepository(u64),
}

impl Scope {
    /// The scope by the name its repository has now.
    pub fn now(&self, names: &crate::state::github_names::Names) -> Scope {
        match self {
            Scope::Repo(slug) => Scope::Repo(names.present(slug).to_ascii_lowercase()),
            other => other.clone(),
        }
    }

    /// Whether a request about `about` (from [`super::hosts::about`]) is within this scope: its path
    /// names a repository in it, or is an endpoint listed as naming none, which GitHub bounds by the
    /// token's own reach. A path that does not read as either is outside every scope but
    /// [`Scope::Any`], which covers all the token reaches and so every path that reads plainly.
    pub fn allows(&self, about: &About) -> Within {
        let yes = match (about, self) {
            (About::Unclear(_), _) => false,
            (_, Scope::Any) | (About::NoRepo, _) => true,
            (About::RepoId(id), _) => return Within::IfRepository(*id),
            (About::Unlisted(_), _) => false,
            (About::Repo(repo), Scope::Repo(slug)) => repo == slug,
            (About::Repo(repo), Scope::Owner(owner)) => {
                repo.split('/').next() == Some(owner.as_str())
            }
        };
        match yes {
            true => Within::Yes,
            false => Within::No,
        }
    }

    /// What it covers, in a sentence.
    pub fn says(&self) -> String {
        match self {
            Scope::Repo(slug) => slug.clone(),
            Scope::Owner(owner) => format!("{owner}'s repositories"),
            Scope::Any => "everything".into(),
        }
    }
}

/// A placeholder the broker recognised, and what it stands for.
pub struct Resolved {
    pub scope: Scope,
    pub token: Secret,
}

/// The broker's own directory: `private/ghbroker/`.
pub fn dir(home: &Path) -> PathBuf {
    crate::state::home::ghbroker(home)
}

pub(super) fn box_dir(home: &Path, box_name: &crate::util::Name) -> PathBuf {
    box_dir_in(&dir(home), box_name)
}

fn box_dir_in(broker: &Path, box_name: &crate::util::Name) -> PathBuf {
    // state-paths: `boxes/` under the broker's own `private/ghbroker/`, not the home's.
    broker.join("boxes").join(box_name.as_str())
}

/// Where a box's key is, in the broker's directory.
pub(crate) fn key_in(broker: &Path, box_name: &crate::util::Name) -> PathBuf {
    box_dir_in(broker, box_name).join("key")
}

fn real_tokens(home: &Path, box_name: &crate::util::Name) -> PathBuf {
    box_dir(home, box_name).join("tokens")
}

fn box_tokens(home: &Path, box_name: &crate::util::Name) -> PathBuf {
    crate::state::boxes::git_tokens(home, box_name.as_str())
}

/// Whether `value` has the shape of a placeholder. Says nothing about whether it is live.
pub fn is_placeholder(value: &str) -> bool {
    value.len() == PREFIX.len() + 64
        && value.starts_with(PREFIX)
        && value[PREFIX.len()..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn random_hex(bytes: usize) -> Result<String, String> {
    use std::io::Read as _;
    let mut raw = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut raw))
        .map_err(|e| format!("no randomness available for a placeholder: {e}"))?;
    let out = raw.iter().map(|b| format!("{b:02x}")).collect();
    raw.fill(0);
    Ok(out)
}

/// `box_file`'s name relative to the box's `git-tokens/`, refused when it is not under it or would
/// climb out of it.
fn relative(home: &Path, box_name: &crate::util::Name, box_file: &Path) -> Result<PathBuf, String> {
    let rel = box_file
        .strip_prefix(box_tokens(home, box_name))
        .map_err(|_| {
            format!(
                "{} is not in {}'s token directory",
                box_file.display(),
                box_name.as_str()
            )
        })?;
    if rel
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(format!("{} is not a plain token name", rel.display()));
    }
    Ok(rel.to_path_buf())
}

/// Place `token` for `box_name` behind the box-side file `box_file`: the token under
/// `private/ghbroker/`, and a placeholder in the box. The token first, so a placeholder the box can
/// read always has a token behind it.
pub fn place(
    home: &Path,
    box_name: &crate::util::Name,
    box_file: &Path,
    token: &Secret,
) -> Result<(), String> {
    let rel = relative(home, box_name, box_file)?;
    let real = real_tokens(home, box_name).join(&rel);
    crate::secret::make_dir(real.parent().unwrap_or(&real))?;
    crate::secret::write(&real, token)?;
    let kept = std::fs::read_to_string(box_file)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| is_placeholder(s));
    let placeholder = match kept {
        Some(p) => p,
        None => format!("{PREFIX}{}", random_hex(32)?),
    };
    crate::secret::write_for_box(box_file, &Secret::new(placeholder))
}

/// Rename a file under box `box_name`'s token directory, and the token kept behind it.
pub fn rename(
    home: &Path,
    box_name: &crate::util::Name,
    from: &Path,
    to: &Path,
) -> Result<(), String> {
    let real = real_tokens(home, box_name);
    let behind = |file: &Path| relative(home, box_name, file).map(|rel| real.join(rel));
    let (was, now) = (behind(from)?, behind(to)?);
    if was.is_file() {
        std::fs::rename(&was, &now).map_err(|e| format!("{}: {e}", was.display()))?;
    }
    std::fs::rename(from, to).map_err(|e| format!("{}: {e}", from.display()))
}

/// The token `box_file` in `box_name`'s token directory gives it: the one in it, or the one behind
/// the placeholder in it. `None` when there is none, or it cannot be read.
pub fn token_behind(home: &Path, box_name: &crate::util::Name, box_file: &Path) -> Option<Secret> {
    let boxed = std::fs::read_to_string(box_file).ok()?;
    let file = match is_placeholder(boxed.trim()) {
        true => real_tokens(home, box_name).join(relative(home, box_name, box_file).ok()?),
        false => box_file.to_path_buf(),
    };
    crate::secret::read(&file).ok().flatten()
}

/// Remove the host-side tokens whose box-side file is gone or no longer holds a placeholder, and
/// with them everything of a box that has no token directory at all. Answers what could not be
/// removed.
pub fn sweep(home: &Path, box_name: &crate::util::Name) -> Vec<String> {
    let real = real_tokens(home, box_name);
    let boxed = box_tokens(home, box_name);
    let mut problems = Vec::new();
    for rel in files_under(&real) {
        let live = std::fs::read_to_string(boxed.join(&rel))
            .map(|s| is_placeholder(s.trim()))
            .unwrap_or(false);
        if !live {
            if let Err(e) = crate::secret::forget(&real.join(&rel)) {
                problems.push(e);
            }
        }
    }
    problems
}

/// Every token name under `dir`: its files, and the files of its `read/`. The other directories
/// beside them (`why/`, `app/`) hold no tokens.
pub(crate) fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for (sub, prefix) in [
        (dir.to_path_buf(), PathBuf::new()),
        (dir.join("read"), PathBuf::from("read")),
    ] {
        let Ok(entries) = std::fs::read_dir(&sub) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                out.push(prefix.join(entry.file_name()));
            }
        }
    }
    out
}

fn scope_of(rel: &Path) -> Option<Scope> {
    let text = rel.to_str()?;
    match text.strip_prefix("read/") {
        Some("_any") => Some(Scope::Any),
        // Placed for one repository the box may only read, so it is worth that one and not all of
        // its owner's.
        Some(one) if one.contains("%2F") => {
            Some(Scope::Repo(one.replace("%2F", "/").to_ascii_lowercase()))
        }
        Some(owner) => Some(Scope::Owner(owner.to_ascii_lowercase())),
        None => {
            let slug = text.replace("%2F", "/").to_ascii_lowercase();
            slug.contains('/').then_some(Scope::Repo(slug))
        }
    }
}

/// The token `offered` stands for in `box_name`, if it is one of that box's live placeholders.
pub fn resolve(home: &Path, box_name: &crate::util::Name, offered: &str) -> Option<Resolved> {
    if !is_placeholder(offered) {
        return None;
    }
    let boxed = box_tokens(home, box_name);
    let mut found = None;
    // Every file is compared, and with a comparison that looks at every byte, so how long a lookup
    // takes does not say how close a guess came.
    for rel in files_under(&boxed) {
        let Ok(held) = crate::secret::read(&boxed.join(&rel)) else {
            continue;
        };
        if held.is_some_and(|h| h.same(offered)) && found.is_none() {
            found = Some(rel);
        }
    }
    let rel = found?;
    let scope = scope_of(&rel)?;
    let token = crate::secret::read(&real_tokens(home, box_name).join(&rel)).ok()??;
    Some(Resolved { scope, token })
}

/// The key `box_name` is known to the broker by, made if it has none.
pub fn box_key(home: &Path, box_name: &crate::util::Name) -> Result<Secret, String> {
    let path = key_in(&dir(home), box_name);
    if let Some(key) = crate::secret::read(&path)? {
        return Ok(key);
    }
    crate::secret::make_dir(&box_dir(home, box_name))?;
    crate::secret::mint(&path, 32)
}

/// `box_name`'s key in the broker directory `broker` ([`dir`]), as a box's start reads it: `None`
/// when there is none, or it cannot be read.
pub fn key_of(broker: &Path, box_name: &crate::util::Name) -> Option<Secret> {
    crate::secret::read(&key_in(broker, box_name))
        .ok()
        .flatten()
}

/// Whether `offered` is `box_name`'s key. A box with no key yet has none to match.
pub fn key_matches(home: &Path, box_name: &crate::util::Name, offered: &str) -> bool {
    match crate::secret::read(&key_in(&dir(home), box_name)) {
        Ok(Some(key)) => key.same(offered),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> crate::util::Name {
        crate::util::Name::new(s).unwrap()
    }

    #[test]
    fn a_box_holds_a_placeholder_and_the_broker_resolves_it_to_the_token() {
        let home = crate::testutil::tempdir();
        let b = name("alpha");
        let file = box_tokens(&home, &b).join("o%2Fr");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        place(&home, &b, &file, &Secret::new("skein-test-real-token-1")).unwrap();
        let held = std::fs::read_to_string(&file).unwrap();
        assert!(is_placeholder(&held), "the box holds {held:?}");
        assert!(!held.contains("skein-test-real-token-1"));
        let got = resolve(&home, &b, &held).expect("the placeholder resolves");
        assert_eq!(got.token.expose(), "skein-test-real-token-1");
        assert_eq!(got.scope, Scope::Repo("o/r".into()));
        // Placed again, as a refresh rotates the token: the same placeholder, the new token.
        place(&home, &b, &file, &Secret::new("skein-test-real-token-2")).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), held);
        assert_eq!(
            resolve(&home, &b, &held).unwrap().token.expose(),
            "skein-test-real-token-2"
        );
    }

    #[test]
    fn a_withdrawn_file_or_another_box_makes_the_placeholder_worthless() {
        let home = crate::testutil::tempdir();
        let (a, b) = (name("alpha"), name("beta"));
        let file = box_tokens(&home, &a).join("read").join("_any");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::create_dir_all(box_tokens(&home, &b)).unwrap();
        place(&home, &a, &file, &Secret::new("skein-test-read")).unwrap();
        let held = std::fs::read_to_string(&file).unwrap();
        assert!(
            resolve(&home, &b, &held).is_none(),
            "another box resolved alpha's placeholder"
        );
        std::fs::remove_file(&file).unwrap();
        assert!(
            resolve(&home, &a, &held).is_none(),
            "a withdrawn placeholder still resolves"
        );
        assert!(sweep(&home, &a).is_empty());
        assert!(
            files_under(&real_tokens(&home, &a)).is_empty(),
            "the token outlived its file"
        );
    }

    /// A token placed for one repository a box may only read is sent for that one and no other of its
    /// owner's (SKEIN-2153). What fails it: the file read as an owner's, whose name it begins with.
    #[test]
    fn a_token_for_reading_one_repository_is_worth_that_one() {
        let home = crate::testutil::tempdir();
        let b = name("alpha");
        let file = box_tokens(&home, &b).join("read/O%2FLib");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        place(&home, &b, &file, &Secret::new("skein-test-read-lib")).unwrap();
        let held = std::fs::read_to_string(&file).unwrap();
        let got = resolve(&home, &b, &held).expect("the placeholder resolves");
        assert_eq!(got.token.expose(), "skein-test-read-lib");
        assert_eq!(got.scope, Scope::Repo("o/lib".into()));
    }

    /// What fails it: a path that does not read as a listed endpoint allowed, or a repository by
    /// its number allowed without asking whose it is.
    #[test]
    fn scopes_hold_their_repositories() {
        let one = Scope::Repo("o/r".into());
        let owner = Scope::Owner("o".into());
        let repo = |s: &str| About::Repo(s.into());
        assert_eq!(one.allows(&repo("o/r")), Within::Yes);
        assert_eq!(one.allows(&repo("o/other")), Within::No);
        assert_eq!(owner.allows(&repo("o/x")), Within::Yes);
        assert_eq!(owner.allows(&repo("p/x")), Within::No);
        assert_eq!(Scope::Any.allows(&repo("p/x")), Within::Yes);
        for scope in [&one, &owner] {
            assert_eq!(scope.allows(&About::NoRepo), Within::Yes);
            assert_eq!(scope.allows(&About::RepoId(7)), Within::IfRepository(7));
            assert_eq!(scope.allows(&About::Unlisted("x".into())), Within::No);
            assert_eq!(scope.allows(&About::Unclear("x".into())), Within::No);
        }
        assert_eq!(Scope::Any.allows(&About::RepoId(7)), Within::Yes);
        assert_eq!(Scope::Any.allows(&About::Unlisted("x".into())), Within::Yes);
        assert_eq!(Scope::Any.allows(&About::Unclear("x".into())), Within::No);
    }

    #[test]
    fn a_box_key_is_kept_and_only_it_matches() {
        let home = crate::testutil::tempdir();
        let b = name("alpha");
        let key = box_key(&home, &b).unwrap();
        assert_eq!(box_key(&home, &b).unwrap().expose(), key.expose());
        assert!(key_matches(&home, &b, key.expose()));
        assert!(!key_matches(&home, &b, "guess"));
        assert!(!key_matches(&home, &name("beta"), key.expose()));
    }
}
