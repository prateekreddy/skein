//! What a box is called: a short name of its own, the repo it was made in, and the fleet-wide key
//! every path, cgroup and grant is filed under.
//!
//! **A box is not a branch** (rebuild 0.3, SKEIN-1584). It used to be named `<repo id>-<slug of its
//! branch>`, so the name was where skein went to learn both the repo and the branch, and one box per
//! branch fell out of two boxes on one branch getting one name. Now a box is made with a name of its
//! own — typed, or two words [`suggest_short_name`] picks — and starts on the repo's base branch.
//! What branch it is on afterwards is whatever its agent checked out, which the box's probe already
//! records on every prompt and stop (`box-status.sh` → its reports' `registry.json`).
//!
//! **The key keeps the repo prefix**: `<repo id>-<name>` ([`box_key`]). That is the decision that
//! keeps this small — every directory under the fleet root, every placement record, cgroup, grant
//! and launch spec is keyed exactly as before, so nothing is migrated and an existing box keeps the
//! key it has. The short name is what a person sees; the key is what the code passes around.
//!
//! **The repo is recorded, and the record is what is read.** [`record_repo`] writes it into the
//! box's declared state at creation (and the first start of a box made before this), and
//! [`crate::repos::repo_for_box`] answers from it, keeping the longest-prefix rule only for a box
//! with no record (SKEIN-1649). So a box `api-x` of repo `web`, keyed `web-api-x`, is `web`'s even
//! with a repo `web-api` registered, and a repo registered later with a longer matching id cannot
//! take over a box that was made before it.

use super::*;

/// The longest short name accepted. Generous for a typed name, and far below what
/// [`valid_name`] allows for the key it becomes part of.
pub const SHORT_NAME_MAX: usize = 40;

/// Is this a short name a box can be given?
///
/// Lowercase letters, digits and `-`, starting and ending with a letter or digit. Narrower than
/// [`valid_name`] on purpose: the key `<repo id>-<name>` has to stay a valid name for every path
/// it is joined onto, and a name that is only lowercase words reads the same in a URL, a terminal
/// tab and a cgroup.
pub fn valid_short_name(short: &str) -> bool {
    let alnum = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    !short.is_empty()
        && short.len() <= SHORT_NAME_MAX
        && short.chars().all(|c| alnum(c) || c == '-')
        && short.chars().next().is_some_and(alnum)
        && short.chars().last().is_some_and(alnum)
}

/// The fleet-wide key of the box `short` in repo `repo_id`: `<repo id>-<short>`.
///
/// The page's `${repo}-${name}` must be this and nothing more — no slugging. A short name that
/// needed slugging is refused by [`valid_short_name`] instead, so the key the page asks for and the
/// key skein files the box under cannot come apart.
pub fn box_key(repo_id: &str, short: &str) -> String {
    format!("{repo_id}-{short}")
}

/// The short name inside a key, given the repo it belongs to. `None` when the key is not that
/// repo's — which, for a box made before names were recorded, is also how a prefix mismatch shows.
pub fn short_name_of<'a>(key: &'a str, repo_id: &str) -> Option<&'a str> {
    key.strip_prefix(repo_id)?
        .strip_prefix('-')
        .filter(|s| !s.is_empty())
}

/// The declared flag that holds the repo a box was made in.
const REPO_FLAG: &str = "repo";

// The copy of the same answer in the box's state directory, which outlives a destroy, is
// `state::boxes::repo_id`, `repo-id`: read only by the cost reader, for boxes that no longer
// exist, and under a different name from [`REPO_FLAG`] so it is never mistaken for one of the
// security-deciding answers that used to live in that directory.

/// Record the repo a box was made in.
///
/// Twice, for two readers. In [`box_declared`], which is host-only and swept at destroy, so a box
/// later made under the same key inherits nothing (SKEIN-736) — this is what
/// [`crate::repos::repo_for_box`] reads. And in [`crate::state::boxes::of_box`], which is read-only inside the box and
/// survives the destroy, so the cost reader can still say which repo a destroyed box's spend
/// belonged to. The second is best-effort: a box whose cost cannot be attributed later is a smaller
/// failure than a box that cannot be made.
pub fn record_repo(key: &str, repo_id: &str) -> Result<(), String> {
    if repo_id.is_empty() || !valid_name(repo_id) {
        return Err(format!("unusable repo id {repo_id:?}"));
    }
    let Some(name) = Name::new(key) else {
        return Err(format!("unusable box name {key:?}"));
    };
    declared_write(&name, REPO_FLAG, repo_id.as_bytes())?;
    let state = crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str());
    if let Err(why) = std::fs::create_dir_all(&state)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            write_atomic(
                &crate::state::boxes::repo_id(&skein_home(), name.as_str()),
                &state,
                repo_id.as_bytes(),
            )
        })
    {
        eprintln!(
            "skein: {key} is recorded as a box of {repo_id}, but the copy its cost is attributed by \
             after a destroy could not be written: {why}"
        );
    }
    Ok(())
}

/// The repo recorded for a live box, or `None` for a box made and never started since before the
/// record existed.
///
/// Read straight from [`box_declared`]; [`crate::repos::repo_for_box`] asks this first, for every
/// box. `Err` for a record that is there and cannot be read: guessing from the name instead can give
/// the box another repo's.
pub fn recorded_repo(key: &str) -> Result<Option<String>, String> {
    let Some(name) = Name::new(key) else {
        return Ok(None);
    };
    let path = box_declared(&name).join(REPO_FLAG);
    match std::fs::read_to_string(&path) {
        Ok(said) => Ok(Some(said.trim().to_string()).filter(|s| !s.is_empty())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "skein cannot read which repo {key} is of ({}: {e})",
            path.display()
        )),
    }
}

/// The repo a box was made in, live or destroyed: the declared record, else the copy in its state
/// directory. For the cost reader; everything that acts on a live box asks
/// [`crate::repos::repo_for_box`].
pub fn made_in_repo(key: &str) -> Option<String> {
    // One that cannot be read has the same answer in the copy.
    recorded_repo(key).ok().flatten().or_else(|| {
        let name = Name::new(key)?;
        std::fs::read_to_string(crate::state::boxes::repo_id(&skein_home(), name.as_str()))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    })
}

/// Is a box already filed under this key?
///
/// [`disk::presence`]'s answer, as one about to make the box asks it. A create that failed before it
/// cloned left no box, so asking again is allowed and overwrites what that attempt recorded; one that
/// got further left a tree, and the box is restarted rather than made again.
///
/// `Err` when skein cannot tell (SKEIN-360): "no box by that name" is then a guess, and each caller
/// says what it does instead of guessing.
pub fn name_taken(key: &str) -> Result<bool, String> {
    let Some(name) = Name::new(key) else {
        return Ok(false);
    };
    match disk::presence(&name, disk::Asker::Create) {
        disk::Presence::Gone => Ok(false),
        disk::Presence::Here(_) | disk::Presence::AskedFor => Ok(true),
        disk::Presence::CannotTell(why) => Err(why),
    }
}

/// Why a new box was not admitted.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// The request itself is wrong: a bad name, an unknown repo.
    Bad(String),
    /// A box is already filed under that key.
    Taken(String),
}

/// Admit a new box under `key`, record the repo it is made in, and hand that repo back.
///
/// `repo` is the id the person picked. The key must be `<repo>-<short>` with a
/// [`valid_short_name`], and the repo is recorded as given — whatever the prefix rule would make of
/// the key, because the record is what [`crate::repos::repo_for_box`] reads. An empty `repo` is
/// refused: a page from before short names sent none and had the prefix rule pick, and every page
/// and verb since names it (SKEIN-1513).
///
/// A key some box already has is refused. That is what replaces the one-box-per-branch
/// rule that used to fall out of naming: two boxes may sit on the same branch, and two boxes may
/// not have the same name.
pub fn admit_new_box(key: &str, repo: &str) -> Result<Repo, Refused> {
    // First, so a machine set to hold no repos says that, not that the repo is unknown.
    if let Some(why) = crate::config::holds_refusal() {
        return Err(Refused::Bad(why));
    }
    if !valid_name(key) {
        return Err(Refused::Bad(format!("{key:?} is not a usable box name")));
    }
    let id = repo.trim();
    if id.is_empty() {
        return Err(Refused::Bad(format!(
            "{key}: a new box names the repo it is made in, and this asked for none. Reload the \
             page and make it again; the page names the repo"
        )));
    }
    let repo = load_repos()
        .map_err(Refused::Bad)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| {
            Refused::Bad(format!(
                "no registered repo {id:?} — the rail lists the repos skein knows"
            ))
        })?;
    match short_name_of(key, id) {
        Some(short) if valid_short_name(short) => {}
        _ => {
            return Err(Refused::Bad(format!(
                "a box of {id} is called {id}-<name>, where <name> is lowercase letters, \
                 digits and dashes, at most {SHORT_NAME_MAX} long; {key:?} is not"
            )))
        }
    }
    // No refusal for a key the prefix rule would give to another repo (`api-x` of `web` is
    // `web-api-x`, which the prefix hands to `web-api`): the repo is recorded below, and
    // `repo_for_box` reads the record before it reads the name.
    // Before the name is recorded, so a box refused for an archived repo leaves nothing behind.
    crate::repos::refuse_if_archived(&repo.id, key).map_err(Refused::Bad)?;
    // Held until the box is on record as asked for, so neither a delete of an earlier box of the
    // name nor the server's sweep takes what this writes.
    let lock = crate::state::locks::box_start(&skein_home(), key);
    let _one = match crate::state::locks::take_within(&lock, Duration::from_secs(1)) {
        Ok(None) => {
            return Err(Refused::Taken(format!(
                "a box called {key} is being started or deleted now. Pick another name, or ask \
                 again once that is done."
            )))
        }
        held => held.map_err(Refused::Bad)?,
    };
    // One asked for whose command has written nothing yet: this would take away what it was given.
    if start_in_progress(key) {
        return Err(Refused::Taken(format!("{key} is already starting.")));
    }
    // A census that failed refuses the create: a box made over one skein could not see would share
    // its checkout and its state directory.
    let taken = name_taken(key).map_err(|why| {
        Refused::Bad(format!(
            "skein could not tell whether a box called {key} already exists ({why}), so it made \
             none. Once skein can read it, ask again."
        ))
    })?;
    if taken {
        return Err(Refused::Taken(format!(
            "a box called {key} already exists. Pick another name, or restart that box if it is \
             the one you meant."
        )));
    }
    let made = Name::new(key).ok_or_else(|| format!("unusable box name {key:?}"));
    made.and_then(|name| disk::begin_new_box(&name))
        .map_err(Refused::Bad)?;
    record_repo(key, &repo.id).map_err(Refused::Bad)?;
    Ok(repo)
}

/// Admit `key`'s create a second time, and hand back what the first was given: its branch and
/// agent, from the launch spec (SKEIN-2084).
///
/// Only for a box whose first start failed or was stopped and that has no placement: its repo, its launch spec and
/// its first task are all on record, so the person who opens it is not asked for them again. A box
/// that is placed is started from its own checkout by opening it, a start still running is not run
/// twice, and a name with no failed start was never asked for. What a failed start left on disk is
/// kept, because the start carries on from it.
pub fn admit_again(key: &str) -> Result<crate::state::launch::LaunchSpec, Refused> {
    if let Some(why) = crate::config::holds_refusal() {
        return Err(Refused::Bad(why));
    }
    if !valid_name(key) {
        return Err(Refused::Bad(format!("{key:?} is not a usable box name")));
    }
    if crate::place::shared_record(key).is_some() {
        return Err(Refused::Taken(format!(
            "{key} has been made already: opening its Agent or Shell tab starts it."
        )));
    }
    if start_in_progress(key) {
        return Err(Refused::Taken(format!("{key} is already starting.")));
    }
    if !first_start_ended(key) {
        return Err(Refused::Bad(format!(
            "skein has no failed or stopped start of a box called {key} to run again."
        )));
    }
    let repo = crate::repos::repo_for_box(key)
        .map_err(Refused::Bad)?
        .ok_or_else(|| {
            Refused::Bad(format!(
                "{key} belongs to no repo skein has, so there is nothing to make it from."
            ))
        })?;
    crate::repos::refuse_if_archived(&repo.id, key).map_err(Refused::Bad)?;
    Ok(crate::repos::launch_spec(key).unwrap_or_default())
}

const FIRST: &[&str] = &[
    "amber", "brisk", "calm", "clever", "crisp", "dapper", "eager", "fond", "gentle", "glad",
    "golden", "hardy", "jolly", "keen", "lively", "lucky", "mellow", "merry", "nimble", "plucky",
    "quiet", "rapid", "rosy", "sharp", "snug", "steady", "sunny", "swift", "tidy", "witty",
];

const SECOND: &[&str] = &[
    "badger", "beacon", "birch", "brook", "canyon", "cedar", "comet", "falcon", "fern", "harbor",
    "heron", "lantern", "maple", "meadow", "otter", "pebble", "pine", "quarry", "raven", "ridge",
    "river", "robin", "sparrow", "spruce", "summit", "thistle", "tide", "willow", "wren", "yarrow",
];

/// A fresh random number, from the hasher seed std already draws from the OS for every map. One
/// draw per call, which is all a name suggestion needs, and no dependency for it.
fn draw() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// Two words, `<adjective>-<noun>`, from `n`.
fn two_words(n: u64) -> String {
    let first = FIRST[(n % FIRST.len() as u64) as usize];
    let second = SECOND[((n / FIRST.len() as u64) % SECOND.len() as u64) as usize];
    format!("{first}-{second}")
}

/// A short name nobody in `repo_id` has, for the create dialog to fill in.
///
/// Two words picked at random; a pick whose key is taken is drawn again, and after enough misses a
/// number is put on the end, so this always answers. A suggestion is not a reservation: the create
/// itself is what [`admit_new_box`] checks, and two dialogs that were offered the same name meet
/// its refusal rather than one box.
pub fn suggest_short_name(repo_id: &str) -> String {
    // A census that failed reads as "not taken" here, and only here: a suggestion reserves nothing,
    // and [`admit_new_box`] refuses the create itself when it cannot tell (SKEIN-360).
    suggest_with(repo_id, &mut draw, |key| name_taken(key).unwrap_or(false))
}

fn suggest_with(
    repo_id: &str,
    next: &mut dyn FnMut() -> u64,
    taken: impl Fn(&str) -> bool,
) -> String {
    for _ in 0..32 {
        let short = two_words(next());
        if !taken(&box_key(repo_id, &short)) {
            return short;
        }
    }
    let base = two_words(next());
    (2u32..)
        .map(|n| format!("{base}-{n}"))
        .find(|short| !taken(&box_key(repo_id, short)))
        .unwrap_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{env_lock, env_pins, tempdir};

    fn repo(id: &str, home: &std::path::Path) -> Repo {
        let store = home.join("stores").join(id).join(".claude");
        std::fs::create_dir_all(&store).unwrap();
        Repo {
            id: id.into(),
            source: format!("https://example.com/{id}.git"),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        }
    }

    /// **A short name is words, and the key is the repo id and the name joined by a dash — no
    /// slugging in between.** The page builds `${repo}-${name}` itself; if skein slugged here, a
    /// name the page accepted would be filed under a key the page never asked for.
    ///
    /// What would make it fail: accepting an uppercase, slashed, dotted or edge-dashed name (each
    /// is a case below), or a `box_key` that transforms what it is given.
    #[test]
    fn a_short_name_is_lowercase_words_and_the_key_is_repo_dash_name() {
        for good in ["swift-otter", "a", "fix-login-2", "x9"] {
            assert!(valid_short_name(good), "{good} was refused");
        }
        for bad in [
            "",
            "Swift-Otter",
            "feat/auth",
            "-lead",
            "trail-",
            "dot.ted",
            "under_score",
            &"x".repeat(SHORT_NAME_MAX + 1),
        ] {
            assert!(!valid_short_name(bad), "{bad:?} was accepted");
        }
        assert_eq!(box_key("web", "swift-otter"), "web-swift-otter");
        assert_eq!(short_name_of("web-swift-otter", "web"), Some("swift-otter"));
        assert_eq!(short_name_of("web-api-x", "web-api"), Some("x"));
        assert_eq!(short_name_of("web", "web"), None);
        assert_eq!(short_name_of("other-x", "web"), None);
    }

    /// **A box is made in the repo asked for, even under a key another repo's id would claim, and
    /// the repo it was made in is recorded where it outlives the box.**
    ///
    /// Repos `web` and `web-api`, and a box `api-x` asked for in `web`: its key is `web-api-x`,
    /// which the longest-prefix rule hands to `web-api`. It is admitted as `web`'s and recorded so,
    /// and [`crate::repos::repo_for_box`] — what the clone, the store, the mounts and the git scope
    /// all ask — answers `web` for it (SKEIN-1649). The record is also in the state-directory copy
    /// the cost reader falls back to after a destroy.
    ///
    /// What would make it fail: `admit_new_box` refusing the key again, or recording the prefix's
    /// answer rather than the repo asked for (`admitted in web`); `repo_for_box` reading the name
    /// before the record (`read as web's`); or `record_repo` writing only the declared copy
    /// (`the copy outlives the declared record`).
    #[test]
    fn a_key_another_repo_would_claim_is_admitted_in_the_repo_asked_for_and_recorded() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        crate::repos::save_repos(&[repo("web", &home), repo("web-api", &home)]).unwrap();

        let overlapping = admit_new_box("web-api-x", "web").expect("admitted");
        assert_eq!(overlapping.id, "web", "admitted in web");
        assert_eq!(recorded_repo("web-api-x").unwrap().as_deref(), Some("web"));
        assert_eq!(
            repo_for_box("web-api-x").unwrap().map(|r| r.id).as_deref(),
            Some("web"),
            "a box made in web was not read as web's"
        );
        let admitted = admit_new_box("web-swift-otter", "web").expect("admitted");
        assert_eq!(admitted.id, "web");
        assert_eq!(
            recorded_repo("web-swift-otter").unwrap().as_deref(),
            Some("web")
        );
        std::fs::remove_dir_all(box_declared(
            &crate::util::Name::new("web-swift-otter").unwrap(),
        ))
        .unwrap();
        assert_eq!(recorded_repo("web-swift-otter").unwrap(), None);
        assert_eq!(
            made_in_repo("web-swift-otter").as_deref(),
            Some("web"),
            "the copy outlives the declared record"
        );
        // A create that names no repo is refused, and records nothing.
        assert!(matches!(
            admit_new_box("web-api-feat-x", " "),
            Err(Refused::Bad(_))
        ));
        assert_eq!(recorded_repo("web-api-feat-x").unwrap(), None);
    }

    /// **Two boxes of one repo may be made on the same branch, and two boxes may not share a name.**
    ///
    /// The rule that replaced one-box-per-branch. Neither half used to be expressible: a box's name
    /// was its branch, so a second box on `main` was the first box. Now the branch is not part of
    /// admitting a box at all, and the name is what must be unique — checked against the registers
    /// that say a box exists, not against a guess.
    ///
    /// What would make it fail: `admit_new_box` not consulting `name_taken` (the second
    /// `swift-otter` is then admitted), or one that refused on the repo rather than the key (the
    /// second box of `web` is then refused).
    #[test]
    fn two_boxes_of_one_repo_are_admitted_and_one_name_is_not_admitted_twice() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        crate::repos::save_repos(&[repo("web", &home)]).unwrap();

        admit_new_box("web-swift-otter", "web").expect("the first box");
        // It exists now: its tree is in the fleet root, as `clone_script` leaves it.
        std::fs::create_dir_all(fleet.join("web-swift-otter/tree")).unwrap();
        admit_new_box("web-calm-heron", "web").expect("a second box of the same repo");
        match admit_new_box("web-swift-otter", "web") {
            Err(Refused::Taken(why)) => assert!(why.contains("already exists"), "{why}"),
            other => panic!("a second box under one name was not refused as taken: {other:?}"),
        }
        assert!(matches!(
            admit_new_box("web-Bad_Name", "web"),
            Err(Refused::Bad(_))
        ));
        assert!(matches!(
            admit_new_box("web-x", "nope"),
            Err(Refused::Bad(_))
        ));
        assert!(matches!(
            admit_new_box("other-x", "web"),
            Err(Refused::Bad(_))
        ));
    }

    /// **A create is refused when skein cannot tell whether the name is taken** (SKEIN-360).
    ///
    /// `name_taken` read `places` through a `placed_boxes` that flattened a listing error to no
    /// boxes, so "could not look" answered "not taken" and a second box could be made over a first
    /// skein could not see. `places` as a plain file fails the listing for root and anyone else.
    ///
    /// What would make it fail: `admit_new_box` reading a failed census as not taken (admitted), or
    /// `live_box_names` flattening the `places` error again (admitted).
    #[test]
    fn a_create_is_refused_when_skein_cannot_tell_whether_the_name_is_taken() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        crate::repos::save_repos(&[repo("web", &home)]).unwrap();
        std::fs::write(crate::state::places::dir(&home), b"not a directory").unwrap();

        match admit_new_box("web-swift-otter", "web") {
            Err(Refused::Bad(why)) => assert!(
                why.contains("could not tell whether a box called web-swift-otter already exists")
                    && why.contains("places"),
                "the refusal does not say what skein could not read: {why}"
            ),
            other => panic!("a create went ahead without knowing the name was free: {other:?}"),
        }
    }

    /// **A create is admitted again only for a box whose first start failed, and hands back the
    /// branch and agent it was given** (SKEIN-2084).
    ///
    /// What would make it fail: `admit_again` without its placement check (the placed box is made
    /// over), without its failure check (a name nobody asked for is made), or answering a default
    /// spec rather than the box's (the branch is lost).
    #[test]
    fn a_failed_create_is_admitted_again_with_what_it_was_given_and_nothing_else_is() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        crate::repos::save_repos(&[repo("web", &home)]).unwrap();
        admit_new_box("web-swift-otter", "web").expect("the first create");
        assert!(
            matches!(admit_again("web-swift-otter"), Err(Refused::Bad(_))),
            "a box with no failed start was made again"
        );
        crate::repos::write_launch_spec_for_agent("web-swift-otter", "feat/x", "claude").unwrap();
        remember_start_failure("web-swift-otter", "the clone was refused");
        let spec = admit_again("web-swift-otter").expect("a failed create");
        assert_eq!(
            (spec.branch.as_str(), spec.agent.as_str()),
            ("feat/x", "claude")
        );

        let places = crate::state::places::dir(&home);
        std::fs::create_dir_all(&places).unwrap();
        std::fs::write(
            places.join("web-swift-otter.json"),
            r#"{"sandbox":"s","ns_pid":0,"home":"","tree":""}"#,
        )
        .unwrap();
        assert!(
            matches!(admit_again("web-swift-otter"), Err(Refused::Taken(_))),
            "a placed box was made again"
        );
    }

    /// **No new box is admitted into an archived repo, and the refused name is not recorded**
    /// (SKEIN-1657). What would make it fail: `admit_new_box` not asking
    /// `repos::refuse_if_archived` (admitted), or asking it after `record_repo` (the name is left
    /// recorded for a box that was never made).
    #[test]
    fn no_box_is_admitted_into_an_archived_repo() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        let mut web = repo("web", &home);
        web.archived = true;
        crate::repos::save_repos(&[web]).unwrap();
        match admit_new_box("web-swift-otter", "web") {
            Err(Refused::Bad(why)) => assert!(why.contains("web, which is archived"), "{why}"),
            other => panic!("admitted into an archived repo: {other:?}"),
        }
        assert_eq!(recorded_repo("web-swift-otter").unwrap(), None);
    }

    /// **No box is admitted on a machine set to hold no repos, and the sentence names the machine
    /// and the switch** (SKEIN-1739). The repo is registered by hand here, since the switch cannot
    /// be turned off over one: the refusal must not depend on that. What would make it fail:
    /// `admit_new_box` not asking `config::holds_refusal` (admitted), or asking it after
    /// `record_repo` (the name is left recorded).
    #[test]
    fn no_box_is_admitted_on_a_machine_set_to_hold_no_repos() {
        let _g = env_lock();
        let home = tempdir();
        let fleet = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", &fleet);
        crate::repos::save_repos(&[repo("web", &home)]).unwrap();
        std::fs::write(
            crate::state::home::config(&home),
            r#"{"holds_repos":false}"#,
        )
        .unwrap();
        let said = crate::config::holds_refusal().expect("the switch is off");
        match admit_new_box("web-swift-otter", "web") {
            Err(Refused::Bad(why)) => assert_eq!(why, said),
            other => panic!("a box was admitted with Holds off: {other:?}"),
        }
        assert_eq!(recorded_repo("web-swift-otter").unwrap(), None);
        std::fs::write(crate::state::home::config(&home), r#"{"holds_repos":true}"#).unwrap();
        admit_new_box("web-swift-otter", "web").expect("admitted with Holds on");
    }

    /// **A suggestion is never a name the repo already has.** Drawn again past a taken one, and
    /// numbered when the draws keep missing, so the dialog is always handed something it can use.
    ///
    /// What would make it fail: a suggester that returns its first draw unchecked (the first
    /// assertion gets `amber-badger`), or one that gives up and returns a taken name when every
    /// draw misses (the second).
    #[test]
    fn a_suggested_name_is_one_the_repo_does_not_have() {
        let mut zero = || 0u64;
        let taken = |key: &str| key == "web-amber-badger";
        let first = suggest_with("web", &mut || 0u64, |_| false);
        assert_eq!(first, "amber-badger");
        let short = suggest_with("web", &mut zero, taken);
        assert_eq!(short, "amber-badger-2");
        let mut n = 0u64;
        let mut counting = || {
            n += 1;
            n
        };
        let short = suggest_with("web", &mut counting, |_| false);
        assert!(valid_short_name(&short), "{short}");
        assert_eq!(short.split('-').count(), 2, "{short}");
    }
}
