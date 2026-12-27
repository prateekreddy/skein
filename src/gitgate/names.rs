//! **A repository renamed on GitHub goes on being the same one here.**
//!
//! skein files nearly everything about a repository under its GitHub name: its address, the tokens
//! ticked for it, what boxes were granted, the files their tokens are in. GitHub sends a request
//! for an old name on by the repository's number, but skein follows no redirect with a credential,
//! and the App's token is given by the present name only. So what each name in use is called now is
//! asked of GitHub ([`follow_names`]), and [`record_rename`] moves everything at once.
//!
//! **Only by the number.** A name given up can be taken by another repository, so a name is
//! followed only to where GitHub says the repository with the recorded number is, and a name that
//! has another number now is given no token until the owner says it is the one they mean
//! ([`meant`]).

use super::*;
use crate::github::About;
use crate::state::github_names::{Former, Names};
use std::collections::BTreeMap;

fn on_record() -> Names {
    crate::state::github_names::read(&crate::config::skein_home())
}

/// The name the repository called `slug` has now, as far as skein has learned.
pub fn present_name(slug: &str) -> String {
    on_record().present(slug)
}

/// GitHub's number for the repository at `slug`, once it has been learned.
pub(super) fn number_of(slug: &str) -> Option<u64> {
    let names = on_record();
    names.ids.get(&slug.to_ascii_lowercase()).copied()
}

/// Why nothing is given out for `slug`: GitHub says the name is another repository's now.
pub fn taken(slug: &str) -> Option<String> {
    on_record()
        .taken
        .contains_key(&slug.to_ascii_lowercase())
        .then(|| {
            format!(
                "GitHub says {slug} is another repository now than the one skein knew by that \
                 name, so skein uses no credential for it. If the one there now is the one you \
                 mean, add {slug} again by its address, or store a token for it again under \
                 Settings → GitHub identities"
            )
        })
}

/// The owner named `slug` themselves, so the repository there now is the one they mean.
pub(crate) fn meant(slug: &str) -> Result<(), String> {
    let key = slug.to_ascii_lowercase();
    if !on_record().taken.contains_key(&key) {
        return Ok(());
    }
    change(|names| {
        names.taken.remove(&key);
        names.ids.remove(&key);
    })
}

/// The name to add a repository under that was asked for as `slug`: what it is called now when
/// `slug` is a name it had before and GitHub still sends on to it.
pub(crate) fn name_to_add(slug: &str) -> Result<String, String> {
    let key = slug.to_ascii_lowercase();
    if let Some(before) = on_record().former.get(&key) {
        note_reuse(&Asker::default(), &key, before.id)?;
    }
    Ok(present_name(slug))
}

fn change(f: impl FnOnce(&mut Names)) -> Result<(), String> {
    crate::secret::make_dir(&crate::state::home::private(&crate::config::skein_home()))?;
    crate::state::github_names::update(&crate::config::skein_home(), f)
}

/// Asks GitHub which repository is where, with whatever skein holds that can see it. What it is
/// given is used for the question and placed nowhere.
#[derive(Default)]
struct Asker {
    /// The App's JWT, `None` when there is no usable App. Signed once a pass.
    app: std::cell::OnceCell<Option<Secret>>,
    /// The App's read token for each installation met.
    installations: std::cell::RefCell<BTreeMap<i64, std::rc::Rc<Secret>>>,
    /// Why GitHub could not be reached, once it could not: nothing more is asked, since the boxes'
    /// tokens wait for this.
    out_of_reach: std::cell::OnceCell<String>,
}

/// A repository as GitHub describes it: its number, and its name now.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    id: u64,
    name: String,
}

enum Said {
    Is(Found),
    MovedTo(u64),
    None,
}

impl Asker {
    /// What is at `path`, `/repos/<owner>/<name>` or `/repositories/<number>`, asked with the
    /// credentials that serve `slug`. `Err` when one of them got no answer and no other saw it, or
    /// when there is none to ask with.
    fn ask(&self, slug: &str, path: &str) -> Result<Said, String> {
        if let Some(why) = self.out_of_reach.get() {
            return Err(why.clone());
        }
        let mut unsaid = format!("skein holds nothing to ask about {slug} with");
        let whose = repo_identity(slug);
        let identities = match &whose {
            RepoIdentity::Unassigned => load_identities().unwrap_or_default(),
            RepoIdentity::Assigned(mine) => Identities {
                identities: vec![mine.clone()],
            },
            _ => Identities::default(),
        };
        let ticked = flat_stored_tokens(&identities)
            .into_iter()
            .filter(|c| c.repos.iter().any(|r| same_repo(r, slug)))
            .filter_map(|c| crate::secret::read(&credential_token_path(&c.id)).ok()?);
        let hosts = [environment_token, read_pat, gh_login];
        let answers = ticked
            .map(|token| crate::github::get_about(path, &token))
            .chain(std::iter::once_with(|| self.ask_as_app(&whose, path)).flatten())
            .chain(hosts.into_iter().filter_map(|token| {
                let token = token()?;
                Some(crate::github::get_about(path, &token))
            }));
        // Nobody asked is no answer; one that was asked and could not see it is.
        let mut seen_by_none = false;
        let mut failed = false;
        for answer in answers {
            match answer {
                Ok(About::Is(repo)) => {
                    let id = repo.get("id").and_then(|v| v.as_u64());
                    let name = repo.get("full_name").and_then(|v| v.as_str());
                    match (id, name) {
                        (Some(id), Some(name)) if slug_is_nameable(name) => {
                            return Ok(Said::Is(Found {
                                id,
                                name: name.to_string(),
                            }))
                        }
                        _ => {
                            failed = true;
                            unsaid = "GitHub named no repository in its answer".to_string();
                        }
                    }
                }
                Ok(About::MovedTo(id)) => return Ok(Said::MovedTo(id)),
                Ok(About::None) => seen_by_none = true,
                Err(why) if crate::github::unreachable_for_now(&why) => {
                    return Err(self.out_of_reach.get_or_init(|| why).clone())
                }
                Err(why) => {
                    failed = true;
                    unsaid = why;
                }
            }
        }
        match seen_by_none && !failed {
            true => Ok(Said::None),
            false => Err(unsaid),
        }
    }

    /// [`Asker::ask`] as the GitHub App, for a repository whose identity holds it or that is in
    /// none: which installation has the repository, and then the question with a token that reads
    /// what that installation does. `None` when there is no App to ask as.
    fn ask_as_app(&self, whose: &RepoIdentity, path: &str) -> Option<Result<About, String>> {
        if !(whose.owns_app() || matches!(whose, RepoIdentity::Unassigned)) {
            return None;
        }
        let jwt = self.app.get_or_init(|| {
            let (id, key) = app_credentials().ok()?;
            sign_jwt(&jwt_claim(&id, chrono::Utc::now().timestamp()), &key).ok()
        });
        let jwt = jwt.as_ref()?;
        Some(self.ask_with_app(jwt, path))
    }

    fn ask_with_app(&self, jwt: &Secret, path: &str) -> Result<About, String> {
        let id = match crate::github::get_about(&format!("{path}/installation"), jwt)? {
            About::Is(found) => found
                .get("id")
                .and_then(|v| v.as_i64())
                .ok_or("GitHub gave an installation without its number")?,
            other => return Ok(other),
        };
        let held = self.installations.borrow().get(&id).cloned();
        let token = match held {
            Some(token) => token,
            None => {
                let token = std::rc::Rc::new(mint_read_token(id)?);
                self.installations.borrow_mut().insert(id, token.clone());
                token
            }
        };
        crate::github::get_about(path, &token)
    }

    /// Where the repository with the number `id` is now, or `None` when nothing skein holds for
    /// `slug` can see it.
    fn by_number(&self, slug: &str, id: u64) -> Result<Option<Found>, String> {
        Ok(match self.ask(slug, &format!("/repositories/{id}"))? {
            Said::Is(found) if found.id == id => Some(found),
            _ => None,
        })
    }

    /// Which repository the name `slug` leads to now.
    fn number_at(&self, slug: &str) -> Result<Option<u64>, String> {
        Ok(match self.ask(slug, &crate::github::repo_path(slug))? {
            Said::Is(found) => Some(found.id),
            Said::MovedTo(id) => Some(id),
            Said::None => None,
        })
    }
}

/// Record whether the name `was` still leads to repository `id`, which had it before. A name that
/// leads nowhere does not. One GitHub would not say about stays as it was recorded.
fn note_reuse(asker: &Asker, was: &str, id: u64) -> Result<(), String> {
    // Asked with what serves the repository now, which is what can see the redirect.
    let now = present_name(was);
    let asked = match asker.ask(&now, &crate::github::repo_path(was))? {
        Said::Is(found) => Some(found.id),
        Said::MovedTo(at) => Some(at),
        Said::None => None,
    };
    let reused = asked != Some(id);
    let recorded = on_record();
    if recorded.former.get(was).is_some_and(|f| f.reused == reused) {
        return Ok(());
    }
    change(|names| {
        if let Some(before) = names.former.get_mut(was) {
            before.reused = reused;
        }
    })
}

/// Every GitHub name skein holds something under: the repos', the ticks', the grants' and the
/// pairs', each once whatever its case. `Err` when one of those lists cannot be read, since what is
/// not named here is forgotten ([`follow_names`]).
fn names_in_use() -> Result<Vec<String>, String> {
    let mut all: Vec<String> = crate::repos::load_repos()?
        .iter()
        .filter_map(repo_slug)
        .collect();
    let ticked = flat_stored_tokens(&load_identities()?);
    all.extend(ticked.into_iter().flat_map(|c| c.repos));
    if let Some(unread) = grants_unread().or_else(pair_grants_unread) {
        return Err(unread.says);
    }
    all.extend(grants().into_iter().map(|g| g.repo));
    all.extend(pair_grants().into_iter().flat_map(|p| [p.from, p.repo]));
    all.retain(|slug| slug_is_nameable(slug));
    all.sort_by_key(|slug| slug.to_ascii_lowercase());
    all.dedup_by(|a, b| same_repo(a, b));
    Ok(all)
}

/// **Learn what each repository skein uses is called now, and follow the ones that were renamed**:
/// the start of the server's twenty-minute token pass. A line for its log per thing that changed or
/// could not be done.
pub fn follow_names() -> Vec<String> {
    let in_use = match names_in_use() {
        Ok(in_use) => in_use,
        Err(why) => return vec![format!("no renamed repository was looked for: {why}")],
    };
    let mut said = Vec::new();
    // What is not in use any more is forgotten, so using the name again starts from what is there.
    let unused = |key: &String| !in_use.iter().any(|slug| slug.eq_ignore_ascii_case(key));
    let names = on_record();
    if names.ids.keys().chain(names.taken.keys()).any(unused) {
        said.extend(
            change(|names| {
                names.ids.retain(|key, _| !unused(key));
                names.taken.retain(|key, _| !unused(key));
            })
            .err(),
        );
    }
    said.extend(follow(&in_use));
    said.extend(follow_checkouts());
    said
}

/// [`follow_names`] for the names in `problems` that a refresh of box `box_name` was told have
/// moved: whether any was followed.
pub(super) fn follow_moved(box_name: &str, problems: &[String]) -> bool {
    let moved = |slug: &String| {
        problems
            .iter()
            .filter(|p| crate::github::has_moved(p))
            .filter_map(|p| p.strip_prefix(slug.as_str()))
            .any(|rest| rest.starts_with([':', ',']))
    };
    // One that cannot be told has no token that a refusal could name.
    let mut held = vec![box_repo_slug(box_name).unwrap_or_default()];
    held.extend(
        live_grants_for(box_name, chrono::Utc::now())
            .into_iter()
            .map(|g| g.repo),
    );
    held.retain(|slug| !slug.is_empty() && moved(slug));
    if held.is_empty() {
        return false;
    }
    for line in follow(&held) {
        eprintln!("skein: {line}");
    }
    held.iter().any(|slug| present_name(slug) != *slug)
}

fn follow(in_use: &[String]) -> Vec<String> {
    let mut said = Vec::new();
    let asker = Asker::default();
    // One cut short goes on first, before anything new is filed under the name it leaves.
    for (was, before) in on_record().former {
        if !before.carried {
            said.extend(carry_and_note(&was, &before.now));
        }
        if let Err(why) = note_reuse(&asker, &was, before.id) {
            said.push(format!("could not ask GitHub where {was} leads: {why}"));
        }
    }
    let names = on_record();
    // Where each repository in use is, by the name skein has it under.
    let mut at: Vec<(String, Found)> = Vec::new();
    let mut taken: BTreeMap<String, u64> = BTreeMap::new();
    for slug in in_use {
        let key = slug.to_ascii_lowercase();
        let before = names.former.get(&key).filter(|f| !f.reused).map(|f| f.id);
        let known = before.or(names.ids.get(&key).copied());
        let found = match known {
            Some(id) => asker.by_number(slug, id),
            None => asker.number_at(slug).and_then(|id| match id {
                Some(id) => asker.by_number(slug, id),
                None => Ok(None),
            }),
        };
        match (found, known) {
            (Ok(Some(found)), _) => at.push((slug.clone(), found)),
            // Out of sight: gone, or made private. The name says whether another has its place.
            (Ok(None), Some(id)) => {
                if let Ok(Some(other)) = asker.number_at(slug) {
                    if other != id {
                        taken.insert(key, other);
                    }
                }
            }
            // No answer, or nothing here can see it: what is recorded stands.
            _ => {}
        }
    }
    let ids: BTreeMap<String, u64> = at
        .iter()
        .map(|(slug, found)| (slug.to_ascii_lowercase(), found.id))
        .collect();
    let (here, mut moves): (Vec<_>, Vec<_>) = at
        .into_iter()
        .partition(|(slug, found)| same_repo(slug, &found.name));
    let is_here = |key: &str| here.iter().any(|(slug, _)| slug.eq_ignore_ascii_case(key));
    let mut now_known = names.clone();
    now_known.taken.retain(|key, _| !is_here(key));
    now_known.ids.extend(ids.clone());
    now_known.taken.extend(taken.clone());
    if now_known != names {
        for (key, other) in &taken {
            if !names.taken.contains_key(key) {
                said.push(format!(
                    "{key} is GitHub's repository number {other} now, not the one skein knew by \
                     that name; no credential is used for it"
                ));
            }
        }
        if let Err(why) = change(|names| {
            names.taken.retain(|key, _| !is_here(key));
            names.ids.extend(ids);
            names.taken.extend(taken);
        }) {
            said.push(format!(
                "could not record which repositories these are: {why}"
            ));
            return said;
        }
    }
    // A name that another repository skein uses is leaving is free only once that one is followed.
    while let Some(next) = moves
        .iter()
        .position(|(_, found)| in_the_way(&moves, found).is_none())
    {
        let (was, found) = moves.remove(next);
        match record_rename(&asker, &was, &found) {
            Ok(problems) => {
                said.push(format!(
                    "{was} is called {} on GitHub now, and skein follows it there",
                    found.name
                ));
                said.extend(problems);
            }
            Err(why) => said.push(format!(
                "{was} is called {} on GitHub now, and skein could not follow it there: {why}",
                found.name
            )),
        }
    }
    for (was, found) in &moves {
        let why = in_the_way(&moves, found).unwrap_or_default();
        said.push(format!(
            "{was} is called {} on GitHub now, and skein cannot follow it there: {why}",
            found.name
        ));
        // Two that took each other's names: each name is the other's now.
        if let Some((_, other)) = moves.iter().find(|(_, o)| same_repo(&o.name, was)) {
            let key = was.to_ascii_lowercase();
            if let Err(why) = change(|names| _ = names.taken.insert(key, other.id)) {
                said.push(why);
            }
        }
    }
    said
}

/// What keeps a repository from being followed to the name it has now: skein has another
/// repository under that name.
fn in_the_way(moves: &[(String, Found)], found: &Found) -> Option<String> {
    let there = |slug: &str| same_repo(slug, &found.name);
    if let Some((_, other)) = moves.iter().find(|(was, _)| there(was)) {
        if other.id != found.id {
            return Some(format!(
                "skein has another repository under that name, which is called {} now. \
                 Remove one of the two here and add it again by its address",
                other.name
            ));
        }
    }
    let names = on_record();
    let known = names.ids.get(&found.name.to_ascii_lowercase());
    if known.is_some_and(|id| *id != found.id) {
        return Some(
            "skein still has things filed under that name for another repository, which GitHub no \
             longer shows. Remove it, untick it and take back its grants, and skein follows \
             within 20 minutes"
                .into(),
        );
    }
    None
}

/// **`was` is `found.name` now**: the one function that moves what skein holds under a GitHub name.
/// The record comes first, so what a stop in the middle leaves undone is done by the next pass.
/// `Ok` with what could not be moved yet.
fn record_rename(asker: &Asker, was: &str, found: &Found) -> Result<Vec<String>, String> {
    let repos = crate::repos::load_repos()?;
    let identity = |slug: &str| {
        let row = repos
            .iter()
            .find(|r| repo_slug(r).is_some_and(|s| same_repo(&s, slug)))?;
        let identity = row.identity.clone().unwrap_or_default();
        Some((row.id.clone(), identity, row.no_identity))
    };
    if let (Some(old), Some(new)) = (identity(was), identity(&found.name)) {
        if (&old.1, old.2) != (&new.1, new.2) {
            return Err(format!(
                "it is here twice, as {} and as {}, with a different GitHub identity each. Give \
                 both the same identity, or remove one",
                old.0, new.0
            ));
        }
    }
    let key = was.to_ascii_lowercase();
    change(|names| {
        names.ids.remove(&key);
        names.taken.remove(&key);
        let now = found.name.to_ascii_lowercase();
        names.taken.remove(&now);
        names.former.remove(&now);
        names.ids.insert(now, found.id);
        for before in names.former.values_mut().filter(|f| f.id == found.id) {
            before.now = found.name.clone();
        }
        let before = Former {
            id: found.id,
            now: found.name.clone(),
            ..Former::default()
        };
        names.former.insert(key.clone(), before);
    })?;
    let mut problems = carry_and_note(was, &found.name);
    if let Err(why) = note_reuse(asker, &key, found.id) {
        problems.push(format!("could not ask GitHub where {was} leads: {why}"));
    }
    Ok(problems)
}

fn carry_and_note(was: &str, now: &str) -> Vec<String> {
    let mut problems: Vec<String> = carry(was, now)
        .into_iter()
        .map(|why| format!("{was} is called {now} now, but skein could not move {why}"))
        .collect();
    if problems.is_empty() {
        let key = was.to_ascii_lowercase();
        let done = change(|names| {
            if let Some(before) = names.former.get_mut(&key) {
                before.carried = true;
            }
        });
        problems.extend(done.err());
    }
    problems
}

/// Move what is filed under `was` to `now`, each only where it is: what could not be.
///
/// Each entry is changed where it stands and none is added, so nothing reaches more than it did.
fn carry(was: &str, now: &str) -> Vec<String> {
    let at = |slug: &str| same_repo(slug, was);
    let mut failed = Vec::new();
    let mut note = |what: &str, done: Result<(), String>| {
        if let Err(why) = done {
            failed.push(format!("{what}: {why}"));
        }
    };
    note("its address", crate::repos::follow_rename(was, now));
    let ticked =
        |c: &WriteCredential| c.repos.iter().chain(&c.reaches_more).any(|r| at(r)) || at(&c.label);
    let ids = load_identities().map(|ids| {
        ids.identities
            .iter()
            .flat_map(|i| &i.credentials)
            .any(ticked)
    });
    note(
        "the tokens ticked for it",
        match ids {
            Err(why) => Err(why),
            Ok(false) => Ok(()),
            Ok(true) => update_identities(|ids| {
                let all = ids.identities.iter_mut().flat_map(|i| &mut i.credentials);
                for c in all.filter(|c| ticked(c)) {
                    renamed_in(&mut c.repos, was, now);
                    renamed_in(&mut c.reaches_more, was, now);
                    let ticks = c.repos.clone();
                    c.reaches_more
                        .retain(|r| !ticks.iter().any(|t| same_repo(t, r)));
                    if at(&c.label) {
                        c.label = now.to_string();
                    }
                }
                Ok(())
            }),
        },
    );
    let granted = crate::state::access::read_grants(&grants_path());
    note(
        "what boxes were granted",
        match granted {
            Err(why) => Err(why),
            Ok(all) if !all.iter().any(|g| at(&g.repo)) => Ok(()),
            Ok(_) => crate::state::access::update_grants(&grants_path(), |all| {
                let (moved, kept): (Vec<Grant>, Vec<Grant>) =
                    std::mem::take(all).into_iter().partition(|g| at(&g.repo));
                *all = kept;
                for mut grant in moved {
                    grant.repo = now.to_string();
                    // Granted under both names: the later answer is the one that holds.
                    let later = all.iter().any(|g| {
                        g.box_name == grant.box_name
                            && same_repo(&g.repo, now)
                            && g.granted >= grant.granted
                    });
                    if !later {
                        *all = merged(std::mem::take(all), grant);
                    }
                }
                Ok(())
            }),
        },
    );
    let pairs = crate::util::read_json_or_why::<Vec<PairGrant>>(&pairs_path());
    note(
        "the pairs it is in",
        match pairs {
            Err(why) => Err(why),
            Ok(all) if !all.iter().flatten().any(|p| at(&p.from) || at(&p.repo)) => Ok(()),
            Ok(_) => crate::state::locks::update_json(&pairs_path(), |all: &mut Vec<PairGrant>| {
                let mut kept: Vec<PairGrant> = Vec::new();
                for mut pair in std::mem::take(all) {
                    for side in [&mut pair.from, &mut pair.repo] {
                        if at(side) {
                            *side = now.to_string();
                        }
                    }
                    if !kept.iter().any(|p| pair_covers(p, &pair.from, &pair.repo)) {
                        kept.push(pair);
                    }
                }
                *all = kept;
                Ok(())
            }),
        },
    );
    note("what the App cannot read on it", rename_app_reads(was, now));
    failed
}

/// `was` in `list` as `now`, once.
fn renamed_in(list: &mut Vec<String>, was: &str, now: &str) {
    for slug in list.iter_mut().filter(|r| same_repo(r, was)) {
        *slug = now.to_string();
    }
    let mut seen: Vec<String> = Vec::new();
    list.retain(|slug| {
        let new = !seen.iter().any(|s| same_repo(s, slug));
        seen.push(slug.clone());
        new
    });
}

/// Every box's checkout, pointed at the names its repositories have now.
fn follow_checkouts() -> Vec<String> {
    if on_record().former.is_empty() {
        return Vec::new();
    }
    match crate::place::placed_boxes(&crate::place::fleet_sandbox()) {
        Err(why) => vec![format!("skein cannot list its placement records: {why}")],
        Ok(placed) => placed.names().filter_map(follow_checkout).collect(),
    }
}

/// Point box `name`'s checkout's remotes at the names their repositories have now, and say why when
/// that could not be done. git asks for a token by the name in the address, and GitHub sends an old
/// one on only until another repository takes it.
pub fn follow_checkout(name: &crate::util::Name) -> Option<String> {
    let names = on_record();
    if names.former.is_empty() {
        return None;
    }
    let own = match box_repo_slug(name) {
        Ok(own) => own,
        Err(why) => return Some(format!("{name}'s checkout was not looked at: {why}")),
    };
    let present = |remote: &str, was: &str| {
        // The box's own remote is its own repository's, whoever has the old name now.
        let its_own = names
            .former
            .get(&was.to_ascii_lowercase())
            .filter(|f| remote == "origin" && same_repo(&f.now, &own));
        let now = its_own.map_or_else(|| names.present(was), |f| f.now.clone());
        (!same_repo(&now, was)).then_some(now)
    };
    crate::fleet::follow_renames(name, present)
        .err()
        .map(|why| format!("{name}'s checkout still has a renamed repository's old address: {why}"))
}
