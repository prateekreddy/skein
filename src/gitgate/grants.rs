//! The grants on record: reading them without writing over what could not be read, recording
//! one, revoking one, and the live grants a box holds.

use super::*;

// ───────────────────────────── the grant record ─────────────────────────────

/// Every grant on record, expired ones included — the cockpit shows those too, because "this box had
/// access until Tuesday" is the answer to a question the list exists to answer. One given to an
/// earlier box of the same name is left out ([`crate::state::access::is_for_this_box`]).
///
/// A file that will not parse reads as no grants, and that is the safe direction *for this read*:
/// [`access`] denies, the token refresher places nothing, and a box is locked out rather than let
/// in. It is said out loud once, because "no grants" and "skein cannot read your grants" look
/// identical on the screen and only one of them is fixable. The writes below refuse outright —
/// [`record`] and [`revoke`] go through [`crate::state::access::update_grants`], which will not
/// write a default over a file it could not read.
pub fn grants() -> Vec<Grant> {
    grants_on_record().unwrap_or_default()
}

/// [`grants`], keeping the difference between "none" and "skein could not read them": `None` is
/// the second, so a status is not derived as "withdrawn" from a file nobody could read.
pub fn grants_on_record() -> Option<Vec<Grant>> {
    match crate::state::access::read_grants(&grants_path()) {
        Ok(mut found) => {
            found
                .retain(|g| crate::state::access::is_for_this_box(&crate::config::skein_home(), g));
            Some(found)
        }
        Err(why) => {
            // Once per process, for `config::load_config`'s reason: this is on the path of the
            // token refresher and of every cockpit poll, and a line per call buries the one line
            // that matters under thousands of copies of itself.
            static TOLD: std::sync::Once = std::sync::Once::new();
            TOLD.call_once(|| {
                eprintln!(
                    "skein: cannot read your GitHub grants ({why}) — every box will be refused \
                     write access until that file parses, and skein will refuse to write over it. \
                     Fix or move the file."
                );
            });
            None
        }
    }
}

/// Add a grant, replacing any earlier one for the same box and repository.
///
/// Replacing rather than appending: re-approving after an expiry is the common case, and two records
/// for one pair would leave [`access`] answering from whichever happened to be first. **Of either
/// kind**: a grant to push takes the place of one for reading only, so withdrawing it leaves the box
/// with neither. An entry with no box is what the version before reading only leaves of one, and is
/// dropped.
pub fn merged(mut all: Vec<Grant>, next: Grant) -> Vec<Grant> {
    all.retain(|g| {
        !g.box_name.is_empty() && !(g.box_name == next.box_name && same_repo(&g.repo, &next.repo))
    });
    all.push(next);
    all.sort_by(|a, b| a.box_name.cmp(&b.box_name).then(a.repo.cmp(&b.repo)));
    all
}

/// Record the grant `req` was given: to push, or for reading only when its decision says so
/// ([`Request::given_reads_only`]).
pub(super) fn record(req: &Request, hours: Option<i64>) -> Result<(), String> {
    let now = chrono::Utc::now();
    let grant = Grant {
        box_name: req.box_name.clone(),
        repo: req.repo.clone(),
        reads_only: req.given_reads_only,
        made: crate::state::declared::made(&crate::config::skein_home(), &req.box_name),
        granted: now.to_rfc3339(),
        expires: match hours {
            // A grant with no hours is permanent, and says so by holding no date at all.
            None => String::new(),
            Some(h) => (now + chrono::Duration::hours(h)).to_rfc3339(),
        },
    };
    // Under the lock, with the existing grants read inside it: `merged` replaces the entry for one
    // (box, repo) pair and keeps the rest, so a stale read here would drop whatever grant another
    // approval had just recorded. And `update_json` refuses on a grants file it cannot read rather
    // than writing this one grant over it — approving one box is not how a fleet loses the access
    // every other box was given (SKEIN-359).
    crate::state::access::update_grants(&grants_path(), |all| {
        *all = merged(std::mem::take(all), grant);
        Ok(())
    })
}

/// Why the grants on record cannot be read, and `None` when they can, none at all included. The
/// GitHub identities page says it where they are listed, since [`grants`] reads as none.
pub fn grants_unread() -> Option<Unread> {
    let why = crate::state::access::read_grants(&grants_path()).err()?;
    Some(Unread {
        says: format!(
            "skein cannot read the access you gave to boxes ({why}). Until it can, no box can \
             reach another repo by it"
        ),
        fix:
            "make that file readable by the user skein runs as (owned by it, mode 600), or if its \
              contents are damaged, repair them or put back a copy. skein reads it again by \
              itself, with no restart. Deleting it ends all of that access, and each box would \
              have to ask again"
                .into(),
    })
}

/// **A standing grant for a pair of repositories**: every box of `from` may push to `repo`, asked
/// for once and answered once (SKEIN-1634). Not a credential and not consulted by the refresher:
/// a box of `from` is still given `repo`'s token only once it asks, and then by an ordinary
/// [`Grant`] for that box that [`answer_by_pairs`] records. So a box that never needed the other
/// repository never holds a way to push to it, and what a box can push to is still read from one
/// list.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairGrant {
    /// The repository whose boxes may push, `owner/name`.
    #[serde(default)]
    pub from: String,
    /// The repository they may push to, `owner/name`.
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub granted: String,
}

/// Whether `pair` lets a box of `from` push to `repo`.
pub fn pair_covers(pair: &PairGrant, from: &str, repo: &str) -> bool {
    same_repo(&pair.from, from) && same_repo(&pair.repo, repo)
}

/// Every pair on record. A file that will not parse reads as none, which answers nothing on its
/// own and leaves every request in front of its owner: [`grants`]' direction, and its reason.
pub fn pair_grants() -> Vec<PairGrant> {
    crate::util::read_json_or_why::<Vec<PairGrant>>(&pairs_path())
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// Why the pairs on record cannot be read, and `None` when they can, none at all included. The
/// GitHub identities page says it where the pairs are listed, since [`pair_grants`] reads as none.
pub fn pair_grants_unread() -> Option<Unread> {
    let why = crate::util::read_json_or_why::<Vec<PairGrant>>(&pairs_path()).err()?;
    Some(Unread {
        says: format!(
            "skein cannot read the standing access you gave to pairs of repos ({why}). Until it \
             can, a box that asks under one waits for your answer in the Inbox. Boxes already let \
             in keep their access"
        ),
        fix:
            "make that file readable by the user skein runs as (owned by it, mode 600), or if its \
              contents are damaged, repair them or put back a copy. skein reads it again by \
              itself, with no restart. Deleting it ends every one of them, and each would have to \
              be given again"
                .into(),
    })
}

/// Record that every box of `from` may push to `repo`, replacing an earlier record of the same
/// pair. Refuses a file it cannot read rather than writing over it, as [`record`] does.
pub(super) fn record_pair(from: &str, repo: &str) -> Result<(), String> {
    let pair = PairGrant {
        from: from.into(),
        repo: repo.into(),
        granted: chrono::Utc::now().to_rfc3339(),
    };
    crate::state::locks::update_json(&pairs_path(), |all: &mut Vec<PairGrant>| {
        all.retain(|p| !pair_covers(p, from, repo));
        all.push(pair);
        all.sort_by(|a, b| a.from.cmp(&b.from).then(a.repo.cmp(&b.repo)));
        Ok(())
    })
}

/// **Withdraw a standing grant for a pair of repositories, and nothing else** (SKEIN-1702): from now
/// on a box of `from` that asks to push to `repo` is put to the owner again. The grants it already
/// recorded, one per box that asked, are left as they are: each is ended on its own, by [`revoke`].
///
/// Refuses when no such pair is on record, so a withdrawal that changed nothing says so rather
/// than reading as done, and on a file it cannot read, as [`record_pair`] does.
pub fn withdraw_pair(from: &str, repo: &str) -> Result<(), String> {
    let (from, repo) = (&*present_name(from), &*present_name(repo));
    crate::state::locks::update_json(&pairs_path(), |all: &mut Vec<PairGrant>| {
        let before = all.len();
        all.retain(|p| !pair_covers(p, from, repo));
        if all.len() == before {
            return Err(format!(
                "no standing grant lets the boxes of {from} push to {repo}; it may have been \
                 withdrawn already"
            ));
        }
        Ok(())
    })
}

/// Withdraw a grant early. The token file is removed by the next refresh, and until then the grant
/// is already gone from [`access`] — so a revoke is effective the moment it is recorded.
///
/// Refuses on a grants file it cannot read, like [`record`]. A revoke is *already* the fail-closed
/// direction, so answering Ok on a file that was never read would be the one shape that is worse
/// than either: every other grant destroyed, and a person told the withdrawal they asked for is the
/// only thing that happened.
///
/// **The box is told** (SKEIN-1142): each request of its own that was granted for this repository
/// gets `write request <id>, revoked` in its read-only inbox, in the owner's words — but only when a
/// grant was actually taken away, so revoking what was never granted says nothing.
///
/// **And the pair goes with it** (SKEIN-1634): a [`PairGrant`] from this box's repository to `repo`
/// would grant the box's next ask again at once, so taking back the box's access ends the standing
/// grant for its repository too. Other boxes of that repository keep the access they were given
/// until it is taken back from each.
pub fn revoke(box_name: &str, repo: &str) -> Result<(), String> {
    revoke_as(box_name, repo, None)
}

/// [`revoke`], saying who ended the grant: `by` is the id of the box's own withdrawal when the box
/// gave the grant back (`decide::judge`), and `None` when the owner took it. Each answer then reads
/// `revoked` with `by` set to that withdrawal, as a `withdrawn` answer names it, so the box's hooks
/// can tell its own give-back, which tells the agent only what it did, from the owner's revoke,
/// which it cannot know until told (one-outbox.md §2.7).
pub(crate) fn revoke_as(box_name: &str, repo: &str, by: Option<&str>) -> Result<(), String> {
    // A page or a withdrawal from before a rename names it as it was.
    let repo = &present_name(repo);
    // Pairs that cannot be read, or whose half that is the box's own repo cannot be told, may hold
    // this one, which would grant the box again once they can. The box's own grant is still ended
    // below, and the caller told the rest.
    let pairs = crate::util::read_json_or_why::<Vec<PairGrant>>(&pairs_path());
    let (from, pairs_unread) = match box_repo_slug(box_name) {
        Err(why) => (String::new(), Some(why)),
        Ok(from) if from.is_empty() => (from, None),
        Ok(from) => {
            let unread = pairs.as_ref().err();
            let why = unread
                .map(|why| format!("skein cannot read the grants for pairs of repos ({why})"));
            (from, why)
        }
    };
    let pairs = pairs.ok().flatten().unwrap_or_default();
    if !from.is_empty() && pairs.iter().any(|p| pair_covers(p, &from, repo)) {
        crate::state::locks::update_json(&pairs_path(), |all: &mut Vec<PairGrant>| {
            all.retain(|p| !pair_covers(p, &from, repo));
            Ok(())
        })?;
    }
    let removed = crate::state::access::update_grants(&grants_path(), |all| {
        let before = all.len();
        all.retain(|g| !(g.box_name == box_name && same_repo(&g.repo, repo)));
        Ok(all.len() != before)
    })?;
    if removed {
        for id in super::decide::granted_request_ids(box_name, repo) {
            // The record and its answer under the box's inbox lock (`mailbox::with_inbox_lock`).
            let _ = crate::mailbox::with_inbox_lock(box_name, || {
                let when = super::decide::record_revoked(box_name, &id, by).unwrap_or_else(|e| {
                    eprintln!("skein: write request {id} was not recorded as revoked: {e}");
                    String::new()
                });
                // Told from the record, as `decide::recorded_answers` tells it again.
                let answer = match super::decide::decision(box_name, &id) {
                    Some(r) => super::decide::told(&r, "revoked", by.map(str::to_string)),
                    None => crate::mailbox::Answers {
                        by: by.map(str::to_string),
                        ..crate::mailbox::answers_to(super::decide::KIND, &id, "revoked")
                    },
                };
                if let Err(e) = crate::mailbox::write_answer(
                    box_name,
                    &super::decide::QUEUE,
                    &answer,
                    &crate::mailbox::stamp_of(&when),
                ) {
                    eprintln!(
                    "skein: the answer to write request {id} did not reach {box_name}'s inbox: {e}"
                );
                }
                Ok(())
            })
            .map_err(|e| eprintln!("skein: write request {id} was not recorded as revoked: {e}"));
        }
    }
    match pairs_unread {
        None => Ok(()),
        Some(why) => Err(format!(
            "{box_name}'s access to {repo} is ended, but {why}, so if a grant for a pair of repos \
             covers it, {box_name} is granted it again when it next asks. Mend that file, then \
             revoke this again"
        )),
    }
}

/// The live grants for one box, which is what the token refresher acts on.
pub fn live_grants_for(box_name: &str, now: chrono::DateTime<chrono::Utc>) -> Vec<Grant> {
    grants()
        .into_iter()
        .filter(|g| g.box_name == box_name && g.is_live(now))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    /// **Approving one box's access is not how a fleet loses every grant it has given.**
    ///
    /// The same shape one file over (SKEIN-359): `record` replaces the entry for one (box, repo)
    /// pair and writes the whole list back, so a grants file read as empty turned an approval into
    /// a mass revocation — and answered Ok, so the cockpit showed the approval as recorded. A
    /// revoke is the same write and the same loss, which is why both are asserted here: a revoke
    /// already fails closed, and answering Ok for one that destroyed the rest is the shape nobody
    /// would go looking for.
    #[test]
    fn a_grant_list_skein_cannot_read_is_never_written_over_by_an_approval() {
        let (_lock, _home, _env) = fresh_home();
        let asked = |box_name: &str, repo: &str| Request {
            id: "20260826-101010-1".into(),
            box_name: box_name.into(),
            repo: repo.into(),
            reason: "to push".into(),
            asked: chrono::Utc::now().to_rfc3339(),
            state: "pending".into(),
            decided: String::new(),
            blocked: String::new(),
            access: None,
            refusal: None,
            revoked: String::new(),
            revoked_by: String::new(),
            ..Default::default()
        };
        record(&asked("web-main", "acme/web"), Some(4)).unwrap();
        record(&asked("api-main", "acme/api"), None).unwrap();
        assert_eq!(grants().len(), 2);

        let path = grants_path();
        std::fs::write(&path, b"").unwrap();
        assert!(
            grants().is_empty(),
            "an unreadable grants file must read as no access, never as access"
        );

        let why = record(&asked("web-main", "acme/third"), Some(4))
            .expect_err("an approval over an unreadable grants file reported success");
        assert!(
            why.contains("cannot read") && why.contains("grants"),
            "the refusal has to name the file and say it could not be read: {why}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"",
            "the unreadable grants file was replaced by an approval"
        );

        assert!(
            revoke("web-main", "acme/web").is_err(),
            "withdrawing one grant is not how the others are withdrawn"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"",
            "the unreadable grants file was replaced by a revoke"
        );
    }

    /// **A revoke says when it cannot tell whether a standing grant would undo it**: the box's own
    /// grant ends, and pairs nobody could read are neither taken for none nor written over.
    ///
    /// What fails it: `revoke_as` reading the pairs through `pair_grants` (it answers `Ok`).
    #[test]
    fn a_revoke_says_when_the_pairs_cannot_be_read() {
        let (_lock, _home, _env) = fresh_home();
        web_main_has_an_identity();
        let req = Request {
            id: "w-0000ccc1".into(),
            box_name: "web-main".into(),
            repo: "acme/api".into(),
            ..Default::default()
        };
        record(&req, None).unwrap();
        std::fs::write(pairs_path(), b"[{").unwrap();
        let why = revoke("web-main", "acme/api").expect_err("the pairs were taken for none");
        assert!(why.contains("access to acme/api is ended"), "{why}");
        assert_eq!(grants(), Vec::new());
        assert_eq!(std::fs::read(pairs_path()).unwrap(), b"[{");
    }
}
