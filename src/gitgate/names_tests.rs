//! **A repository renamed on GitHub is followed by its number, and its name alone leads nowhere.**
//!
//! Every test judges by what is in the box, on record and asked of a made-up GitHub, which answers
//! for a name given up as GitHub does: 301, and the repository's number.

use super::reading_tests::{basic, broker, has, identity_with, secret, BOX, LIB, OWN};
use super::testkit::*;
use super::*;
use crate::util::Name;
use std::sync::{Arc, Mutex, MutexGuard};

/// GitHub's repositories, by number, and who may see each.
#[derive(Default)]
struct Hosted {
    /// Each one's number, its name now, and the tokens that see it.
    repos: Vec<(u64, &'static str, Vec<String>)>,
    /// The names given up, and the number each still leads to.
    given_up: Vec<(&'static str, u64)>,
    /// The body of each request for an App token.
    minted: Vec<serde_json::Value>,
    /// Answers 503 to everything.
    down: bool,
    asked: usize,
}

struct GitHub(Arc<Mutex<Hosted>>, String);

impl GitHub {
    /// [`OWN`] is number 1 and [`LIB`] number 2, each seen by the stored tokens `one` and `lib`.
    fn start() -> GitHub {
        let hosted = Arc::new(Mutex::new(Hosted {
            repos: vec![(1, OWN, vec![secret("one")]), (2, LIB, vec![secret("lib")])],
            ..Hosted::default()
        }));
        let theirs = hosted.clone();
        let url = serve(move |head, body| answer(&mut theirs.lock().unwrap(), head, body));
        GitHub(hosted, url)
    }

    fn now(&self) -> MutexGuard<'_, Hosted> {
        self.0.lock().unwrap()
    }

    fn rename(&self, id: u64, to: &'static str) {
        let mut hosted = self.now();
        let repo = hosted.repos.iter_mut().find(|r| r.0 == id).unwrap();
        let was = std::mem::replace(&mut repo.1, to);
        hosted.given_up.retain(|(name, _)| *name != to);
        hosted.given_up.push((was, id));
    }

    /// Another repository takes `name`, whoever has given it up.
    fn take(&self, id: u64, name: &'static str, seen_by: &[&str]) {
        let mut hosted = self.now();
        hosted.given_up.retain(|(given, _)| *given != name);
        let seen_by = seen_by.iter().map(|id| secret(id)).collect();
        hosted.repos.push((id, name, seen_by));
    }
}

fn answer(hosted: &mut Hosted, head: &str, body: &[u8]) -> (u16, String) {
    let not_found = (404, r#"{"message":"Not Found"}"#.to_string());
    hosted.asked += 1;
    if hosted.down {
        return (503, r#"{"message":"Service Unavailable"}"#.into());
    }
    let path = head.split_whitespace().nth(1).unwrap_or("/");
    let path = path.split('?').next().unwrap_or(path);
    let auth = header(head, "authorization");
    let is = |t: &String| auth == basic(t) || auth.split_once(' ').is_some_and(|(_, a)| a == t);
    if path.ends_with("/access_tokens") {
        let asked: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
        let what = match &asked["repository_ids"] {
            serde_json::Value::Null => &asked["repositories"],
            ids => ids,
        };
        // No two alike, so one that was not replaced shows.
        let token = format!("skein-test-app {what} {}", hosted.minted.len());
        hosted.minted.push(asked);
        return (200, serde_json::json!({ "token": token }).to_string());
    }
    if path == "/app/installations" {
        return (200, "[]".into());
    }
    let (about, installation) = match path.strip_suffix("/installation") {
        Some(about) => (about, true),
        None => (path, false),
    };
    let found = match about.strip_prefix("/repositories/") {
        Some(id) => hosted.repos.iter().find(|r| r.0.to_string() == id),
        None => {
            let Some(slug) = about.strip_prefix("/repos/") else {
                return not_found;
            };
            let gone = hosted.given_up.iter();
            if let Some((_, id)) = gone.clone().find(|g| g.0.eq_ignore_ascii_case(slug)) {
                let url = path.replacen(about, &format!("/repositories/{id}"), 1);
                let said = serde_json::json!({
                    "message": "Moved Permanently", "url": format!("https://api.github.com{url}"),
                });
                return (301, said.to_string());
            }
            let mut repos = hosted.repos.iter();
            repos.find(|r| r.1.eq_ignore_ascii_case(slug))
        }
    };
    match found {
        Some((id, ..)) if installation => (200, format!("{{\"id\":{}}}", 70 + id)),
        Some((id, name, seen_by)) if seen_by.iter().any(is) || auth.contains("skein-test-app") => {
            let said = serde_json::json!({ "id": id, "full_name": name });
            (200, said.to_string())
        }
        _ => not_found,
    }
}

fn granted(repo: &str) {
    crate::state::access::update_grants(&grants_path(), |all| {
        all.push(Grant {
            box_name: BOX.into(),
            repo: repo.into(),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
}

fn files(home: &std::path::Path) -> Vec<String> {
    has(home).into_iter().map(|(file, _)| file).collect()
}

fn source_of(id: &str) -> String {
    let mut repos = crate::repos::load_repos().unwrap().into_iter();
    repos.find(|r| r.id == id).unwrap().source
}

fn ticks() -> Vec<(String, Vec<String>)> {
    let stored = flat_stored_tokens(&load_identities().unwrap());
    stored.into_iter().map(|c| (c.id, c.repos)).collect()
}

/// **A box goes on pushing after its repository is renamed, by the App or by a stored token, the
/// broker on or off**: its next refresh has a token for the new name, and the same one for the old,
/// and everything on record is under the new name with nothing added.
///
/// What fails it: `refresh_tokens` without `follow_moved` (the App) or `follow_names` finding no
/// rename (the stored token); any line of `carry`; `under_former` (the old name's file).
#[test]
fn a_box_goes_on_pushing_after_its_repository_is_renamed() {
    for (app, brokered) in [(true, false), (true, true), (false, false), (false, true)] {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let _warden = crate::testutil::no_warden();
        let github = GitHub::start();
        env.set("SKEIN_GITHUB_API", &github.1);
        match app {
            true => identity_with(&home, &[], true),
            false => identity_with(
                &home,
                &[("one", &[OWN], false), ("lib", &[LIB], false)],
                false,
            ),
        }
        broker(&home, brokered);
        granted(LIB);
        record_pair(OWN, LIB).unwrap();
        std::fs::write(
            crate::state::home::github_app_reads(&home),
            r#"{"a/one":["Checks: read"]}"#,
        )
        .unwrap();
        assert_eq!(follow_names(), Vec::<String>::new());
        assert_eq!(refresh_tokens(BOX), Vec::<String>::new());
        assert_eq!(files(&home), ["a%2Flib", "a%2Fone"]);

        github.rename(1, "b/uno");
        github.rename(2, "b/due");
        if !app {
            assert_eq!(follow_names().len(), 2);
        }
        assert_eq!(refresh_tokens(BOX), Vec::<String>::new(), "app {app}");
        let held: std::collections::BTreeMap<String, String> = has(&home).into_iter().collect();
        assert_eq!(files(&home), ["a%2Flib", "a%2Fone", "b%2Fdue", "b%2Funo"]);
        let (one, lib) = (held["b%2Funo"].clone(), held["b%2Fdue"].clone());
        match app {
            true => assert!(
                one.starts_with("skein-test-app [1]") && lib.starts_with("skein-test-app [2]"),
                "{held:?}"
            ),
            false => assert_eq!((&one, &lib), (&secret("one"), &secret("lib"))),
        }
        assert_eq!(
            (&held["a%2Fone"], &held["a%2Flib"]),
            (&one, &lib),
            "the old names have another token: app {app}, brokered {brokered}"
        );
        assert_eq!(source_of("a-one"), "https://github.com/b/uno.git");
        assert_eq!(
            grants().iter().map(|g| &*g.repo).collect::<Vec<_>>(),
            ["b/due"]
        );
        let pairs = pair_grants();
        assert_eq!((&*pairs[0].from, &*pairs[0].repo), ("b/uno", "b/due"));
        if !app {
            assert_eq!(
                ticks(),
                [
                    ("one".to_string(), vec!["b/uno".to_string()]),
                    ("lib".to_string(), vec!["b/due".to_string()])
                ],
                "a token is ticked for what it was, and nothing more"
            );
            assert_eq!(app_cannot_read().keys().collect::<Vec<_>>(), ["b/uno"]);
        }
        if brokered {
            // git asks for a credential by the old address's name, and GitHub sends it to the new.
            let name = Name::new(BOX).unwrap();
            let placed = |file: &str| std::fs::read_to_string(box_tokens_dir(&name).join(file));
            let sends = |file: &str, path: &str| {
                let header = format!("token {}", placed(file).unwrap().trim());
                let host = "github.com";
                match crate::ghbroker::proxy::swap(&home, &name, host, path, &header) {
                    crate::ghbroker::proxy::Swap::With(header) => header,
                    _ => "nothing".into(),
                }
            };
            let to = |slug: &str| format!("/{slug}.git/git-receive-pack");
            assert_eq!(sends("a%2Fone", &to("b/uno")), format!("token {one}"));
            assert_eq!(sends("b%2Funo", &to(OWN)), format!("token {one}"));
            assert_eq!(sends("a%2Fone", &to("b/due")), "nothing");
        }
        // Asked for by the old name, it is the same request.
        let ask = |repo: &str| crate::outbox::Envelope {
            id: "w-0000aaa1".into(),
            kind: "write".into(),
            at: chrono::Utc::now().to_rfc3339(),
            body: serde_json::json!({ "repo": repo, "reason": "r" }),
            supersedes: None,
            withdraws: None,
            session: None,
        };
        assert_eq!(request_of(BOX, &ask("A/Lib")).unwrap().repo, "b/due");
        assert_eq!(follow_names(), Vec::<String>::new(), "a second pass");

        // Once another repository has the old name, no token of this one is kept under it.
        github.take(9, OWN, &["one"]);
        assert_eq!(follow_names(), Vec::<String>::new());
        assert_eq!(refresh_tokens(BOX), Vec::<String>::new());
        assert_eq!(files(&home), ["a%2Flib", "b%2Fdue", "b%2Funo"]);
        assert_eq!(source_of("a-one"), "https://github.com/b/uno.git");
    }
}

/// **A repository a box may only read is followed too**, and stays one it cannot push to.
///
/// What fails it: `under_former` for the tokens to push alone, or `carry` making the grant one to
/// push.
#[test]
fn a_repository_let_read_only_is_followed_for_reading_only() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(&home, &[], true);
    crate::state::access::update_grants(&grants_path(), |all| {
        all.push(Grant {
            box_name: BOX.into(),
            repo: LIB.into(),
            reads_only: true,
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    follow_names();
    refresh_tokens(BOX);
    assert_eq!(files(&home), ["a%2Fone", "read/a%2Flib"]);
    github.rename(2, "b/due");
    github.now().minted.clear();
    assert_eq!(refresh_tokens(BOX), Vec::<String>::new());
    let held: std::collections::BTreeMap<String, String> = has(&home).into_iter().collect();
    assert_eq!(files(&home), ["a%2Fone", "read/a%2Flib", "read/b%2Fdue"]);
    assert_eq!(held["read/a%2Flib"], held["read/b%2Fdue"]);
    assert!(grants()[0].reads_only);
    for asked in &github.now().minted {
        let lib = asked["repository_ids"] == serde_json::json!([2]);
        assert!(
            !lib || asked["permissions"]["contents"] == "read",
            "{asked}"
        );
    }
}

/// **A name another repository has taken gets no token**, stored or the App's, when the one skein
/// knew is out of sight; and it gets one once the owner names it again.
///
/// What fails it: `follow` not asking what is at the name when the number is not seen, or
/// `credential_of` and `mint_token_as` not asking [`taken`].
#[test]
fn a_name_another_repository_took_is_given_no_token() {
    for app in [true, false] {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let _warden = crate::testutil::no_warden();
        let github = GitHub::start();
        env.set("SKEIN_GITHUB_API", &github.1);
        match app {
            true => identity_with(&home, &[], true),
            false => identity_with(&home, &[("one", &[OWN], false)], false),
        }
        follow_names();
        refresh_tokens(BOX);
        assert_eq!(files(&home), ["a%2Fone"]);

        github.now().repos.retain(|r| r.0 != 1);
        github.take(9, OWN, &["one"]);
        github.now().minted.clear();
        let said = follow_names();
        assert!(said[0].contains("repository number 9"), "{said:?}");
        let said = refresh_tokens(BOX).join("\n");
        assert!(said.contains("add a/one again by its address"), "{said}");
        assert_eq!(has(&home), []);
        assert_eq!(credential_for(OWN).map(|(c, _)| c.id), None);
        // The App was asked to read, to find out, and for nothing to push with.
        for asked in &github.now().minted {
            assert_eq!(asked["permissions"]["contents"], "read", "{asked}");
        }

        meant(OWN).unwrap();
        follow_names();
        assert_eq!(refresh_tokens(BOX), Vec::<String>::new());
        assert_eq!(files(&home), ["a%2Fone"]);
    }
}

/// **Two repositories are told apart when one takes the name the other gave up**, and each token
/// goes on being ticked for its own.
///
/// What fails it: `follow` moving them in the order they are listed, without `in_the_way`.
#[test]
fn a_repository_renamed_to_a_name_another_gave_up_keeps_its_own_tokens() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    // `one` is met first, and its new name is the one `two` leaves.
    let two = "a/two";
    github.take(3, two, &["two"]);
    identity_with(
        &home,
        &[("one", &[OWN], false), ("two", &[two], false)],
        false,
    );
    follow_names();
    github.rename(3, "a/old");
    github.rename(1, two);
    let said = follow_names();
    assert_eq!(said.len(), 2, "{said:?}");
    let list = |slug: &str| vec![slug.to_string()];
    assert_eq!(
        ticks(),
        [("one".into(), list(two)), ("two".into(), list("a/old"))]
    );
    assert_eq!(source_of("a-one"), format!("https://github.com/{two}.git"));
    // The name `two` gave up is `one`'s now, so it leads there and not to `a/old`.
    assert_eq!(present_name(two), two);
    assert_eq!(present_name(OWN), two);

    // Each other's names: neither is followed, and neither gets a token meanwhile.
    github.rename(1, "a/x");
    github.rename(3, two);
    github.rename(1, "a/old");
    let said = follow_names();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("cannot follow"), "{said:?}");
    assert_eq!(source_of("a-one"), format!("https://github.com/{two}.git"));
    assert!(credential_for(two).is_none() && credential_for("a/old").is_none());
}

/// **GitHub out of reach changes nothing, and is asked once**: the boxes' tokens wait for the names.
///
/// What fails it: `Asker` without `out_of_reach`, or a name taken for reused because nobody said.
#[test]
fn github_out_of_reach_leaves_every_name_as_it_was() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(
        &home,
        &[("one", &[OWN], false), ("lib", &[LIB], false)],
        false,
    );
    follow_names();
    github.rename(1, "b/uno");
    follow_names();
    github.rename(2, "b/due");
    let known = crate::state::github_names::read(&home);
    github.now().down = true;
    github.now().asked = 0;
    follow_names();
    assert_eq!(crate::state::github_names::read(&home), known);
    // One question, asked a second time as every idempotent one is.
    assert!(github.now().asked <= 2, "asked {}", github.now().asked);
    github.now().down = false;
    follow_names();
    assert_eq!(present_name(LIB), "b/due");
}

/// **A repository here twice, under each name and each with its own identity, is left as it is**: to
/// put the boxes of both under one name would give one of them the other's identity.
///
/// What fails it: `record_rename` without its comparison.
#[test]
fn a_rename_does_not_join_two_identities() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(&home, &[("one", &[OWN], false)], false);
    follow_names();
    update_identities(|ids| {
        ids.identities.push(Identity {
            id: "work".into(),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    let mut repos = crate::repos::load_repos().unwrap();
    repos.push(crate::repos::Repo {
        id: "uno".into(),
        source: "https://github.com/b/uno.git".into(),
        identity: Some("work".into()),
        ..Default::default()
    });
    crate::repos::save_repos(&repos).unwrap();
    github.rename(1, "b/uno");
    let said = follow_names().join("\n");
    assert!(said.contains("Give both the same identity"), "{said}");
    assert_eq!(source_of("a-one"), "https://github.com/a/one.git");
    assert_eq!(ticks(), [("one".to_string(), vec![OWN.to_string()])]);
}

/// **A box's checkout and the repo's mirror are pointed at the new name**: the checkout's own remote and any other that names a
/// renamed repository, in the spelling each had, and nothing else in it is touched.
///
/// What fails it: `follow_names` without `follow_checkouts`; `follow_rename` leaving the mirror; `follow_renames` replacing by prefix
/// (`a/one-more`).
#[test]
fn a_boxs_checkout_follows_the_rename() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(
        &home,
        &[("one", &[OWN], false), ("lib", &[LIB], false)],
        false,
    );
    follow_names();
    let name = Name::new(BOX).unwrap();
    let git = std::path::PathBuf::from(crate::fleet::box_root(&name)).join("tree/.git");
    std::fs::create_dir_all(&git).unwrap();
    let config = |own: &str, lib: &str| {
        format!(
            "[remote \"origin\"]\n\turl = https://github.com/{own}.git\n\
             [remote \"lib\"]\n\turl = https://github.com/{lib}\n\
             \tpushurl = git@github.com:{lib}.git\n\
             [remote \"more\"]\n\turl = https://github.com/a/one-more.git\n"
        )
    };
    std::fs::write(git.join("config"), config(OWN, LIB)).unwrap();
    crate::testutil::placed(BOX);
    let mirror = crate::repos::mirror_path("a-one");
    let git_in = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&mirror)
            .args(args)
            .output();
        String::from_utf8_lossy(&out.unwrap().stdout)
            .trim()
            .to_string()
    };
    std::fs::create_dir_all(&mirror).unwrap();
    git_in(&["init", "--bare", "-q"]);
    git_in(&["remote", "add", "origin", "https://github.com/a/one.git"]);
    github.rename(1, "b/uno");
    github.rename(2, "b/due");
    assert_eq!(follow_names().len(), 2);
    let fetches_from = git_in(&["config", "remote.origin.url"]);
    assert_eq!(fetches_from, "https://github.com/b/uno.git");
    let now = std::fs::read_to_string(git.join("config")).unwrap();
    assert_eq!(now, config("b/uno", "b/due"));
    assert!(!git.join("config.lock").exists());
}

/// **A token file in another spelling of the repository's name is that repository's**: it is renamed,
/// with the token the broker keeps behind it, and a withdrawal then leaves none.
///
/// What fails it: `refresh_once` without `spell_as_wanted` (two files, and the old one kept).
#[test]
fn a_token_file_follows_the_spelling_of_the_name() {
    for brokered in [false, true] {
        let (_lock, home, mut env) = fresh_home();
        let _hold = crate::github::HoldClear::new();
        let _warden = crate::testutil::no_warden();
        let github = GitHub::start();
        env.set("SKEIN_GITHUB_API", &github.1);
        identity_with(&home, &[("one", &[OWN], false)], false);
        broker(&home, brokered);
        refresh_tokens(BOX);
        assert_eq!(files(&home), ["a%2Fone"]);
        repo_has_an_identity("a-one", "A/One");
        assert_eq!(refresh_tokens(BOX), Vec::<String>::new());
        assert_eq!(has(&home), [("A%2FOne".to_string(), secret("one"))]);
        assert_eq!(github.now().minted.len(), 0);
    }
}

/// **What a box's access is shown as is what its own token is**: the App's while it lasts, whatever
/// GitHub said of a stored token that is not the one placed, and expired once it is.
///
/// What fails it: `shown_access` asking the stored tokens whether the placed one is the App's.
#[test]
fn an_apps_token_is_not_shown_as_the_stored_one_github_turned_down() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(&home, &[("lib", &[LIB], false)], true);
    update_identities(|ids| {
        ids.identities[0].credentials[0].turned_down = "401 Bad credentials".into();
        Ok(())
    })
    .unwrap();
    granted(LIB);
    assert_eq!(refresh_tokens(BOX), Vec::<String>::new());
    let shown = |at| shown_access(BOX, LIB, Some(&grants()), at).status;
    let now = chrono::Utc::now();
    assert_eq!(shown(now), "granted");
    assert_eq!(shown(now + chrono::Duration::hours(2)), "token_expired");
}
