//! What a GitHub identity can reach, for the add-a-repo dialog to pick from, and making a new
//! repository there (SKEIN-1603, plan 2.6).
//!
//! **Asked of GitHub, never of skein's own records.** The ticks on a credential say what skein may
//! use it for; what the dialog lists is what the credential could be ticked for, which only GitHub
//! knows. A token is asked `GET /user/repos`, which for a fine-grained token is the repositories it
//! was granted and for a classic one every repository the account reaches; the GitHub App, when the
//! identity holds it, is asked `GET /installation/repositories` once per installation with a
//! read-only installation token ([`mint_read_token`]). The read token is not asked: the dialog
//! lists what a box of the repo could push to, and the read token pushes nowhere.
//!
//! Each listed repository names the credential that reached it, so the add can reuse that
//! credential by id ([`crate::repos::AddToken::Credential`]) rather than ask for a token again
//! (plan 2.2). A repository reached only through the App names [`APP_CREDENTIAL_ID`], and the add
//! sends no credential for it: the App's tokens are minted per push, never stored.

use super::*;

/// How many pages of 100 one credential is asked for. Three hundred repositories is more than the
/// dialog's list is for; a credential that reaches more says so ([`Listing::cut`]) and the search
/// box still has a pasted URL behind it.
const PAGES: usize = 3;

/// One repository an identity can reach.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reachable {
    /// `owner/name`, as GitHub spells it.
    pub slug: String,
    /// `public`, `private` or `internal`.
    pub visibility: String,
    /// When anything was last pushed to it, as GitHub says (RFC 3339), or empty.
    pub pushed_at: String,
    /// Whether the credential below may push to it. A repository a token can only read is listed
    /// too, so the dialog can say "read only" rather than leave it out unexplained.
    pub push: bool,
    /// The credential that reached it, by id: a stored token's, or [`APP_CREDENTIAL_ID`]. Where
    /// more than one did, the one [`merged`] kept, which is the one the add reuses.
    pub credential: String,
    /// Every credential that reached it, by id, `credential` first: a repository both the App and
    /// a token reach is the token's to be ticked for too, which `credential` alone cannot say.
    pub credentials: Vec<String>,
    /// The HTTPS URL the add clones.
    pub clone_url: String,
}

/// Everything an identity reaches, with what could not be asked.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Listing {
    /// Most recently pushed first, each repository once: where two credentials reach the same one,
    /// the one that may push wins, then the App, then the earlier credential.
    pub repos: Vec<Reachable>,
    /// A sentence for each credential GitHub could not be asked about, naming it by its label.
    pub notes: Vec<String>,
    /// Whether some credential reached more than [`PAGES`] pages, so the list is not all of it.
    pub cut: bool,
    /// For each stored token GitHub has more repositories for than were asked, the page of 100 to
    /// ask for next ([`credential_repos`]). The App is not paged here: its repositories are chosen
    /// where it is installed, and none is ticked on it.
    pub more: std::collections::BTreeMap<String, usize>,
    /// The accounts the GitHub App is installed on, when the identity holds it, each once: every
    /// installation GitHub has, including one given no repository yet, which adds nothing to
    /// `repos`. First run reads "installed" from this rather than from `repos` (SKEIN-1606).
    pub app_installed_on: Vec<String>,
}

/// The repositories identity `id` can reach, asked of GitHub now. Network calls: one per page per
/// credential, so it is asked when the dialog opens on an identity and never on a tick.
pub fn identity_repos(id: &str) -> Result<Listing, String> {
    let ids = load_identities()?;
    let Some(identity) = ids.identities.iter().find(|i| i.id == id) else {
        return Err(super::identities::identity_gone(id));
    };
    let mut listing = Listing::default();
    let mut found: Vec<Reachable> = Vec::new();
    if identity
        .credentials
        .iter()
        .any(|c| c.id == APP_CREDENTIAL_ID)
    {
        match app_repos() {
            Ok((repos, cut, owners)) => {
                found.extend(repos);
                listing.cut |= cut;
                listing.app_installed_on = owners;
            }
            Err(why) => listing
                .notes
                .push(format!("The GitHub App could not be asked: {why}")),
        }
    }
    for c in identity.credentials.iter().filter(|c| is_write_token(c)) {
        let Some(token) = crate::secret::read(&credential_token_path(&c.id))
            .ok()
            .flatten()
        else {
            listing.notes.push(format!(
                "The token {} has no token stored any more, so it was not asked.",
                c.label
            ));
            continue;
        };
        match token_repos(&token, &c.id) {
            Ok((repos, cut)) => {
                found.extend(repos);
                listing.cut |= cut;
                if cut {
                    listing.more.insert(c.id.clone(), PAGES + 1);
                }
            }
            Err(why) => listing
                .notes
                .push(format!("The token {} could not be asked: {why}", c.label)),
        }
    }
    listing.repos = merged(found);
    Ok(listing)
}

/// Each repository once, the better reach kept, most recently pushed first, naming every
/// credential that reached it.
fn merged(found: Vec<Reachable>) -> Vec<Reachable> {
    let mut out: Vec<Reachable> = Vec::new();
    for r in found {
        match out.iter_mut().find(|o| same_repo(&o.slug, &r.slug)) {
            Some(o) => {
                let mut all = std::mem::take(&mut o.credentials);
                if r.push && !o.push {
                    all.retain(|c| *c != r.credential);
                    all.insert(0, r.credential.clone());
                    *o = r;
                } else if !all.contains(&r.credential) {
                    all.push(r.credential.clone());
                }
                o.credentials = all;
            }
            None => out.push(r),
        }
    }
    // RFC 3339 in one zone sorts as text; an empty time sorts last.
    out.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at).then(a.slug.cmp(&b.slug)));
    out
}

/// One GitHub repository object as a [`Reachable`], when it names one skein could register.
/// Archived repositories are left out: nothing can be pushed to them.
fn reachable(v: &serde_json::Value, credential: &str, push: Option<bool>) -> Option<Reachable> {
    if v.get("archived").and_then(|a| a.as_bool()).unwrap_or(false) {
        return None;
    }
    let slug = v.get("full_name")?.as_str()?.to_string();
    if !slug_is_nameable(&slug) {
        return None;
    }
    let text = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let push = push.unwrap_or_else(|| {
        v.pointer("/permissions/push")
            .and_then(|p| p.as_bool())
            .unwrap_or(false)
    });
    let clone_url = match text("clone_url") {
        u if u.is_empty() => format!("https://github.com/{slug}.git"),
        u => u,
    };
    // `visibility` is newer than `private`; an answer without it is read from `private`.
    let visibility = match text("visibility") {
        seen if !seen.is_empty() => seen,
        _ if v.get("private").and_then(|p| p.as_bool()).unwrap_or(false) => "private".into(),
        _ => "public".into(),
    };
    Some(Reachable {
        slug,
        visibility,
        pushed_at: text("pushed_at"),
        push,
        credential: credential.to_string(),
        credentials: vec![credential.to_string()],
        clone_url,
    })
}

/// What a token reaches: `GET /user/repos`, a page at a time.
fn token_repos(token: &Secret, credential: &str) -> Result<(Vec<Reachable>, bool), String> {
    let mut out = Vec::new();
    for page in 1..=PAGES {
        let (rows, full) = token_page(token, credential, page)?;
        out.extend(rows);
        if !full {
            return Ok((out, false));
        }
    }
    Ok((out, true))
}

/// Page `page` of 100 of `GET /user/repos` for a token, and whether it was full, so GitHub may
/// have another.
fn token_page(
    token: &Secret,
    credential: &str,
    page: usize,
) -> Result<(Vec<Reachable>, bool), String> {
    let within = std::time::Duration::from_secs(15);
    let path = format!("/user/repos?per_page=100&sort=pushed&page={page}");
    let (listed, _) = crate::github::get_json_and_headers(&path, token, within)?;
    let rows = listed.as_array().cloned().unwrap_or_default();
    let full = rows.len() == 100;
    let out = rows
        .iter()
        .filter_map(|v| reachable(v, credential, None))
        .collect();
    Ok((out, full))
}

/// The most pages of 100 one token is asked for, one press at a time: ten thousand repositories.
const MOST_PAGES: usize = 100;

/// **One more page of what stored token `credential` of identity `id` reaches**, for the
/// identities page's list of that token's repos when [`identity_repos`] said there was more
/// ([`Listing::more`], SKEIN-1669). One request, page `page` of 100, asked of GitHub now; `more`
/// names the page after it when this one was full.
pub fn credential_repos(id: &str, credential: &str, page: usize) -> Result<Listing, String> {
    let ids = load_identities()?;
    let Some(identity) = ids.identities.iter().find(|i| i.id == id) else {
        return Err(super::identities::identity_gone(id));
    };
    let Some(c) = identity
        .credentials
        .iter()
        .find(|c| c.id == credential && is_write_token(c))
    else {
        return Err(format!(
            "{} holds no stored token called {credential:?}",
            identity.name
        ));
    };
    if !(1..=MOST_PAGES).contains(&page) {
        return Err(format!("page {page} is not one skein asks GitHub for"));
    }
    let Some(token) = crate::secret::read(&credential_token_path(&c.id))
        .ok()
        .flatten()
    else {
        return Err(format!(
            "the token {} has no token stored any more, so it was not asked",
            c.label
        ));
    };
    let (repos, full) = token_page(&token, &c.id, page)?;
    let mut listing = Listing {
        repos: merged(repos),
        cut: full,
        ..Listing::default()
    };
    if full && page < MOST_PAGES {
        listing.more.insert(c.id.clone(), page + 1);
    }
    Ok(listing)
}

/// What the GitHub App reaches: every installation's repositories, asked with a read-only token
/// minted for that installation, and the account of every installation, each once. The App pushes
/// wherever it is installed, so every one may push.
fn app_repos() -> Result<(Vec<Reachable>, bool, Vec<String>), String> {
    let within = std::time::Duration::from_secs(15);
    let mut out = Vec::new();
    let mut cut = false;
    let mut owners: Vec<String> = Vec::new();
    for (installation, owner) in installations()? {
        if !owners.iter().any(|o| o.eq_ignore_ascii_case(&owner)) {
            owners.push(owner);
        }
        let token = mint_read_token(installation)?;
        for page in 1..=PAGES {
            let path = format!("/installation/repositories?per_page=100&page={page}");
            let (listed, _) = crate::github::get_json_and_headers(&path, &token, within)?;
            let rows = listed
                .get("repositories")
                .and_then(|r| r.as_array())
                .cloned()
                .unwrap_or_default();
            let full = rows.len() == 100;
            out.extend(
                rows.iter()
                    .filter_map(|v| reachable(v, APP_CREDENTIAL_ID, Some(true))),
            );
            if !full {
                break;
            }
            cut |= page == PAGES;
        }
    }
    Ok((out, cut, owners))
}

/// A repository made on GitHub for the add to clone.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Created {
    pub slug: String,
    pub clone_url: String,
    /// The stored token that made it, which the add then reuses by id.
    pub credential: String,
}

/// Is `name` a name GitHub takes for a repository: letters, digits, `.`, `-` and `_`, at most 100,
/// and not `.` or `..`. Asked before GitHub is, so a refusal is said in skein's words.
pub fn repo_name_problem(name: &str) -> Option<String> {
    let ok = !name.is_empty()
        && name.len() <= 100
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    match ok {
        true => None,
        false => Some(format!(
            "{name:?} cannot be a GitHub repository name: use letters, digits, '.', '-' and '_', \
             at most 100 of them"
        )),
    }
}

/// **Make a new repository on GitHub as identity `id`**, under `owner` — the identity's own
/// account when `owner` is empty or is its login, else that organisation — with a first commit,
/// so the add has a branch to clone and a box has one to start from.
///
/// Tried with each of the identity's stored tokens in turn, a classic token first: GitHub lets a
/// fine-grained token make a repository only when it was granted that, and the App cannot make one
/// for a person at all. The first that GitHub lets make it is the one returned, to be reused for the
/// repository; when none may, every refusal is said, each naming its token.
///
/// `called` is the name the person chose for it in skein; `None` is its own.
pub fn create_repo(
    id: &str,
    owner: &str,
    name: &str,
    called: Option<&str>,
    private: bool,
) -> Result<Created, String> {
    if let Some(why) = repo_name_problem(name) {
        return Err(why);
    }
    let owner = owner.trim();
    if !owner.is_empty() && !slug_is_nameable(&format!("{owner}/{name}")) {
        return Err(format!("{owner:?} cannot be a GitHub account"));
    }
    let ids = load_identities()?;
    let Some(identity) = ids.identities.iter().find(|i| i.id == id) else {
        return Err(super::identities::identity_gone(id));
    };
    let mine = owner.is_empty() || owner.eq_ignore_ascii_case(&identity.login);
    let org = (!mine).then_some(owner);
    let account = if mine { &identity.login } else { owner };
    let source = format!("https://github.com/{account}/{name}.git");
    if let Some(why) = crate::repos::new_repo_refusal(&source, called) {
        return Err(why);
    }
    let mut tokens: Vec<&WriteCredential> = identity
        .credentials
        .iter()
        .filter(|c| is_write_token(c))
        .collect();
    tokens.sort_by_key(|c| c.kind != CredentialKind::Classic && !c.reaches_all);
    if tokens.is_empty() {
        return Err(format!(
            "{} has no token to make a repository with: the GitHub App cannot make one for you. \
             Make it on GitHub and pick it from the list, or add a token to {} that may create \
             repositories",
            identity_named_for(identity),
            identity_named_for(identity)
        ));
    }
    let mut refused: Vec<String> = Vec::new();
    for c in tokens {
        let Some(token) = crate::secret::read(&credential_token_path(&c.id))
            .ok()
            .flatten()
        else {
            continue;
        };
        match crate::github::create_repository(org, name, private, &token) {
            Ok(made) => {
                let slug = made
                    .get("full_name")
                    .and_then(|n| n.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        format!("{}/{name}", if mine { &identity.login } else { owner })
                    });
                let clone_url = made
                    .get("clone_url")
                    .and_then(|n| n.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("https://github.com/{slug}.git"));
                return Ok(Created {
                    slug,
                    clone_url,
                    credential: c.id.clone(),
                });
            }
            Err(why) => refused.push(format!("the token {} was refused: {why}", c.label)),
        }
    }
    Err(format!(
        "GitHub did not make {}{name}: {}",
        if mine {
            String::new()
        } else {
            format!("{owner}/")
        },
        refused.join("; ")
    ))
}

fn identity_named_for(i: &Identity) -> String {
    match i.name.trim() {
        "" => i.id.clone(),
        n => n.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::fresh_home;
    use super::*;

    /// A GitHub that answers each `(method, path)` it was told, writes down every request as
    /// `"METHOD /path?query"`, and answers anything else 404. A path told without a query serves
    /// every query, so one answer serves every page of a listing; one told with its query serves
    /// that query alone, and is told first.
    struct Github {
        url: String,
        asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Github {
        fn start(routes: Vec<(&'static str, &'static str, u16, String)>) -> Github {
            use std::io::{Read as _, Write as _};
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let a = asked.clone();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let mut buf = [0u8; 16384];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]);
                    let mut words = head.split_whitespace();
                    let method = words.next().unwrap_or("").to_string();
                    let url = words.next().unwrap_or("").to_string();
                    let path = url.split('?').next().unwrap_or("").to_string();
                    a.lock().unwrap().push(format!("{method} {url}"));
                    let (status, body) = routes
                        .iter()
                        .find(|(m, p, ..)| *m == method && (*p == path || *p == url))
                        .map(|(_, _, s, b)| (*s, b.clone()))
                        .unwrap_or((404, r#"{"message":"Not Found"}"#.into()));
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                }
            });
            Github {
                url: format!("http://127.0.0.1:{port}"),
                asked,
            }
        }
        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    /// One identity, `work`, logged in as `wk`, holding `creds` as `(id, kind)`, each with a token
    /// file unless its id ends in `-gone`.
    fn identity_holding(home: &crate::testutil::TempDir, creds: &[(&str, &str)]) {
        let home: &std::path::Path = home.as_ref();
        let credentials: Vec<serde_json::Value> = creds
            .iter()
            .map(|(id, kind)| {
                serde_json::json!({ "id": id, "label": format!("{id}-label"), "repos": [], "kind": kind })
            })
            .collect();
        std::fs::write(
            crate::state::home::identities(home),
            serde_json::json!({ "identities": [{
                "id": "work", "name": "Work", "login": "wk", "credentials": credentials,
            }] })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(crate::state::home::private(home).join("github-pats")).unwrap();
        for (id, _) in creds.iter().filter(|(id, _)| !id.ends_with("-gone")) {
            crate::secret::write(
                &crate::state::home::private(home)
                    .join("github-pats")
                    .join(id),
                &Secret::new(format!("skein-test-{id}")),
            )
            .unwrap();
        }
    }

    /// **The dialog lists what the identity's token reaches on GitHub, each once, with whether it
    /// may push and which token reached it; archived ones are left out, and a token that cannot be
    /// asked is said rather than dropped.**
    ///
    /// What fails it: [`reachable`] not skipping `archived` — `w/old` is listed; [`merged`] keeping
    /// the first answer for a repository rather than the one that may push — `w/shared` reads
    /// `push: false`; the missing token file not becoming a note — `notes` is empty; the order not
    /// being newest push first — `w/new` is not first.
    #[test]
    fn an_identity_lists_what_its_tokens_reach_each_once_with_push_and_the_token() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        identity_holding(&home, &[("t1", "fine_grained"), ("t2-gone", "classic")]);
        let listing = r#"[
            {"full_name":"w/shared","private":true,"pushed_at":"2026-12-01T00:00:00Z","permissions":{"push":false}},
            {"full_name":"w/new","visibility":"internal","pushed_at":"2026-12-09T00:00:00Z","permissions":{"push":true}},
            {"full_name":"w/shared","private":true,"pushed_at":"2026-12-01T00:00:00Z","permissions":{"push":true}},
            {"full_name":"w/old","archived":true,"permissions":{"push":true}}
        ]"#;
        let api = Github::start(vec![("GET", "/user/repos", 200, listing.to_string())]);
        env.set("SKEIN_GITHUB_API", &api.url);

        let got = identity_repos("work").expect("the identity is listed");
        let slugs: Vec<&str> = got.repos.iter().map(|r| r.slug.as_str()).collect();
        assert_eq!(slugs, ["w/new", "w/shared"], "{got:?}");
        let shared = &got.repos[1];
        assert!(
            shared.push,
            "the answer that may push was not kept: {shared:?}"
        );
        assert_eq!(
            (shared.visibility.as_str(), shared.credential.as_str()),
            ("private", "t1")
        );
        assert_eq!(got.repos[0].visibility, "internal");
        assert_eq!(got.repos[0].clone_url, "https://github.com/w/new.git");
        assert!(
            got.notes.len() == 1 && got.notes[0].contains("t2-gone-label"),
            "a token with nothing stored was not said: {:?}",
            got.notes
        );
        assert!(!got.cut);
        assert!(api.asked().iter().all(|a| a.starts_with("GET /user/repos")));
        assert!(identity_repos("nobody").unwrap_err().contains("nobody"));
    }

    /// **A repository two of the identity's credentials reach names both**, so the identities
    /// page offers it for ticking on each, not only on the one the add would reuse (SKEIN-1669).
    ///
    /// What fails it: [`merged`] keeping only the credential it kept (`credentials` is `["t1"]`).
    #[test]
    fn a_repository_two_credentials_reach_names_both() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        identity_holding(&home, &[("t1", "fine_grained"), ("t2", "fine_grained")]);
        let listing = r#"[{"full_name":"w/both","pushed_at":"2026-12-01T00:00:00Z","permissions":{"push":true}}]"#;
        let api = Github::start(vec![("GET", "/user/repos", 200, listing.to_string())]);
        env.set("SKEIN_GITHUB_API", &api.url);
        let got = identity_repos("work").unwrap();
        assert_eq!(got.repos.len(), 1, "{got:?}");
        assert_eq!(got.repos[0].credential, "t1");
        assert_eq!(got.repos[0].credentials, ["t1", "t2"]);
    }

    /// **A token that reaches more than three pages says which page to ask for next, and that
    /// page is one request for that token alone, which says whether there is another**
    /// (SKEIN-1669).
    ///
    /// What fails it: `more` not set when the third page is full (it is empty); the page asked
    /// not being the one named (the request is not `page=4`); a page that was not full still
    /// naming a next one; a credential the identity does not hold, or page 0, being asked.
    #[test]
    fn a_tokens_list_past_three_pages_is_asked_for_one_page_at_a_time() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        identity_holding(&home, &[("t1", "fine_grained")]);
        let full: Vec<String> = (0..100)
            .map(|n| format!(r#"{{"full_name":"w/r{n}","permissions":{{"push":true}}}}"#))
            .collect();
        let full = format!("[{}]", full.join(","));
        let last = r#"[{"full_name":"w/last","permissions":{"push":true}}]"#;
        let api = Github::start(vec![
            (
                "GET",
                "/user/repos?per_page=100&sort=pushed&page=4",
                200,
                last.to_string(),
            ),
            ("GET", "/user/repos", 200, full),
        ]);
        env.set("SKEIN_GITHUB_API", &api.url);

        let first = identity_repos("work").unwrap();
        assert!(first.cut);
        assert_eq!(
            first.more,
            std::collections::BTreeMap::from([("t1".to_string(), 4)]),
            "{:?}",
            first.more
        );
        assert_eq!(api.asked().len(), 3);

        let next = credential_repos("work", "t1", 4).unwrap();
        assert_eq!(
            api.asked()[3..],
            ["GET /user/repos?per_page=100&sort=pushed&page=4"]
        );
        let slugs: Vec<&str> = next.repos.iter().map(|r| r.slug.as_str()).collect();
        assert_eq!(slugs, ["w/last"]);
        assert_eq!(next.repos[0].credentials, ["t1"]);
        assert!(next.more.is_empty() && !next.cut, "{next:?}");

        let fifth = credential_repos("work", "t1", 5).unwrap();
        assert_eq!(fifth.repos.len(), 100);
        assert_eq!(fifth.more.get("t1"), Some(&6));

        let asked = api.asked().len();
        assert!(credential_repos("work", "nope", 4).is_err());
        assert!(credential_repos("work", "t1", 0).is_err());
        assert!(credential_repos("nobody", "t1", 4).is_err());
        assert_eq!(api.asked().len(), asked, "GitHub was asked for a refusal");
    }

    /// **Every account the App is installed on is said, each once, including an installation given
    /// no repository, which lists nothing** (SKEIN-1606). First run's GitHub step reads "installed"
    /// from this: read from `repos`, an App installed on an account with no repository picked yet
    /// was never seen, and the step waited for ever.
    ///
    /// What fails it: `app_installed_on` filled from the repositories listed rather than from
    /// [`installations`] — it is empty, since no installation here has a repository; an owner not
    /// kept once — `octo` is said twice.
    #[test]
    fn every_app_installation_is_said_even_one_with_no_repository() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let key = (home.as_ref() as &std::path::Path).join("app.pem");
        let made = std::process::Command::new("openssl")
            .args(["genrsa", "-out"])
            .arg(&key)
            .arg("2048")
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        std::fs::write(
            crate::state::home::config(home.as_ref() as &std::path::Path),
            serde_json::json!({ "github_app_id": "123", "github_app_key": key }).to_string(),
        )
        .unwrap();
        identity_holding(&home, &[(APP_CREDENTIAL_ID, "app")]);
        let token = r#"{"token":"skein-test-read"}"#.to_string();
        let api =
            Github::start(vec![
            (
                "GET",
                "/app/installations",
                200,
                r#"[{"id":7,"account":{"login":"octo"}},{"id":8,"account":{"login":"empty-org"}},
                    {"id":9,"account":{"login":"Octo"}}]"#
                    .to_string(),
            ),
            ("POST", "/app/installations/7/access_tokens", 201, token.clone()),
            ("POST", "/app/installations/8/access_tokens", 201, token.clone()),
            ("POST", "/app/installations/9/access_tokens", 201, token),
            (
                "GET",
                "/installation/repositories",
                200,
                r#"{"total_count":0,"repositories":[]}"#.to_string(),
            ),
        ]);
        env.set("SKEIN_GITHUB_API", &api.url);

        let got = identity_repos("work").expect("the identity is listed");
        assert!(got.repos.is_empty(), "{got:?}");
        assert!(got.notes.is_empty(), "{got:?}");
        assert_eq!(got.app_installed_on, ["octo", "empty-org"], "{got:?}");
    }

    /// **A new repository is made with a classic token first, under the organisation when one is
    /// named, and the token that made it is the one handed back; a name GitHub would refuse is
    /// refused before GitHub is asked.**
    ///
    /// What fails it: the classic-first sort removed — the fine-grained token, listed first, makes
    /// it and is the one handed back; `owner` ignored — the request goes to
    /// `/user/repos`, which answers 404; [`repo_name_problem`] not asked first — GitHub is called
    /// for `"bad name"`.
    #[test]
    fn a_new_repository_is_made_under_the_named_org_by_the_token_that_may() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        identity_holding(&home, &[("fine", "fine_grained"), ("cl", "classic")]);
        let api = Github::start(vec![(
            "POST",
            "/orgs/acme/repos",
            201,
            r#"{"full_name":"acme/fresh","clone_url":"https://github.com/acme/fresh.git"}"#.into(),
        )]);
        env.set("SKEIN_GITHUB_API", &api.url);

        let made = create_repo("work", "acme", "fresh", None, true).expect("made");
        assert_eq!(
            made,
            Created {
                slug: "acme/fresh".into(),
                clone_url: "https://github.com/acme/fresh.git".into(),
                credential: "cl".into(),
            }
        );
        assert_eq!(api.asked(), ["POST /orgs/acme/repos"]);

        let why = create_repo("work", "", "bad name", None, false).unwrap_err();
        assert!(why.contains("cannot be a GitHub repository name"), "{why}");
        assert_eq!(api.asked().len(), 1, "GitHub was asked about a bad name");

        // Its own account: `/user/repos`, which this GitHub refuses, and both refusals are said.
        let why = create_repo("work", "wk", "fresh", None, false).unwrap_err();
        assert!(
            why.contains("cl-label") && why.contains("fine-label"),
            "{why}"
        );
        assert!(api.asked()[1..].iter().all(|a| a == "POST /user/repos"));
    }

    /// **A repository skein could not then add is not made** (SKEIN-2137): its name is the id of a
    /// registered repo, of one that was removed, or no id at all.
    ///
    /// What fails it: `create_repo` not asking `repos::new_repo_refusal`. GitHub is then asked.
    #[test]
    fn a_repository_whose_name_skein_has_is_not_made() {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        identity_holding(&home, &[("cl", "classic")]);
        let api = Github::start(vec![]);
        env.set("SKEIN_GITHUB_API", &api.url);
        let there = "https://github.com/other/there.git";
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "there".into(),
            source: there.into(),
            ..Default::default()
        }])
        .unwrap();
        let mirror = crate::repos::mirror_path("gone");
        for dir in ["objects", "refs"] {
            std::fs::create_dir_all(mirror.join(dir)).unwrap();
        }
        std::fs::write(mirror.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let gone = "https://github.com/other/gone.git";
        let origin = format!("[remote \"origin\"]\n\turl = {gone}\n");
        std::fs::write(
            mirror.join("config"),
            format!("[core]\n\tbare = true\n{origin}"),
        )
        .unwrap();
        for (name, says) in [
            ("there", there),
            ("gone", gone),
            (".github", "starting with a dot"),
            ("visiting-tools", "another machine's jobs"),
        ] {
            let why = create_repo("work", "acme", name, None, true).expect_err(name);
            assert!(
                why.contains(says) && why.contains("Give the new repository another name"),
                "{name}: {why}"
            );
        }
        // The name chosen for it in skein is the one judged: taken it is refused, free it is made.
        let why = create_repo("work", "acme", "fresh", Some("there"), true).expect_err("taken");
        assert!(why.contains(there), "{why}");
        assert_eq!(api.asked(), [""; 0], "GitHub was asked to make one");
        let _ = create_repo("work", "acme", "there", Some("acme-there"), true);
        assert!(!api.asked().is_empty(), "a free name was refused");
    }
}
