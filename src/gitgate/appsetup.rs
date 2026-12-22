//! Setting up the GitHub App from the identities page (SKEIN-1683): its id and private key entered
//! in the cockpit, checked with GitHub before either is kept, and the address that installs it.
//!
//! Before this the id was typed into the settings and the key placed by hand at `github-app.pem`
//! in skein's home ([`app_credentials`] reads both). Both are still where they are kept: the id,
//! which is public, in `config.json`, and the key in its own file, 0600, read only by `openssl`
//! ([`sign_jwt`]). What this adds is the way in, and one more public field beside the id, the App's
//! `slug`, which is what its install link is made from.
//!
//! **The key is never said back.** It arrives once in a request body, is written to a file at
//! 0600 before anything else reads it, and every error below names what is wrong with it without
//! quoting any of it. Nothing returns it, and nothing logs it.

use super::*;

/// The most a private key the page sends may be. GitHub's are RSA 2048, about 1.7 KB as PEM; this
/// leaves room for a 4096-bit key and refuses a pasted file that is something else entirely.
const MOST_KEY_BYTES: usize = 16 * 1024;

/// What setting up the App found out from GitHub, for the page to say and link. No part of the key.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AppSetUp {
    /// The App's numeric id, as entered and as GitHub confirmed it.
    pub app_id: String,
    /// Its name in GitHub's addresses.
    pub slug: String,
    /// Its name as GitHub shows it.
    pub name: String,
    /// The account that owns it.
    pub owner: String,
    /// Where the owner installs it on their repositories ([`app_install_url`]).
    pub install_url: String,
    /// The identity it was put under, when one was named.
    pub identity: Option<String>,
}

/// The address that installs the App called `slug` on GitHub, or `None` when `slug` is not a name
/// GitHub gives an App. Checked rather than trusted because the page draws it as a link, and the
/// slug is in `config.json`, which is the owner's to edit.
pub fn app_install_url(slug: &str) -> Option<String> {
    let slug = slug.trim();
    let named = !slug.is_empty()
        && slug.len() <= 100
        && slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    named.then(|| format!("https://github.com/apps/{slug}/installations/new"))
}

/// A private key as the page sent it, put back into the PEM form `openssl` reads, or why it is not
/// one. Whitespace inside the key is dropped and the lines rewrapped, because a key pasted into a
/// password field loses its line breaks on the way and is still the same key.
///
/// No error quotes the text: it may be the key, or most of it.
pub fn app_key_pem(text: &str) -> Result<String, String> {
    const WHOLE: &str =
        "Paste the whole .pem file GitHub gave you, from -----BEGIN to -----END, or \
                         choose the file.";
    if text.trim().is_empty() {
        return Err(format!("No private key was given. {WHOLE}"));
    }
    if text.len() > MOST_KEY_BYTES {
        return Err(format!(
            "That is longer than any GitHub App private key. {WHOLE}"
        ));
    }
    let after = text
        .split_once("-----BEGIN ")
        .map(|(_, rest)| rest)
        .ok_or_else(|| format!("That is not a private key. {WHOLE}"))?;
    let (label, rest) = after
        .split_once("-----")
        .ok_or_else(|| format!("That is not a whole private key. {WHOLE}"))?;
    let label = label.trim();
    if !["RSA PRIVATE KEY", "PRIVATE KEY"].contains(&label) {
        return Err(format!(
            "That is a PEM file, but not a private key: GitHub's begins -----BEGIN RSA PRIVATE \
             KEY-----. {WHOLE}"
        ));
    }
    let (body, _) = rest
        .split_once(&format!("-----END {label}-----"))
        .ok_or_else(|| format!("That private key is cut short: it has no END line. {WHOLE}"))?;
    let body: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    if body.is_empty()
        || !body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
    {
        return Err(format!(
            "That private key is damaged, or protected by a passphrase, which skein cannot use. \
             {WHOLE}"
        ));
    }
    let mut pem = format!("-----BEGIN {label}-----\n");
    for line in body.as_bytes().chunks(64) {
        pem.push_str(&String::from_utf8_lossy(line));
        pem.push('\n');
    }
    pem.push_str(&format!("-----END {label}-----\n"));
    Ok(pem)
}

/// **Set up the GitHub App this machine mints with, from its id and private key** (SKEIN-1683),
/// and put it under identity `identity` when one is named.
///
/// GitHub is asked first, `GET /app` with a JWT signed by the key, so a pair that does not belong
/// together is refused in words and nothing is kept: the key is written to a file of its own to be
/// signed with, and that file is removed on every refusal. Only once GitHub has answered as the
/// App with this id does the key replace `github-app.pem` and the id, its slug and an empty key
/// path go into the settings. An App set up before is replaced: there is one per machine.
pub fn set_up_app(app_id: &str, key: &str, identity: Option<&str>) -> Result<AppSetUp, String> {
    let app_id = app_id.trim();
    if app_id.is_empty() || !app_id.chars().all(|c| c.is_ascii_digit()) || app_id.len() > 20 {
        return Err(format!(
            "The App ID is the number GitHub shows on the App's settings page, under About{}.",
            if app_id.is_empty() {
                String::new()
            } else {
                format!(", not {app_id:?}")
            }
        ));
    }
    let identity = identity.map(str::trim).filter(|i| !i.is_empty());
    // Read whether or not one is named: the App's line in them is written last, after the key that
    // was here has been replaced.
    let known = load_identities()?;
    if let Some(id) = identity {
        if !known.identities.iter().any(|i| i.id == id) {
            return Err(super::identities::identity_gone(id));
        }
    }
    let pem = app_key_pem(key)?;
    let private = crate::config::private_dir();
    crate::secret::make_dir(&private)?;
    let checking = private.join(".github-app.pem.checking");
    crate::secret::write_bytes(&checking, pem.as_bytes())?;
    let found = ask_as_app(app_id, &checking);
    let app = match found {
        Ok(app) => app,
        Err(why) => {
            let _ = std::fs::remove_file(&checking);
            return Err(why);
        }
    };
    let key_path = app_key_default();
    if let Err(e) = std::fs::rename(&checking, &key_path) {
        let _ = std::fs::remove_file(&checking);
        return Err(format!("placing {}: {e}", key_path.display()));
    }
    crate::config::update_config(|c| {
        c.github_app_id = app_id.to_string();
        c.github_app_key = String::new();
        c.github_app_slug = app.slug.clone();
        Ok(())
    })?;
    if let Some(id) = identity {
        set_app_identity(id)?;
    }
    // The App's line names it by its id, and the id may be a new one.
    update_identities(|ids| {
        for c in ids
            .identities
            .iter_mut()
            .flat_map(|i| i.credentials.iter_mut())
            .filter(|c| c.id == APP_CREDENTIAL_ID)
        {
            c.label = format!("GitHub App {app_id}");
        }
        Ok(())
    })?;
    Ok(AppSetUp {
        install_url: app_install_url(&app.slug).unwrap_or_default(),
        identity: identity.map(str::to_string),
        ..app
    })
}

/// `GET /app` as the App `app_id` with the key at `key_path`: which App GitHub says the pair is.
fn ask_as_app(app_id: &str, key_path: &std::path::Path) -> Result<AppSetUp, String> {
    let jwt = sign_jwt(
        &jwt_claim(app_id, chrono::Utc::now().timestamp()),
        &key_path.to_string_lossy(),
    )
    .map_err(|_| {
        "openssl could not read that private key. Paste the whole .pem file GitHub gave you, or \
         choose the file."
            .to_string()
    })?;
    let app = crate::github::get_json_within("/app", &jwt, std::time::Duration::from_secs(15))
        .map_err(|why| {
            if why.contains(" 401") || why.contains(" 404") {
                format!(
                    "GitHub did not accept App ID {app_id} with this private key ({why}). The key \
                     is not that App's, or {app_id} is not its App ID: both are on the App's \
                     settings page on GitHub, the App ID under About and the keys under Private \
                     keys. Nothing was kept."
                )
            } else {
                format!("GitHub could not be asked whether this is App {app_id}: {why}. Nothing was kept.")
            }
        })?;
    let said = app
        .get("id")
        .and_then(|v| v.as_i64())
        .map(|n| n.to_string());
    if said.as_deref() != Some(app_id) {
        return Err(format!(
            "This private key is {}'s, not App {app_id}'s. Nothing was kept. Give App {app_id}'s \
             own key, which its settings page on GitHub makes under Private keys.",
            said.map(|n| format!("App {n}"))
                .unwrap_or_else(|| "another App".into())
        ));
    }
    let text = |pointer: &str| {
        app.pointer(pointer)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let slug = text("/slug");
    if app_install_url(&slug).is_none() {
        return Err(format!(
            "GitHub answered for App {app_id} without a name skein can link to. Nothing was kept."
        ));
    }
    Ok(AppSetUp {
        app_id: app_id.to_string(),
        name: text("/name"),
        owner: text("/owner/login"),
        install_url: String::new(),
        identity: None,
        slug,
    })
}

/// How long after GitHub could not be asked for the App's name [`app_slug`] waits before asking
/// again. `git-grants` is read every few seconds by an open page, and an App whose key is wrong or
/// a GitHub that is down would otherwise be asked on every read.
const ASK_SLUG_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Whom [`app_slug`] last could not ask GitHub about (skein's home and the App's id), and when.
static SLUG_ASK_FAILED: std::sync::Mutex<Option<(String, std::time::Instant)>> =
    std::sync::Mutex::new(None);

/// **The App's name in GitHub's addresses, which its install link is made from** (SKEIN-1709).
///
/// An App set up on the identities page had its name kept then ([`set_up_app`]). One whose id was
/// typed into the settings before that page existed has none, and its install link would be the
/// owner's own list of Apps, which does not list an App an organisation owns. So for that App
/// GitHub is asked once, `GET /app` as the App, and the name it answers is kept beside the id, the
/// same as setting it up again would keep it. Empty when no App is set up, its key cannot sign, or
/// GitHub could not be asked; asked again after [`ASK_SLUG_AGAIN_AFTER`], not on every read.
pub fn app_slug() -> String {
    let config = crate::config::load_config();
    if !config.github_app_slug.trim().is_empty() {
        return config.github_app_slug;
    }
    let Ok((app_id, key)) = app_credentials() else {
        return String::new();
    };
    // Keyed by skein's home and the App too, so a different App is asked at once.
    let asking = format!("{}\n{app_id}", crate::config::skein_home().display());
    let mut last = SLUG_ASK_FAILED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((who, when)) = last.as_ref() {
        if *who == asking && when.elapsed() < ASK_SLUG_AGAIN_AFTER {
            return String::new();
        }
    }
    match ask_as_app(&app_id, std::path::Path::new(&key)) {
        Ok(app) => {
            *last = None;
            let kept = crate::config::update_config(|c| {
                // Only for the App that was asked about, and only if nothing has named it since.
                if c.github_app_id.trim() == app_id && c.github_app_slug.trim().is_empty() {
                    c.github_app_slug = app.slug.clone();
                }
                Ok(())
            });
            if let Err(why) = kept {
                eprintln!("skein: the GitHub App's name could not be kept: {why}");
            }
            app.slug
        }
        Err(why) => {
            eprintln!("skein: GitHub could not be asked for App {app_id}'s name: {why}");
            *last = Some((asking, std::time::Instant::now()));
            String::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    /// A throwaway RSA key at `path`, made by openssl as GitHub's are.
    fn new_key(path: &std::path::Path) {
        let made = Command::new("openssl")
            .args(["genrsa", "-out"])
            .arg(path)
            .arg("2048")
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    /// A GitHub that is App 123, `skein-test-app`, owned by `acme`, and knows its key: `GET /app`
    /// is answered only for a JWT whose signature is the one `right_key` gives its claim, as
    /// GitHub checks it against the App's public key (RS256 signs deterministically, so signing
    /// the same claim again is the same check). Anything else is the 401 GitHub gives.
    fn github_knowing(right_key: std::path::PathBuf) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let jwt = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().trim_start_matches("Bearer ").to_string())
                    })
                    .unwrap_or_default();
                let signed = jwt
                    .rsplit_once('.')
                    .and_then(|(claim, _)| sign_jwt(claim, &right_key.to_string_lossy()).ok())
                    .is_some_and(|s| s.expose() == jwt);
                let (status, reply) = match (path.as_str(), signed) {
                    ("/app", true) => (
                        200,
                        r#"{"id":123,"slug":"skein-test-app","name":"skein test app","owner":{"login":"acme"}}"#,
                    ),
                    ("/app", false) => (
                        401,
                        r#"{"message":"A JSON web token could not be decoded"}"#,
                    ),
                    _ => (404, r#"{"message":"Not Found"}"#),
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: \
                         {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .as_bytes(),
                );
            }
        });
        format!("http://127.0.0.1:{port}")
    }

    /// **A wrong id or key is refused in words with nothing kept, and the right pair is kept with
    /// its install link, the key 0600 and never said back** (SKEIN-1683).
    ///
    /// What would make it fail: GitHub not asked before the key is kept (the wrong key's refusal
    /// is missing, or `github-app.pem` exists after it); the id GitHub answered with not compared
    /// (App 456 is accepted with App 123's key); the checking file left behind after a refusal; a
    /// refusal quoting the key (its body is in the message); the key written at a mode others can
    /// read; the slug not kept (`github_app_slug` empty) or the install link made from something
    /// else; a key pasted without its line breaks refused; the identity named not given the App.
    #[test]
    fn a_wrong_pair_is_refused_and_the_right_one_is_kept_with_its_install_link() {
        use std::os::unix::fs::PermissionsExt;
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let keys = crate::testutil::tempdir();
        let right = keys.join("right.pem");
        let wrong = keys.join("wrong.pem");
        new_key(&right);
        new_key(&wrong);
        env.set("SKEIN_GITHUB_API", github_knowing(right.clone()));
        update_identities(|ids| {
            ids.identities.push(Identity {
                id: "me".into(),
                name: "Personal".into(),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let right_pem = std::fs::read_to_string(&right).unwrap();
        let wrong_pem = std::fs::read_to_string(&wrong).unwrap();
        let body_of = |pem: &str| pem.lines().nth(2).unwrap().to_string();
        let kept = || {
            crate::state::home::private(&home)
                .join("github-app.pem")
                .exists()
        };
        let nothing_left = || {
            assert!(!kept(), "a key was kept");
            assert!(!crate::state::home::private(&home)
                .join(".github-app.pem.checking")
                .exists());
            assert_eq!(crate::config::load_config().github_app_id, "");
        };

        let why = set_up_app("12a", &right_pem, Some("me")).unwrap_err();
        assert!(why.contains("under About"), "{why}");
        let why = set_up_app("123", "skein-test-notakey", Some("me")).unwrap_err();
        assert!(why.contains("not a private key"), "{why}");
        nothing_left();

        let why = set_up_app("123", &wrong_pem, Some("me")).unwrap_err();
        // The first call that reaches GitHub, so the return here also covers the pin on App 456
        // below. No openssl is recognised: `new_key` above needs it, and fails first, saying so.
        if !crate::testutil::pinned_refusal(
            &why,
            &["GitHub did not accept App ID 123 with this private key"],
            &[crate::testutil::NO_CURL],
            "a wrong key is named as GitHub's answer",
        ) {
            return;
        }
        assert!(
            !why.contains(&body_of(&wrong_pem)),
            "the refusal quotes the key"
        );
        nothing_left();

        let why = set_up_app("456", &right_pem, Some("me")).unwrap_err();
        assert!(why.contains("App 123's, not App 456's"), "{why}");
        nothing_left();

        // Pasted into a password field: every line break gone.
        let flat = right_pem.replace('\n', " ");
        let made = set_up_app("123", &flat, Some("me")).expect("the right pair was refused");
        assert_eq!(
            made.install_url,
            "https://github.com/apps/skein-test-app/installations/new"
        );
        assert_eq!(
            (made.slug.as_str(), made.owner.as_str()),
            ("skein-test-app", "acme")
        );
        assert!(!serde_json::to_string(&made)
            .unwrap()
            .contains(&body_of(&right_pem)));
        let config = crate::config::load_config();
        assert_eq!(
            (
                config.github_app_id.as_str(),
                config.github_app_key.as_str(),
                config.github_app_slug.as_str()
            ),
            ("123", "", "skein-test-app")
        );
        let file = crate::state::home::private(&home).join("github-app.pem");
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!crate::state::home::private(&home)
            .join(".github-app.pem.checking")
            .exists());
        // The key kept is one openssl signs with, as GitHub accepts: minting reads it from here.
        assert_eq!(app_credentials().unwrap().1, file.to_string_lossy());
        assert_eq!(
            load_identities()
                .unwrap()
                .holding(APP_CREDENTIAL_ID)
                .map(|i| i.id.clone()),
            Some("me".into())
        );
    }

    /// **An App whose id was typed into the settings is given its name by GitHub, once, and keeps
    /// it** (SKEIN-1709).
    ///
    /// Before the identities page could set an App up, its id was typed into `config.json` and its
    /// key placed by hand, so the machines running today have no `github_app_slug`, and first run
    /// had only the owner's own list of Apps to link to. What would make it fail: GitHub not asked
    /// (`app_slug` empty for the typed App); the name not kept (`github_app_slug` still empty, so
    /// every read asks again); a refused ask repeated on the next read (the second call, against a
    /// GitHub that would now answer, gives the name).
    #[test]
    fn an_app_typed_into_the_settings_is_given_its_name_by_github_and_keeps_it() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let keys = crate::testutil::tempdir();
        let right = keys.join("right.pem");
        let wrong = keys.join("wrong.pem");
        new_key(&right);
        new_key(&wrong);
        assert_eq!(app_slug(), "", "a name with no App set up");

        // The machine as it was set up by hand: the id typed in, a key that is not the App's.
        std::fs::create_dir_all(crate::state::home::private(&home)).unwrap();
        std::fs::write(
            crate::state::home::private(&home).join("github-app.pem"),
            std::fs::read(&wrong).unwrap(),
        )
        .unwrap();
        crate::config::update_config(|c| {
            c.github_app_id = "123".into();
            Ok(())
        })
        .unwrap();
        env.set("SKEIN_GITHUB_API", github_knowing(right.clone()));
        assert_eq!(
            app_slug(),
            "",
            "GitHub refused the key and a name came back"
        );
        assert_eq!(crate::config::load_config().github_app_slug, "");

        // The key put right: GitHub would answer now, and is not asked until the wait is over.
        std::fs::write(
            crate::state::home::private(&home).join("github-app.pem"),
            std::fs::read(&right).unwrap(),
        )
        .unwrap();
        assert_eq!(
            app_slug(),
            "",
            "a refused ask was repeated on the next read"
        );

        // The wait over, GitHub is asked again and its name is kept beside the id.
        *SLUG_ASK_FAILED.lock().unwrap() = None;
        assert_eq!(app_slug(), "skein-test-app");
        let config = crate::config::load_config();
        assert_eq!(
            (
                config.github_app_id.as_str(),
                config.github_app_slug.as_str()
            ),
            ("123", "skein-test-app")
        );
        // Kept: the next read does not need GitHub at all.
        env.set("SKEIN_GITHUB_API", "http://127.0.0.1:9");
        assert_eq!(app_slug(), "skein-test-app");
    }

    /// The install link is made only from a name GitHub gives an App, since the page draws it.
    #[test]
    fn an_install_link_is_made_only_from_an_app_name() {
        assert_eq!(
            app_install_url("my-app").as_deref(),
            Some("https://github.com/apps/my-app/installations/new")
        );
        for bad in ["", "a/b", "x?y", "../x", "a b", "javascript:x"] {
            assert_eq!(app_install_url(bad), None, "{bad}");
        }
    }
}
