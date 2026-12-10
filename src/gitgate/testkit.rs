//! Test helpers shared by more than one of this module's test files.

pub(super) fn now() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339("2026-08-13T12:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc)
}

/// A fresh `$SKEIN_HOME`, plus the guards that put it back.
///
/// The pins come **last** so they drop **first**: bindings from one `let` are dropped in
/// reverse, so `$SKEIN_HOME` stops naming the temp directory before the temp directory is
/// removed, and it is put back on the unwinding path as well as the passing one.
pub(super) fn fresh_home() -> (
    crate::testutil::EnvGuard,
    crate::testutil::TempDir,
    crate::testutil::EnvPins,
) {
    let lock = crate::testutil::env_lock();
    let home = crate::testutil::tempdir();
    let mut env = crate::testutil::env_pins();
    env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
    (lock, home, env)
}

/// A stored token for each of `slugs`, so a grant for any of them has something to place: without
/// one, and with no GitHub App, [`super::decide`] refuses to approve (`token_blocker`).
pub(super) fn tokens_for(slugs: &[&str]) {
    for slug in slugs {
        super::store_repo_token(slug, "skein-test-pat").expect("a stored token");
    }
}

/// Repository `repo_id` (so its boxes, `<repo_id>-main`), at `slug`, registered under the first
/// identity, made with no credentials when there is none yet. A box of a repository with no
/// identity is given nothing (SKEIN-1643), and the tests calling this are about a grant, not
/// about that.
pub(super) fn repo_has_an_identity(repo_id: &str, slug: &str) {
    let id = super::update_identities(|ids| {
        if ids.identities.is_empty() {
            ids.identities.push(super::Identity {
                id: "me".into(),
                name: "Personal".into(),
                ..Default::default()
            });
        }
        Ok(ids.identities[0].id.clone())
    })
    .expect("an identity");
    let mut repos = crate::repos::load_repos();
    repos.retain(|r| r.id != repo_id);
    repos.push(crate::repos::Repo {
        id: repo_id.into(),
        source: format!("https://github.com/{slug}.git"),
        identity: Some(id),
        ..Default::default()
    });
    crate::repos::save_repos(&repos).expect("register the repository");
}

/// [`repo_has_an_identity`] for the box these tests ask as: `web-main`, of `acme/web`.
pub(super) fn web_main_has_an_identity() {
    repo_has_an_identity("web", "acme/web");
}
