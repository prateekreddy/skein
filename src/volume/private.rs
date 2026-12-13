//! The start-up move of skein's own credentials into `$SKEIN_HOME/private/` (SKEIN-1152).
//!
//! Every credential skein keeps for itself on the volume used to sit at the top of `$SKEIN_HOME`,
//! each under a name of its own, and [`crate::secret::write`] now refuses a path with no `private`
//! component. A volume written by an older skein still has them at the top, so the server moves each
//! one in, once, before anything reads it. There is no reading from the old place afterwards: the
//! move is the whole of the upgrade.

/// What moved into `private/`, each under the same name it had at the top of `$SKEIN_HOME`.
///
/// Each module names its own file under [`crate::config::private_dir`]; this is the one list of
/// what an older volume holds at the top instead, which only the move below has any business
/// reading. `every_credential_writer_writes_under_private_at_the_name_the_move_uses` fails if a
/// writer and this list disagree.
pub const MOVED: &[&str] = &[
    // The cockpit's API token (`apiauth`).
    "api-token",
    // The stored GitHub tokens, one file per credential id (`gitgate::credentials`).
    "github-pats",
    // The optional read-only GitHub token (`gitgate::read_pat`).
    "github-read-token",
    // The GitHub App's private key, when the settings name no other path (`gitgate::mint`).
    "github-app.pem",
    // Each tracker connection's personal token (`tracking`).
    "tokens",
    // The fleet's kept copy of its agent login (`fleet::fleet_home_dir`).
    "fleet-home",
];

/// Move each of [`MOVED`] from the top of `$SKEIN_HOME` into `private/`. Returns one line per thing
/// it did; empty when there was nothing to move, which is every start after the first.
///
/// **A rename, so nothing is copied**: a credential is never in two places, not even for the length
/// of a copy. `$SKEIN_HOME` and its `private/` are one directory tree on one filesystem.
///
/// **When both exist, the one under `private/` is kept and the old one is left where it is**, and
/// the line says so. That happens only when something wrote the new place before this ran — a
/// `skein` command between the upgrade and the server's restart, minting an API token — and which
/// of the two a person wants is not something to guess at by deleting one.
///
/// The App's key path in `config.json` is cleared when it names the old default, since that is
/// where the key no longer is; empty means the default, which is now under `private/`.
pub fn move_into_private() -> Result<Vec<String>, String> {
    let home = crate::config::skein_home();
    let private = crate::config::private_dir_in(&home);
    let mut said = Vec::new();
    for name in MOVED {
        let old = home.join(name);
        if std::fs::symlink_metadata(&old).is_err() {
            continue;
        }
        let new = private.join(name);
        if std::fs::symlink_metadata(&new).is_ok() {
            said.push(format!(
                "{} and {} both exist; skein uses the second. Delete the first once you are sure \
                 it is not the one you meant",
                old.display(),
                new.display()
            ));
            continue;
        }
        crate::secret::make_dir(&private)?;
        std::fs::rename(&old, &new)
            .map_err(|e| format!("moving {} to {}: {e}", old.display(), new.display()))?;
        said.push(format!("moved {} to {}", old.display(), new.display()));
    }
    let old_key = home.join("github-app.pem");
    let named_old_key =
        crate::config::load_config().github_app_key.trim() == old_key.to_string_lossy();
    if named_old_key {
        crate::config::update_config(|c| {
            c.github_app_key = String::new();
            Ok(())
        })?;
        said.push(format!(
            "the settings named the App's key at {}; they now name the default, {}",
            old_key.display(),
            private.join("github-app.pem").display()
        ));
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Every file under `dir`, relative to it, with its bytes.
    fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(at) = stack.pop() {
            for e in fs::read_dir(&at).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push((
                        p.strip_prefix(dir).unwrap().to_path_buf(),
                        fs::read(&p).unwrap(),
                    ));
                }
            }
        }
        out.sort();
        out
    }

    /// An older volume: each credential at the top of `$SKEIN_HOME`, where skein wrote it before.
    fn old_volume(home: &Path) {
        fs::write(home.join("api-token"), "skein-test-api").unwrap();
        fs::create_dir_all(home.join("github-pats")).unwrap();
        fs::write(home.join("github-pats/me-tok"), "skein-test-pat").unwrap();
        fs::write(home.join("github-read-token"), "skein-test-read").unwrap();
        fs::write(home.join("github-app.pem"), "skein-test-pem").unwrap();
        fs::create_dir_all(home.join("tokens")).unwrap();
        fs::write(home.join("tokens/shared"), "skein-test-plane").unwrap();
        fs::create_dir_all(home.join("fleet-home/.claude")).unwrap();
        fs::write(home.join("fleet-home/.claude/.credentials.json"), "{}").unwrap();
        for name in MOVED {
            assert!(home.join(name).exists(), "the fixture lacks {name}");
        }
    }

    /// **An older volume's credentials are under `private/` after one start, byte for byte, and
    /// nothing of them is left at the top.** A second start finds nothing to do.
    #[test]
    fn an_older_volumes_credentials_are_moved_into_private_once() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        old_volume(&home);
        crate::config::update_config(|c| {
            c.github_app_key = home.join("github-app.pem").to_string_lossy().into_owned();
            Ok(())
        })
        .unwrap();
        let before: Vec<_> = MOVED
            .iter()
            .map(|n| {
                let p = home.join(n);
                if p.is_dir() {
                    contents(&p)
                } else {
                    vec![(PathBuf::new(), fs::read(&p).unwrap())]
                }
            })
            .collect();

        let said = move_into_private().unwrap();

        let private = home.join("private");
        for (name, was) in MOVED.iter().zip(&before) {
            assert!(!home.join(name).exists(), "{name} is still at the top");
            let p = private.join(name);
            let now = if p.is_dir() {
                contents(&p)
            } else {
                vec![(PathBuf::new(), fs::read(&p).unwrap())]
            };
            assert_eq!(&now, was, "{name} did not arrive as it was");
            assert!(said.iter().any(|l| l.contains(name)), "{name}: {said:?}");
        }
        assert_eq!(mode(&private), 0o700, "private/ was made open");
        assert_eq!(
            crate::config::load_config().github_app_key,
            "",
            "the settings still name the key where it no longer is"
        );
        assert!(
            move_into_private().unwrap().is_empty(),
            "a second start moved something"
        );
    }

    /// Something wrote the new place first: it is kept, the old one is left, and the line says so.
    #[test]
    fn a_credential_already_under_private_is_kept_and_the_old_one_left() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        fs::write(home.join("api-token"), "skein-test-old").unwrap();
        fs::create_dir_all(home.join("private")).unwrap();
        fs::write(home.join("private/api-token"), "skein-test-new").unwrap();

        let said = move_into_private().unwrap();

        assert_eq!(
            fs::read_to_string(home.join("private/api-token")).unwrap(),
            "skein-test-new"
        );
        assert_eq!(
            fs::read_to_string(home.join("api-token")).unwrap(),
            "skein-test-old"
        );
        assert!(
            said.len() == 1 && said[0].contains("both exist"),
            "{said:?}"
        );
    }

    /// **Each credential is written under `private/`, 0600, by its own module's writer, at the name
    /// [`MOVED`] moves an older one to.** One per kind: the API token, a stored GitHub token, the
    /// read token, a tracker connection's token. The App key is `gitgate::appsetup`'s test, which
    /// needs a fake GitHub; the kept login's path is asserted, since its writer needs a sandbox.
    #[test]
    fn every_credential_writer_writes_under_private_at_the_name_the_move_uses() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        let private = home.join("private");

        crate::apiauth::token().unwrap();
        crate::gitgate::set_credential_token("me-tok", "skein-test-pat").unwrap();
        crate::gitgate::set_read_pat("skein-test-read").unwrap();
        crate::tracking::set_connection_token("shared", "skein-test-plane").unwrap();

        for file in [
            "api-token",
            "github-pats/me-tok",
            "github-read-token",
            "tokens/shared",
        ] {
            let at = private.join(file);
            assert!(at.is_file(), "{file} was not written under private/");
            assert_eq!(mode(&at), 0o600, "{file} is not owner-only");
            let top = file.split('/').next().unwrap();
            assert!(MOVED.contains(&top), "{top} is written but never moved in");
            assert!(
                !home.join(top).exists(),
                "{top} was written at the top as well"
            );
        }
        assert_eq!(mode(&private), 0o700);
        assert_eq!(
            crate::fleet::fleet_home_dir(),
            private.join("fleet-home"),
            "the kept login is not where the move puts it"
        );
        assert!(MOVED.contains(&"fleet-home") && MOVED.contains(&"github-app.pem"));
    }
}
