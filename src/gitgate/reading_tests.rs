//! **A box let read one repository and not push to it never holds a token that can push there**
//! (SKEIN-2153), for each kind of credential and with the broker on and off.
//!
//! Every test judges by what is in the box's token directory, the token behind it when the broker is
//! on, and what a made-up GitHub was asked, never by what skein says it did.

use super::testkit::*;
use super::*;
use crate::util::Name;
use std::sync::{Arc, Mutex};

pub(super) const BOX: &str = "a-one-main";
pub(super) const OWN: &str = "a/one";
pub(super) const LIB: &str = "a/lib";

/// What the made-up GitHub lets each token do. A token an App minted is let do what it was minted
/// for, and is spelled so that a test can read that off it.
#[derive(Default)]
struct Rights {
    /// `(repository, token)` it lets fetch, and push, which fetches too.
    reads: Vec<(&'static str, String)>,
    pushes: Vec<(&'static str, String)>,
    archived: Vec<&'static str>,
    /// The repositories the App is installed on.
    app_on: Vec<&'static str>,
    /// Answers 503 to everything.
    down: bool,
    /// The body of each request for an App token.
    minted: Vec<serde_json::Value>,
}

struct GitHub(Arc<Mutex<Rights>>, String);

impl GitHub {
    fn start() -> GitHub {
        let rights = Arc::new(Mutex::new(Rights::default()));
        let theirs = rights.clone();
        let url = serve(move |head, body| answer(&mut theirs.lock().unwrap(), head, body));
        GitHub(rights, url)
    }

    fn now(&self) -> std::sync::MutexGuard<'_, Rights> {
        self.0.lock().unwrap()
    }
}

/// How git spells a token, which is what its two endpoints are asked with.
pub(super) fn basic(token: &str) -> String {
    let mut said = b64url(format!("x-access-token:{token}").as_bytes())
        .replace('-', "+")
        .replace('_', "/");
    while !said.len().is_multiple_of(4) {
        said.push('=');
    }
    format!("Basic {said}")
}

fn answer(rights: &mut Rights, head: &str, body: &[u8]) -> (u16, String) {
    let not_found = (404, r#"{"message":"Not Found"}"#.to_string());
    if rights.down {
        return (503, r#"{"message":"Service Unavailable"}"#.into());
    }
    let url = head.split_whitespace().nth(1).unwrap_or("/").to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let auth = header(head, "authorization");
    let is =
        |token: &str| auth == basic(token) || auth.split_once(' ').is_some_and(|(_, t)| t == token);
    let may = |list: &[(&str, String)], slug: &str| {
        list.iter()
            .any(|(s, t)| s.eq_ignore_ascii_case(slug) && is(t))
    };
    if let Some(slug) = path
        .strip_prefix('/')
        .and_then(|p| p.strip_suffix(".git/info/refs"))
    {
        let push = may(&rights.pushes, slug) && !rights.archived.contains(&slug);
        let lets_in = match query.contains("receive-pack") {
            true => push,
            false => may(&rights.pushes, slug) || may(&rights.reads, slug),
        };
        return (if lets_in { 200 } else { 403 }, String::new());
    }
    if path == "/app/installations" {
        return (200, "[]".into());
    }
    if path.ends_with("/access_tokens") {
        let asked: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
        let token = format!(
            "skein-test-app {} {}",
            asked["repositories"], asked["permissions"]["contents"]
        );
        rights.minted.push(asked);
        return (200, serde_json::json!({ "token": token }).to_string());
    }
    if let Some(rest) = path.strip_prefix("/repos/") {
        if let Some(slug) = rest.strip_suffix("/installation") {
            return match rights.app_on.contains(&slug) {
                true => (200, r#"{"id":7}"#.into()),
                false => not_found,
            };
        }
        if may(&rights.pushes, rest) || may(&rights.reads, rest) {
            let archived = rights.archived.contains(&rest);
            return (
                200,
                serde_json::json!({ "full_name": rest, "archived": archived, "disabled": false })
                    .to_string(),
            );
        }
        return not_found;
    }
    if path.starts_with("/users/") {
        let mut seen: Vec<&str> = Vec::new();
        for (slug, _) in rights
            .pushes
            .iter()
            .chain(&rights.reads)
            .filter(|(_, t)| is(t))
        {
            if !seen.contains(slug) {
                seen.push(slug);
            }
        }
        let listed: Vec<_> = seen
            .iter()
            .map(|s| serde_json::json!({ "full_name": s, "archived": false }))
            .collect();
        return (200, serde_json::json!(listed).to_string());
    }
    not_found
}

/// A credential to be stored for the box's identity: its id, what it is ticked for, and whether it
/// is stored for reading only.
pub(super) type Stored<'a> = (&'a str, &'a [&'a str], bool);

/// The secret of stored credential `id`.
pub(super) fn secret(id: &str) -> String {
    format!("skein-test-pat-{id}")
}

/// One identity holding `tokens`, and the App when `app`, with [`BOX`]'s own repository its own.
/// `read` in `tokens` is the identity's one read-only token.
pub(super) fn identity_with(home: &std::path::Path, tokens: &[Stored], app: bool) {
    std::fs::create_dir_all(crate::config::private_dir().join("github-pats")).unwrap();
    let mut credentials: Vec<WriteCredential> = Vec::new();
    for (id, ticks, reads_only) in tokens {
        let file = match *id == READ_CREDENTIAL_ID {
            true => read_pat_path(),
            false => credential_token_path(id),
        };
        crate::secret::write(&file, &Secret::new(secret(id))).unwrap();
        credentials.push(WriteCredential {
            id: id.to_string(),
            label: id.to_string(),
            repos: ticks.iter().map(|t| t.to_string()).collect(),
            reads_only: *reads_only,
            ..Default::default()
        });
    }
    if app {
        let key = home.join("app.pem");
        if !key.exists() {
            let made = Command::new("openssl")
                .args(["genrsa", "-out"])
                .arg(&key)
                .arg("2048")
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        let mut config = crate::config::load_config();
        config.github_app_id = "123".into();
        config.github_app_key = key.to_string_lossy().into_owned();
        crate::config::save_config(&config).unwrap();
        credentials.push(WriteCredential {
            id: APP_CREDENTIAL_ID.into(),
            kind: CredentialKind::App,
            ..Default::default()
        });
    }
    update_identities(|ids| {
        ids.identities = vec![Identity {
            id: "me".into(),
            name: "Personal".into(),
            credentials,
            ..Default::default()
        }];
        Ok(())
    })
    .unwrap();
    repo_has_an_identity("a-one", OWN);
}

/// Whether box [`BOX`] is on the broker's route.
pub(super) fn broker(home: &std::path::Path, on: bool) {
    let name = Name::new(BOX).unwrap();
    crate::ghbroker::set_for(home, &name, on).unwrap();
    let route = crate::state::boxes::gh_broker_route(home, &name);
    std::fs::create_dir_all(route.parent().unwrap()).unwrap();
    std::fs::write(&route, if on { "broker\n" } else { "direct\n" }).unwrap();
}

/// Every token the box has the use of, by its file: the one in the file, or the one the broker
/// sends for the placeholder there.
pub(super) fn has(home: &std::path::Path) -> Vec<(String, String)> {
    let name = Name::new(BOX).unwrap();
    let dir = box_tokens_dir(&name);
    let mut all: Vec<(String, String)> = crate::ghbroker::book::files_under(&dir)
        .into_iter()
        .filter(|f| !f.starts_with("why") && !f.starts_with("app"))
        .filter_map(|f| {
            let token = crate::ghbroker::book::token_behind(home, &name, &dir.join(&f))?;
            Some((f.to_string_lossy().into_owned(), token.expose().to_string()))
        })
        .collect();
    all.sort();
    all
}

/// The token the box reads [`LIB`] with by a grant for reading only, if it has one.
fn to_read(home: &std::path::Path) -> Option<String> {
    has(home)
        .into_iter()
        .find(|(f, _)| f == "read/a%2Flib")
        .map(|(_, t)| t)
}

/// An ask of [`BOX`]'s for [`LIB`], filed as the box files one.
fn ask(id: &str, reads_only: bool) -> Request {
    filed(&Request {
        id: id.into(),
        box_name: BOX.into(),
        repo: LIB.into(),
        asked: chrono::Utc::now().to_rfc3339(),
        state: "pending".into(),
        reads_only,
        ..Default::default()
    })
}

/// Every request of [`BOX`]'s as the cockpit lists it.
fn shown() -> Vec<Request> {
    list(&crate::place::fleet_sandbox()).expect("the requests")
}

/// A grant of [`LIB`] for reading only on record, as an earlier answer left it.
fn granted_to_read() {
    crate::state::access::update_grants(&grants_path(), |all| {
        *all = vec![crate::state::access::Grant {
            box_name: BOX.into(),
            repo: LIB.into(),
            reads_only: true,
            ..Default::default()
        }];
        Ok(())
    })
    .unwrap();
}

/// **The App mints a token for the one repository, with contents read**, and nothing in the box
/// can push there, broker or no broker.
///
/// What would make it fail: the request naming no repository or more than one, or asking for
/// contents write; the token placed where the box's tokens to push are.
#[test]
fn the_app_mints_one_repo_with_contents_read_for_a_box_let_read_only() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    github.now().app_on = vec![OWN, LIB];
    identity_with(&home, &[], true);
    for brokered in [false, true] {
        broker(&home, brokered);
        granted_to_read();
        github.now().minted.clear();
        let said = refresh_tokens(BOX);
        assert_eq!(
            has(&home),
            [
                (
                    "a%2Fone".to_string(),
                    r#"skein-test-app ["one"] "write""#.to_string()
                ),
                (
                    "read/a%2Flib".to_string(),
                    r#"skein-test-app ["lib"] "read""#.to_string()
                ),
            ],
            "broker {brokered}: {said:?}"
        );
        let minted = github.now().minted.clone();
        let for_lib: Vec<_> = minted
            .iter()
            .filter(|m| m["repositories"] != serde_json::json!(["one"]))
            .collect();
        assert_eq!(
            for_lib,
            [&serde_json::json!({
                "repositories": ["lib"],
                "permissions": { "contents": "read", "metadata": "read" },
            })]
        );
        // What the box itself can read of it: the broker's placeholder and never the token.
        let file = read_token_file(&Name::new(BOX).unwrap(), LIB);
        let boxed = std::fs::read_to_string(file).unwrap();
        assert_eq!(boxed.contains("skein-test-app"), !brokered, "{boxed}");
    }
}

/// **No stored token that can push to a repository is placed for a box let read it only**, whatever
/// it was stored as, and one that cannot is: with the broker on and off.
///
/// What would make it fail: a token placed for being stored as one for reading, without asking
/// GitHub; a token ticked for pushing used to read with; the identity's read-only token taken at
/// its name; a token GitHub gave no plain answer about placed; one that can push somewhere else
/// placed; or, in the first case, the one that serves refused with the rest.
#[test]
fn a_box_let_read_only_is_never_given_a_token_that_can_push() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    let own: Stored = ("own", &[OWN], false);
    /// What is stored beside `own`, whether it can push to `LIB`, whether `LIB` is archived, and
    /// what the box is then given to read `LIB` with.
    type Case<'a> = (&'a str, Vec<Stored<'a>>, bool, bool, Option<&'a str>);
    let cases: Vec<Case> = vec![
        (
            "a token for reading that only reads",
            vec![own, ("lib-read", &[LIB], true)],
            false,
            false,
            Some("lib-read"),
        ),
        (
            "a token for reading that GitHub lets push",
            vec![own, ("lib-read", &[LIB], true)],
            true,
            false,
            None,
        ),
        (
            "a token for pushing",
            vec![own, ("lib-push", &[LIB], false)],
            true,
            false,
            None,
        ),
        (
            "a token ticked for pushing that in truth only reads",
            vec![own, ("lib-push", &[LIB], false)],
            false,
            false,
            None,
        ),
        (
            "an archived repository, where GitHub refuses every push",
            vec![own, ("lib-read", &[LIB], true)],
            true,
            true,
            None,
        ),
        (
            "the identity's read-only token, which only reads",
            vec![own, (READ_CREDENTIAL_ID, &[], true)],
            false,
            false,
            Some(READ_CREDENTIAL_ID),
        ),
        (
            "the identity's read-only token, which can push",
            vec![own, (READ_CREDENTIAL_ID, &[], true)],
            true,
            false,
            None,
        ),
    ];
    for brokered in [false, true] {
        for (what, stored, can_push, archived, want) in &cases {
            broker(&home, brokered);
            identity_with(&home, stored, false);
            {
                let mut now = github.now();
                let beside = secret(stored[1].0);
                now.pushes = vec![(OWN, secret("own"))];
                now.reads = vec![(LIB, beside.clone())];
                if *can_push {
                    now.pushes.push((LIB, beside));
                }
                now.archived = if *archived { vec![LIB] } else { vec![] };
            }
            granted_to_read();
            let said = refresh_tokens(BOX);
            assert_eq!(
                to_read(&home),
                want.map(secret),
                "{what}, broker {brokered}: {said:?}"
            );
            // Nor is it anywhere else, under the name of a grant to push.
            assert!(
                !has(&home).iter().any(|(f, _)| f == "a%2Flib"),
                "{what}, broker {brokered}: {:?}",
                has(&home)
            );
            // With nothing to read it with, the box is told why.
            let why = crate::state::access::read_reason_path(
                &box_tokens_dir(&Name::new(BOX).unwrap()),
                LIB,
            );
            assert_eq!(why.is_file(), want.is_none(), "{what}, broker {brokered}");
        }
    }
}

/// **A token the box holds for something else that can push to the repository leaves it unread**:
/// placing one that cannot beside it would keep nothing from being pushed.
///
/// What would make it fail: [`refresh_tokens`] judging only the token it places.
#[test]
fn a_wide_token_the_box_already_holds_refuses_reading_only() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(
        &home,
        &[("own", &[OWN], false), ("lib-read", &[LIB], true)],
        false,
    );
    for brokered in [false, true] {
        broker(&home, brokered);
        github.now().reads = vec![(LIB, secret("lib-read"))];
        github.now().pushes = vec![(OWN, secret("own")), (LIB, secret("own"))];
        granted_to_read();
        let said = refresh_tokens(BOX);
        assert_eq!(to_read(&home), None, "broker {brokered}: {said:?}");
        assert!(
            said.iter()
                .any(|s| s.contains("The token this box holds for a/one can push to a/lib too")),
            "{said:?}"
        );
        github.now().pushes = vec![(OWN, secret("own"))];
        refresh_tokens(BOX);
        assert_eq!(to_read(&home), Some(secret("lib-read")));
        crate::state::access::update_grants(&grants_path(), |all| {
            all.clear();
            Ok(())
        })
        .unwrap();
        refresh_tokens(BOX);
        assert_eq!(to_read(&home), None, "it outlived its grant");
    }
}

/// **GitHub out of reach gives nothing new and takes nothing found safe; GitHub answering that the
/// token can push takes it at once.**
///
/// What would make it fail: no answer read as "cannot push" of every token asked about, the box's
/// own included (the first refresh places it; of the one placed alone, the archived case of
/// [`a_box_let_read_only_is_never_given_a_token_that_can_push`] fails); no answer read as "it can" (the
/// third takes it); a placed token not asked about again (the last leaves it).
#[test]
fn github_out_of_reach_places_nothing_new_and_a_token_found_to_push_goes_at_once() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(
        &home,
        &[("own", &[OWN], false), ("lib-read", &[LIB], true)],
        false,
    );
    broker(&home, false);
    github.now().reads = vec![(LIB, secret("lib-read"))];
    github.now().pushes = vec![(OWN, secret("own"))];
    granted_to_read();

    github.now().down = true;
    let said = refresh_tokens(BOX);
    assert_eq!(to_read(&home), None, "placed unasked: {said:?}");
    github.now().down = false;
    let said = refresh_tokens(BOX);
    assert_eq!(to_read(&home), Some(secret("lib-read")), "{said:?}");
    github.now().down = true;
    let said = refresh_tokens(BOX);
    assert_eq!(to_read(&home), Some(secret("lib-read")), "{said:?}");
    // The repository archived is no answer about the token either.
    github.now().down = false;
    github.now().archived = vec![LIB];
    let said = refresh_tokens(BOX);
    assert_eq!(to_read(&home), Some(secret("lib-read")), "{said:?}");

    github.now().archived.clear();
    github.now().pushes.push((LIB, secret("lib-read")));
    let said = refresh_tokens(BOX);
    assert_eq!(to_read(&home), None, "it can push and stayed: {said:?}");
}

/// **What is asked for is what is given, unless the owner says otherwise**, the box is told which,
/// and a grant to push replaces one to read without leaving it behind.
///
/// What would make it fail: a request for reading approved in full by an answer that does not say
/// so; the box not told that it may only read; a push asked for after it taken as asked and
/// answered already; both grants kept, so that ending the one to push leaves the box reading.
#[test]
fn an_ask_for_reading_is_given_reading_and_a_grant_to_push_replaces_it() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    github.now().app_on = vec![OWN, LIB];
    identity_with(&home, &[], true);
    broker(&home, false);
    std::fs::create_dir_all(home.join(format!("boxes/{BOX}/inbox"))).unwrap();
    let kinds = || -> Vec<bool> { grants().iter().map(|g| g.reads_only).collect() };

    let done = decide(&ask("20261227-100000-1", true), true, None).unwrap();
    assert!(done.given_reads_only);
    assert_eq!(kinds(), [true], "an ask for reading was granted in full");
    let told = inbox_text(&home);
    assert!(
        told.contains("for reading only. This box can fetch a/lib and cannot push to it"),
        "{told}"
    );

    // An ask to push after it is an ask like any other: it waits.
    let push = ask("20261227-100000-2", false);
    let waiting = shown().into_iter().find(|r| r.id == push.id).unwrap();
    assert_eq!(waiting.state, "pending");
    decide(&push, true, None).unwrap();
    assert_eq!(kinds(), [false], "one grant for the repository, to push");
    refresh_tokens(BOX);
    assert_eq!(to_read(&home), None);
    assert!(has(&home).iter().any(|(f, _)| f == "a%2Flib"));

    revoke(BOX, LIB).unwrap();
    assert_eq!(kinds(), [] as [bool; 0], "the reading grant came back");
    refresh_tokens(BOX);
    assert!(
        !has(&home).iter().any(|(f, _)| f.contains("lib")),
        "{:?}",
        has(&home)
    );

    // And an ask to push may be answered with reading only.
    let push = ask("20261227-100000-3", false);
    decide_giving(&push, true, Some(24), Some(true)).unwrap();
    assert_eq!(kinds(), [true]);
    refresh_tokens(BOX);
    assert_eq!(
        to_read(&home).as_deref(),
        Some(r#"skein-test-app ["lib"] "read""#)
    );
}

/// **A standing grant for a pair of repositories gives an ask for reading what it asked for**, and one
/// is never made from such an ask, since it lets every box of the repository push.
///
/// What would make it fail: `answer_by_pairs` granting the ask in full; `decide_for_pair` taking it.
#[test]
fn a_pair_grant_answers_an_ask_for_reading_with_reading_only() {
    let (_lock, home, mut env) = fresh_home();
    let _warden = crate::testutil::no_warden();
    env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
    identity_with(
        &home,
        &[("own", &[OWN], false), ("lib-read", &[LIB], true)],
        false,
    );
    let reading = ask("20261227-130000-1", true);
    let why = decide_for_pair(&reading).expect_err("a standing grant from an ask for reading");
    assert!(why.contains("asked to read a/lib only"), "{why}");
    assert!(pair_grants().is_empty() && grants().is_empty());

    record_pair(OWN, LIB).unwrap();
    let granted = answer_by_pairs();
    assert_eq!(
        granted
            .iter()
            .map(|(_, said)| said.as_str())
            .collect::<Vec<_>>(),
        ["a-one-main may read a/lib: you allowed every box of a/one to push there"]
    );
    assert_eq!(
        grants().iter().map(|g| g.reads_only).collect::<Vec<_>>(),
        [true]
    );
}

/// A home where [`BOX`] can be let push to [`LIB`] and read it, by stored tokens, and a made-up GitHub
/// that never answers.
fn lib_is_served(home: &std::path::Path, env: &mut crate::testutil::EnvPins) {
    env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
    let tokens: &[Stored] = &[
        ("own", &[OWN], false),
        ("lib-push", &[LIB], false),
        ("lib-read", &[LIB], true),
    ];
    identity_with(home, tokens, false);
    std::fs::create_dir_all(home.join(format!("boxes/{BOX}/inbox"))).unwrap();
}

/// How the request `id` is listed: its state, and whether it was given for reading only.
fn answered(id: &str) -> (String, bool) {
    let r = shown().into_iter().find(|r| r.id == id).unwrap();
    let revoked = !r.revoked.is_empty();
    let state = if revoked { "revoked".into() } else { r.state };
    (state, r.given_reads_only)
}

/// **A request to read what the box may push to by now is granted by that**, by itself or by either
/// "read only" answer, and the grant to push is left as it was. An answer that lets it push for longer
/// still does.
///
/// What would make it fail: the request left for the owner; the answer refused; or the grant with no
/// end replaced by one of a day, or by one to read.
#[test]
fn an_ask_to_read_what_the_box_may_push_to_is_granted_and_shortens_nothing() {
    let (_lock, home, mut env) = fresh_home();
    let _warden = crate::testutil::no_warden();
    lib_is_served(&home, &mut env);
    let first = ask("20261227-100000-1", true);
    decide(&ask("20261227-100000-2", false), true, None).unwrap();
    let pushes = grants();
    assert_eq!((pushes.len(), pushes[0].expires.as_str()), (1, ""));

    let waiting = shown().into_iter().find(|r| r.id == first.id).unwrap();
    assert_eq!(
        (waiting.state.as_str(), waiting.read_blocked.as_str()),
        ("pending", "")
    );
    assert_eq!(
        answer_from_grants(),
        [(
            BOX.to_string(),
            "a-one-main may push to a/lib: you allowed it already".to_string()
        )]
    );
    assert_eq!(answered(&first.id), ("granted".into(), false));
    assert!(inbox_text(&home).contains("this box can push to a/lib as well as fetch it"));

    let read = ask("20261227-100000-3", true);
    decide(&read, true, Some(24)).unwrap();
    let push = ask("20261227-100000-4", true);
    decide_giving(&push, true, Some(24), Some(false)).unwrap();
    assert_eq!(answered(&push.id), ("granted".into(), false));
    assert_eq!(grants(), pushes, "the access it had was changed");

    revoke(BOX, LIB).unwrap();
    decide(&ask("20261227-100000-5", false), true, Some(1)).unwrap();
    let longer = ask("20261227-100000-6", true);
    decide_giving(&longer, true, None, Some(false)).unwrap();
    assert_eq!(grants()[0].expires, "", "it was to push with no end");
}

/// **Withdrawing a request whose grant a later one has replaced ends that request alone**, whether or
/// not the grant says which request it is of, and the box is told what it keeps. Withdrawing the later
/// one gives the access back.
///
/// What would make it fail: the withdrawal ending whatever grant the box has for the repository.
#[test]
fn withdrawing_an_older_ask_leaves_the_access_a_later_one_gave() {
    for says_whose in [true, false] {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        lib_is_served(&home, &mut env);
        let (read, push) = (
            ask("20261227-100000-1", true),
            ask("20261227-100000-2", false),
        );
        decide(&read, true, None).unwrap();
        decide(&push, true, None).unwrap();
        if !says_whose {
            crate::state::access::update_grants(&grants_path(), |all| {
                all[0].request.clear();
                Ok(())
            })
            .unwrap();
        }
        let withdraw = |id: &str, target: &str| {
            let dir = std::path::PathBuf::from(crate::outbox::box_outbox_dir(BOX));
            let envelope = serde_json::json!({
                "schema": 1, "id": id, "kind": "withdraw", "at": "2026-12-27T10:03:40Z",
                "withdraws": target,
            });
            std::fs::write(dir.join(format!("{id}.json")), envelope.to_string()).unwrap();
            crate::inbox::copy_box(&Name::new(BOX).unwrap()).unwrap();
        };
        withdraw("x-11111111", &read.id);
        assert_eq!(answered(&read.id).0, "revoked");
        assert_eq!(answered(&push.id).0, "granted");
        assert!(
            matches!(&grants()[..], [g] if !g.reads_only),
            "{:?}",
            grants()
        );
        let told = inbox_text(&home);
        assert!(
            told.contains(
                "this box keeps the access to a/lib that write request 20261227-100000-2"
            ),
            "{told}"
        );
        assert!(!told.contains("gave its grant back"), "{told}");

        withdraw("x-22222222", &push.id);
        assert_eq!(answered(&push.id).0, "revoked");
        assert_eq!(grants(), Vec::new());
    }
}

/// **An approval skein stopped in the middle of is finished or taken back, never half**: with the grant
/// on record and no answer, the request is granted what the grant gives, or, denied first, the grant
/// ends with it and its token goes.
///
/// What would make it fail: the request left waiting over a grant that is served; a grant for reading
/// told as one to push; or a denial that leaves the grant.
#[test]
fn an_approval_cut_short_before_its_answer_is_finished_or_ended() {
    let (_lock, home, mut env) = fresh_home();
    let _warden = crate::testutil::no_warden();
    lib_is_served(&home, &mut env);
    let cut_short = |id: &str, reads_only: Option<bool>| {
        let r = ask(id, false);
        decide_giving(&r, true, None, reads_only).unwrap();
        std::fs::remove_file(decision_path(BOX, id).unwrap()).unwrap();
        assert_eq!(answered(id).0, "pending", "the premise: no answer");
        assert_eq!(grants().len(), 1, "the premise: a grant");
        r
    };
    for (id, reads_only) in [("20261227-100000-1", false), ("20261227-100000-2", true)] {
        cut_short(id, Some(reads_only));
        assert_eq!(answer_from_grants().len(), 1);
        assert_eq!(answered(id), ("granted".into(), reads_only));
        assert_eq!(grants().len(), 1);
        assert_eq!(answer_from_grants(), [], "once");
        revoke(BOX, LIB).unwrap();
    }

    let denied = cut_short("20261227-100000-3", None);
    refresh_tokens(BOX);
    assert!(
        has(&home).iter().any(|(f, _)| f == "a%2Flib"),
        "the premise: its token"
    );
    decide(&denied, false, None).unwrap();
    assert_eq!(answered(&denied.id).0, "denied");
    assert_eq!(grants(), Vec::new(), "denied, and it may still push");
    assert!(!has(&home).iter().any(|(f, _)| f == "a%2Flib"));
}

/// **A revoke skein stopped in the middle of is finished, and one that took nothing away is not**: with
/// the grant gone and the request still reading granted, the next pass records it revoked and tells the
/// box, naming the box's own withdrawal when that is what gave it back. A withdrawal read again does the
/// same itself.
///
/// The stop is made of a revoke that could not write the grants, and the grant then taken away.
///
/// What would make it fail: `revoke_as` not noting that the grant is ending before it goes, or not
/// finishing one it finds noted; `finish_revokes` leaving it, or ending one whose grant stands.
#[test]
fn a_revoke_cut_short_after_the_grant_is_gone_is_finished() {
    for (by, read_again) in [(None, false), (Some("x-1"), false), (Some("x-1"), true)] {
        let (_lock, home, mut env) = fresh_home();
        let _warden = crate::testutil::no_warden();
        lib_is_served(&home, &mut env);
        let r = ask("20261227-100000-1", false);
        decide(&r, true, None).unwrap();
        let lock = grants_path().with_file_name(".git-grants.json.lock");
        std::fs::remove_file(&lock).expect("the lock the grants are written under");
        std::fs::create_dir(&lock).unwrap();
        super::grants::revoke_as(BOX, LIB, by).unwrap_err();
        std::fs::remove_dir(&lock).unwrap();
        assert_eq!(finish_revokes(), Vec::<String>::new(), "its grant stands");
        assert_eq!(answered(&r.id).0, "granted");

        crate::state::access::update_grants(&grants_path(), |all| {
            all.clear();
            Ok(())
        })
        .unwrap();
        assert_eq!(answered(&r.id).0, "granted", "the premise: cut short");
        if read_again {
            super::grants::revoke_as(BOX, LIB, by).unwrap();
        } else {
            assert_eq!(finish_revokes().len(), 1);
        }
        assert_eq!(answered(&r.id).0, "revoked");
        let told = inbox_text(&home);
        assert!(told.contains("revoked"), "{told}");
        assert_eq!(
            told.contains("your withdrawal gave its grant back"),
            by.is_some()
        );
        assert_eq!(finish_revokes(), Vec::<String>::new(), "once");
    }
}

/// Everything in [`BOX`]'s inbox.
fn inbox_text(home: &std::path::Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(home.join(format!("boxes/{BOX}/inbox")))
        .into_iter()
        .flatten()
        .flatten()
    {
        all += &std::fs::read_to_string(entry.path()).unwrap_or_default();
    }
    all
}

/// **The skein before this one, put back, finds no grant and no granted request where a box was let
/// read only**, so it gives that box nothing there rather than a token to push. It is read here as
/// that version's own types read it: with no field for reading only.
///
/// What would make it fail: the grant or the answer stored as an ordinary one with a field added,
/// which that version passes over.
#[test]
fn the_version_before_finds_neither_a_grant_nor_a_granted_request_for_reading_only() {
    #[derive(serde::Deserialize)]
    struct GrantBefore {
        #[serde(rename = "box", default)]
        box_name: String,
        #[serde(default)]
        repo: String,
    }
    #[derive(serde::Deserialize)]
    struct RequestBefore {
        repo: String,
        state: String,
    }
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    github.now().app_on = vec![OWN, LIB];
    identity_with(&home, &[], true);
    decide(&ask("20261227-110000-1", true), true, None).unwrap();
    assert_eq!(grants().len(), 1);

    let before: Vec<GrantBefore> =
        serde_json::from_str(&std::fs::read_to_string(grants_path()).unwrap()).unwrap();
    assert!(
        !before.iter().any(|g| g.repo == LIB || g.box_name == BOX),
        "it would give the box a token to push"
    );
    let answered = decision_path(&Name::new(BOX).unwrap(), "20261227-110000-1");
    let before: RequestBefore =
        serde_json::from_str(&std::fs::read_to_string(answered.unwrap()).unwrap()).unwrap();
    assert_eq!(
        (before.repo.as_str(), before.state.as_str()),
        (LIB, "denied")
    );
    // This version reads its own back as granted.
    let ours = shown();
    assert!(ours[0].given_reads_only, "{:?}", ours[0].state);
}

/// **A token is stored for reading only once GitHub has said that it cannot push**, and one that is
/// stored to push with stays as it is.
///
/// What would make it fail: any of the refusals below saved; a refusal naming no way out; the
/// token to push with turned into one for reading, which stops its boxes pushing.
#[test]
fn a_token_is_stored_for_reading_only_when_github_says_it_cannot_push() {
    let (_lock, home, mut env) = fresh_home();
    let _hold = crate::github::HoldClear::new();
    let _warden = crate::testutil::no_warden();
    let github = GitHub::start();
    env.set("SKEIN_GITHUB_API", &github.1);
    identity_with(&home, &[("own", &[OWN], false)], false);
    let new = secret("new");
    let save = |id: &str, token: &str| {
        save_reading_token(Some("me"), id, "lib", &[LIB.to_string()], Some(token))
            .map_err(|r| r.why)
    };
    let refused = |what: &str| {
        let why = save("lib", &new).expect_err(what);
        assert!(why.contains("Contents: Read-only"), "{what}: {why}");
        assert!(reading_credentials().is_empty(), "{what}: saved");
        assert!(!credential_has_token("lib"), "{what}: its token was kept");
        why
    };
    refused("a token that cannot read it");
    github.now().reads = vec![(LIB, new.clone())];
    github.now().pushes = vec![(LIB, new.clone())];
    assert!(refused("one that can push").contains("it can push to a/lib"));
    github.now().archived = vec![LIB];
    assert!(refused("an archived repository").contains("archived"));
    github.now().archived.clear();
    github.now().pushes = vec![("a/other", new.clone())];
    assert!(refused("one that can push elsewhere").contains("a/other"));
    github.now().pushes.clear();
    github.now().down = true;
    refused("GitHub out of reach");
    github.now().down = false;
    save("lib", &["ghp", "skein-test"].join("_")).expect_err("a classic token");

    save("lib", &new).expect("one that only reads");
    assert_eq!(reading_credentials().len(), 1);
    // It is no token to push with, for its own repository's boxes or a grant's.
    assert!(!write_credentials().iter().any(|c| c.id == "lib"));
    let why = save("own", &new).expect_err("the token to push with became one for reading");
    assert!(why.contains("another name"), "{why}");
    assert!(write_credentials().iter().any(|c| c.id == "own"));
}

/// **A card says why reading only is not possible before it is pressed, with the step, and pressing
/// it says the same.**
///
/// What would make it fail: `read_blocked` not set on a pending request, or set where a token can
/// serve it; [`decide_giving`] recording a grant that nothing can serve.
#[test]
fn a_pending_ask_says_why_reading_only_is_not_possible_and_is_refused_it() {
    let (_lock, home, mut env) = fresh_home();
    let _warden = crate::testutil::no_warden();
    env.set("SKEIN_GITHUB_API", "http://127.0.0.1:1");
    let wide: Stored = ("own", &[OWN, LIB], false);
    let own: Stored = ("own", &[OWN], false);
    let reading: Stored = ("lib-read", &[LIB], true);
    let req = ask("20261227-120000-1", false);
    let blocked = || shown()[0].read_blocked.clone();

    identity_with(&home, &[own], false);
    assert!(
        blocked().contains("Personal has no token for reading a/lib")
            && blocked().contains("Contents: Read-only on a/lib"),
        "{}",
        blocked()
    );
    let why = decide_giving(&req, true, None, Some(true)).expect_err("granted with no token");
    assert_eq!(why, blocked());
    assert!(grants().is_empty());

    identity_with(&home, &[wide, reading], false);
    assert!(
        blocked().contains("The token this box holds for a/one can push to a/lib too"),
        "{}",
        blocked()
    );
    identity_with(&home, &[own, reading], false);
    assert_eq!(blocked(), "");
    decide_giving(&req, true, None, Some(true)).expect("a token serves it");
}
