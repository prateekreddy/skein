//! Where requests and decisions live on disk, listing what is pending, and answering one —
//! once, where the box cannot take the answer back.

use super::*;

// ───────────────────────────── where things live ─────────────────────────────

/// The request queue, **inside the sandbox**: boxes must be able to write it, so it cannot be on the
/// host. Same reasoning as [`crate::substrate::substrate_dir`], and beside it for the same reason.
pub fn gitgate_dir() -> String {
    format!("{}/.skein/gitgate", crate::fleet::fleet_root())
}

/// The grant record, on the **host**, beside `repos.json`.
///
/// Not in the fleet root with the queue: the fleet root dies with the sandbox, and a grant that
/// vanished on rebuild would have every box asking again for access its owner already approved.
/// The queue is in the sandbox because boxes write it; the record is not, because only the host does.
pub(super) fn grants_path() -> std::path::PathBuf {
    crate::state::access::grants_path(&crate::config::skein_home())
}

/// The standing grants for a pair of repositories ([`PairGrant`]), on the host beside
/// [`grants_path`] and for its reasons.
pub(super) fn pairs_path() -> std::path::PathBuf {
    crate::state::access::pair_grants_path(&crate::config::skein_home())
}

/// Where the fleet owner's answer to one request is kept: on the **host**, one file per request,
/// under the box that asked (SKEIN-940).
///
/// The queue says what was ASKED and this says what was DECIDED, and the two are kept apart because
/// only one of them is a box's to write. The envelope is the box's own file, so anything it says
/// about its state is that box's word like every other field in it. Were a decision read from
/// there, a box that wrote `"state": "granted"` into its own ask would be shown as answered, with
/// nothing to press, and its owner never asked. [`grants_path`] could not stand in for this: it is
/// keyed by box and repository rather than by request, and it holds approvals only.
///
/// Beside [`grants_path`] and for its reason: `$SKEIN_HOME` is the volume on an in-fleet fleet, and
/// the launcher covers the volume in every box except for that box's own state, bound read-only. The
/// bwrap test `a_box_cannot_answer_its_own_git_write_request` runs a box that tries to write here.
///
/// **Under the box, because an id is not an identity** — the reason
/// [`crate::substrate`]'s decisions are filed the same way (ISO-7). A box can read every other box's
/// queue and file the id it saw a neighbour use; keyed by id alone, the neighbour's answer would be
/// painted onto the copy.
pub fn decision_path(box_name: &str, id: &str) -> Option<std::path::PathBuf> {
    (crate::util::valid_name(box_name) && id_is_nameable(id)).then(|| {
        crate::state::home::gitgate_box(&crate::config::skein_home(), box_name)
            .join(format!("{id}.json"))
    })
}

/// The ids of every request of this box's that the owner granted for `repo` and that does not read
/// `revoked`, from the host's own decision records ([`decision_path`]), never from the box's queue.
///
/// What [`revoke`] answers. A grant is kept per box and repository, not per request, so the grant
/// it takes away is the one every granted request for that pair is reading as `granted`; each gets
/// its `revoked`. Oldest first, by the id, which starts with when it was asked.
pub(super) fn granted_request_ids(box_name: &str, repo: &str) -> Vec<String> {
    if !crate::util::valid_name(box_name) {
        return Vec::new();
    }
    let dir = crate::state::home::gitgate_box(&crate::config::skein_home(), box_name);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            crate::util::read_json_or_why::<Decision>(&e.path())
                .ok()
                .flatten()
        })
        .map(|Decision(d)| d)
        .filter(|d| d.state == "granted" && d.revoked.is_empty())
        .filter(|d| same_repo(&present_name(&d.repo), repo))
        .filter(|d| decision_path(box_name, &d.id).is_some())
        .map(|d| d.id)
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The request that box `box_name`'s grant for `repo` stands by. A grant from before that was kept on
/// it is the latest granted request's, since each replaces the one before.
fn standing_by(box_name: &str, repo: &str) -> Option<String> {
    let repo = &present_name(repo);
    let grant = grants()
        .into_iter()
        .find(|g| g.box_name == box_name && same_repo(&g.repo, repo))?;
    if !grant.request.is_empty() {
        return Some(grant.request);
    }
    granted_request_ids(box_name, repo)
        .iter()
        .filter_map(|id| decision(box_name, id))
        .max_by(|a, b| a.decided.cmp(&b.decided).then(a.id.cmp(&b.id)))
        .map(|d| d.id)
}

/// The grant to push that serves box `box_name` for `repo` now, a repository that is not its own.
fn push_grant(box_name: &str, repo: &str) -> Option<Grant> {
    let repo = &present_name(repo);
    let now = chrono::Utc::now();
    grants()
        .into_iter()
        .find(|g| {
            g.box_name == box_name && same_repo(&g.repo, repo) && !g.reads_only && g.is_live(now)
        })
        .filter(|_| grant_refusal(box_name, repo).is_none())
}

/// Where a box finds the token for a repository it may write.
///
/// Inside the box's own host-mounted state directory, which is the whole reason this design needs no
/// box→host channel. One file per repository rather than one per box: a box with a grant holds two
/// tokens with different scopes, and a single file could only ever hold the narrower one.
pub fn token_file(box_name: &crate::util::Name, slug: &str) -> String {
    crate::state::access::token_path(&box_tokens_dir(box_name), slug)
        .to_string_lossy()
        .into_owned()
}

/// A box's token directory, which [`crate::state::access`] is handed rather than working out.
pub(super) fn box_tokens_dir(box_name: &crate::util::Name) -> std::path::PathBuf {
    crate::state::boxes::git_tokens(&crate::config::skein_home(), box_name.as_str())
}

/// Where the host says why a box holds no token for a repository it was granted: `why/<slug>` in
/// the same directory as [`token_file`], spelled the same way, one line of plain words.
///
/// The box reads it and never writes it: it is in the box's own state, which the box sees
/// read-only. `git-credential-skein.sh` prints it when git asks for that repository, so an agent
/// told "granted" is not then told to ask for access it already has. [`refresh_tokens`] writes it
/// when a mint for a granted repository fails and removes it when one succeeds or the grant goes.
pub fn token_reason_file(box_name: &crate::util::Name, slug: &str) -> String {
    crate::state::access::reason_path(&box_tokens_dir(box_name), slug)
        .to_string_lossy()
        .into_owned()
}

/// [`token_file`] for a repository the box may read and not push to
/// ([`crate::state::access::read_token_path`]).
pub fn read_token_file(box_name: &crate::util::Name, slug: &str) -> std::path::PathBuf {
    crate::state::access::read_token_path(&box_tokens_dir(box_name), slug)
}

// ───────────────────────────── the outbox ─────────────────────────────

/// The kind of the envelope a write request is filed as (`crate::outbox`).
pub const KIND: &str = "write";

/// A write request, filed in the box's outbox (`crate::gitgate`, SKEIN-1517 slice 8): `granted`
/// and later `revoked`, or `denied`; `withdrawn` or `superseded` when the box ended it while it
/// waited. A granted one the box withdraws is `revoked`, with `by` naming the withdrawal: it
/// gave the grant back.
pub static QUEUE: crate::mailbox::Queue = crate::mailbox::Queue {
    name: KIND,
    states: &[
        "received",
        "granted",
        "denied",
        "revoked",
        "withdrawn",
        "superseded",
        "refused",
    ],
    sentence,
};

fn sentence(a: &crate::mailbox::Answers) -> String {
    use crate::mailbox::{plain_sentence, reason};
    let id = &a.request;
    match a.state.as_str() {
        "received" => {
            format!(
                "write request {id}, received: it waits for the owner in the Inbox; this box \
                 can do no more with that repository until it is granted"
            )
        }
        "withdrawn" => {
            format!(
                "write request {id}, withdrawn: you took it back before the owner answered, so \
                 the owner is not asked"
            )
        }
        "superseded" => {
            format!(
                "write request {id}, superseded by {}: the owner is asked that one instead",
                a.by.as_deref().unwrap_or("a newer request")
            )
        }
        "refused" => {
            format!("write request {id}, refused: {}", reason(a))
        }
        // Withdrawn after a later request's grant had taken its grant's place.
        "revoked" if a.by.is_some() && a.why.is_some() => {
            format!(
                "write request {id}, revoked by {}: {}",
                a.by.as_deref().unwrap_or_default(),
                reason(a)
            )
        }
        // The box's own withdrawal gave the grant back (`gitgate::revoke_as`).
        "revoked" if a.by.is_some() => {
            format!(
                "write request {id}, revoked by {}: your withdrawal gave its grant back",
                a.by.as_deref().unwrap_or_default()
            )
        }
        // `granted`, `denied` and the owner's `revoked` in the words every request is answered
        // in.
        _ => plain_sentence(a),
    }
}

/// What a `write` envelope's body holds: the repository, `owner/name`, and the box's reason. The
/// repository is under `repo` when the box asks to push to it, and under `reads` when it asks to
/// read it only, so the version before reading only, put back, refuses that ask for naming no
/// repository and never shows it as one to push.
#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    repo: String,
    #[serde(default)]
    reads: String,
    #[serde(default)]
    reason: String,
}

/// The request a box's `write` envelope makes, or why skein will not take it: every check
/// [`Request::problem`] makes, at the copy, so a request nobody could grant is refused to the box
/// with the reason rather than drawn as a card. Its box is the outbox it came from; an envelope
/// has no field that could say otherwise.
pub fn request_of(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<Request, crate::outbox::Refusal> {
    let refused = |why: String| crate::outbox::Refusal {
        queue: KIND.into(),
        why,
    };
    if env.kind != KIND {
        return Err(refused(format!("a {} is not a write request", env.kind)));
    }
    let body: Body = serde_json::from_value(env.body.clone())
        .map_err(|e| refused(format!("its body is not a write request ({e})")))?;
    let reads_only = !body.reads.is_empty();
    if reads_only && !body.repo.is_empty() {
        return Err(refused(
            "it names a repository to push to and one to read; ask for each on its own".into(),
        ));
    }
    let r = Request {
        id: env.id.clone(),
        box_name: box_name.to_string(),
        repo: match reads_only {
            true => body.reads,
            false => body.repo,
        },
        reads_only,
        reason: body.reason,
        asked: env.at.clone(),
        state: "pending".into(),
        session: env.session.clone().unwrap_or_default(),
        ..Default::default()
    };
    match r.problem() {
        Some(why) => Err(refused(why)),
        // Asked by a name the repository had before, it is for that repository still.
        None => Ok(Request {
            repo: present_name(&r.repo),
            ..r
        }),
    }
}

/// Every write request skein copied from this box and took, as its copy says it.
fn copied_requests(box_name: &str) -> Vec<Request> {
    crate::outbox::copied(box_name)
        .into_iter()
        .filter_map(|c| request_of(box_name, &c.envelope).ok())
        .collect()
}

/// **The judge of a write envelope, or of a withdrawal of one** (SKEIN-1517, slice 8), under the
/// box's copy lock.
///
/// A request is taken when it reads as one ([`request_of`]). One from a box whose repository the
/// owner set to no identity, or whose repository lives only on this machine and has none, is
/// refused with where that is changed: the owner could only deny it (SKEIN-2031). One that names a request in
/// `supersedes` ends it while it still waits; once that one is answered, the new one is a request
/// of its own. A `supersedes` that names no write request skein holds from this box is refused.
///
/// A withdrawal ends the request while it still waits, which is SKEIN-1489: a write filed by
/// mistake leaves the owner's Inbox without costing them a card. Once the owner granted it, the
/// withdrawal **gives the grant back** (§4 of `docs/designs/one-outbox.md`, the owner's answer 2): it ends the grant
/// for that box and repository as the owner's Revoke does ([`super::revoke`]), and the request
/// reads `revoked`. One whose grant a later request's has replaced is ended alone, and the box keeps
/// what the later one gave it. A denied request, or a grant already ended, has nothing to give back, and the
/// withdrawal is refused saying so.
pub fn judge(
    box_name: &str,
    env: &crate::outbox::Envelope,
) -> Result<crate::outbox::Take, crate::outbox::Refusal> {
    use crate::outbox::{Refusal, Take};
    if env.kind == crate::outbox::WITHDRAW {
        let target = env.withdraws.as_deref().unwrap_or_default();
        let refused = |why: String| {
            Err(Refusal {
                queue: crate::outbox::WITHDRAW.into(),
                why,
            })
        };
        match decision_or_why(box_name, target) {
            Err(why) => {
                return refused(format!(
                    "skein cannot read the owner's answer to write request {target} ({why}), so \
                     it cannot tell whether there is anything to take back"
                ))
            }
            Ok(Some(d)) if d.state == "granted" && d.revoked.is_empty() => {
                if let Some(later) = standing_by(box_name, &d.repo).filter(|id| id != target) {
                    tell_revoked(box_name, target, Some(&env.id), &later);
                    return Ok(Take::New);
                }
                if let Err(why) = super::grants::revoke_as(box_name, &d.repo, Some(&env.id)) {
                    return refused(format!(
                        "skein could not give back the grant write request {target} was given \
                         ({why})"
                    ));
                }
                return match decision(box_name, target) {
                    Some(d) if !d.revoked.is_empty() => Ok(Take::New),
                    _ => refused(format!(
                        "write request {target} was granted, but that grant had already ended, so \
                         there was nothing to give back"
                    )),
                };
            }
            Ok(Some(d)) if d.state == "granted" => {
                return refused(format!(
                    "write request {target}'s grant was already taken back at {}",
                    crate::mailbox::stamp_of(&d.revoked)
                ))
            }
            Ok(Some(d)) => {
                return refused(format!(
                    "write request {target} was already {} at {}, before skein read your \
                     withdrawal, so there is nothing to take back",
                    d.state,
                    crate::mailbox::stamp_of(&d.decided)
                ))
            }
            Ok(None) => {}
        }
        return match crate::outbox::ended(box_name, target) {
            Some(e) if e.by == env.id => Ok(Take::EndsWhatItNames),
            Some(e) if e.state == "superseded" => refused(format!(
                "write request {target} was already replaced by {}; withdraw that one instead",
                e.by
            )),
            Some(e) => refused(format!(
                "write request {target} was already withdrawn by {} at {}",
                e.by,
                crate::mailbox::stamp_of(&e.at)
            )),
            None => Ok(Take::EndsWhatItNames),
        };
    }
    request_of(box_name, env)?;
    if let Some(why) = no_identity_refusal(box_name) {
        return Err(Refusal {
            queue: KIND.into(),
            why,
        });
    }
    let Some(old) = &env.supersedes else {
        return Ok(Take::New);
    };
    if crate::outbox::kind_of(box_name, old).as_deref() != Some(KIND) {
        return Err(Refusal {
            queue: KIND.into(),
            why: format!("it supersedes {old}, which is not a write request skein has from you"),
        });
    }
    let waits = decision(box_name, old).is_none()
        && crate::outbox::ended(box_name, old).is_none_or(|e| e.by == env.id);
    Ok(if waits {
        Take::EndsWhatItNames
    } else {
        Take::New
    })
}

/// When a write envelope's request has its final answer: when the owner denied it, when its grant
/// was taken back, when skein closed it ([`close_unanswerable`]), or when the box withdrew or
/// replaced it. `None` while it waits, and while its grant stands.
pub fn settled(box_name: &str, env: &crate::outbox::Envelope) -> Option<String> {
    (env.kind == KIND).then_some(())?;
    match decision(box_name, &env.id) {
        Some(d) if matches!(d.state.as_str(), "denied" | "refused") => Some(d.decided),
        Some(d) if !d.revoked.is_empty() => Some(d.revoked),
        Some(_) => None,
        None => crate::outbox::ended(box_name, &env.id).map(|e| e.at),
    }
}

/// Copy what is new in every outbox, write requests and their withdrawals alone. Every other envelope is left for the pass
/// that judges every kind (`inbox::copy_box`); this one is for the readers that want a request
/// filed since skein's last pass now: the cockpit's list and the owner's press.
pub fn copy_every_box() {
    for name in crate::outbox::filing_boxes() {
        if let Err(e) = copy_box(&name) {
            eprintln!("skein: {name}'s write requests were not read: {e}");
        }
    }
}

fn copy_box(name: &crate::util::Name) -> Result<usize, String> {
    let n = name.as_str();
    crate::outbox::copy_kind(name, KIND, |env| judge(n, env)).map(|p| p.copied)
}

// ───────────────────────────── the queue ─────────────────────────────

/// The requests the boxes have filed, each from skein's own copy of its envelope and stamped with
/// the box whose outbox it came from, oldest first. Never the box's file, so a box that rewrites
/// its request after skein read it changes nothing, and a field it adds, `state` among them, is
/// read by nobody.
///
/// **This is the only thing that decides who a request is from, and on this queue that decides
/// which box a token lands in.** The outbox a copy came from is the one directory the launcher
/// binds writable into that box alone (§2.3 of `docs/designs/one-outbox.md`).
fn queued() -> Vec<Request> {
    let mut out: Vec<Request> = crate::outbox::copied_boxes()
        .iter()
        .flat_map(|name| copied_requests(name.as_str()))
        .collect();
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)));
    out
}

/// Every access request the fleet knows about, oldest first. The outboxes are copied first, so a
/// request filed since skein's last pass is listed now.
pub fn list(sandbox: &str) -> Result<Vec<Request>, String> {
    crate::place::standing_in(sandbox)?;
    copy_every_box();
    let now = chrono::Utc::now();
    let on_record = grants_on_record();
    Ok(decided_over(queued())
        .into_iter()
        .map(|r| with_blocker(r, on_record.as_deref(), now))
        .collect())
}

/// Say on the row why it cannot be granted yet, or what its grant is now — the host's words every
/// time, whatever the box wrote in that field.
///
/// A pending request carries [`token_blocker`]'s answer, so the Grant control can say why pressing
/// it would fail before anyone presses it, and [`read_refusal`]'s, which says the same of granting
/// it for reading only. A granted one carries [`shown_access`]: its `state` says
/// `granted` for ever, and this says whether that is still true. `on_record` is `None` when the
/// grants file could not be read.
fn with_blocker(
    mut r: Request,
    on_record: Option<&[Grant]>,
    now: chrono::DateTime<chrono::Utc>,
) -> Request {
    let pending = r.state == "pending";
    r.blocked = pending
        .then(|| grant_refusal(&r.box_name, &r.repo))
        .flatten()
        .unwrap_or_default();
    r.refusal = pending
        .then(|| grant_refusal_parts(&r.box_name, &r.repo))
        .flatten();
    // Asked to read what it may push to by now, it is granted, whatever is answered but no.
    let pushes = r.reads_only && pending && push_grant(&r.box_name, &r.repo).is_some();
    r.read_blocked = (pending && !pushes)
        .then(|| read_refusal(&r.box_name, &r.repo))
        .flatten()
        .unwrap_or_default();
    r.access = (r.state == "granted").then(|| shown_access(&r.box_name, &r.repo, on_record, now));
    r
}

/// The host's answer wins over the box's copy of it, request by request (SKEIN-940), and a
/// request the box withdrew or replaced while it waited reads `withdrawn` or `superseded`.
///
/// Separate and pure because it is the rule, not a detail of reading — the same rule as
/// [`crate::substrate`]'s function of the same name. What the host decided replaces the three fields
/// a decision owns: the state, when, and **the repository that was decided on**, so a box that
/// edits its ask after the answer cannot make the row describe a different grant. What survives from
/// the box is the ask itself — its reason and when it asked — because that is the part only the box
/// can know, and the server does not keep it when a person decides.
fn decided_over(asked: Vec<Request>) -> Vec<Request> {
    asked
        .into_iter()
        .map(|mut asked| match decision(&asked.box_name, &asked.id) {
            Some(host) => {
                asked.state = host.state;
                asked.decided = host.decided;
                asked.repo = present_name(&host.repo);
                asked.revoked = host.revoked;
                asked.given_reads_only = host.given_reads_only;
                asked
            }
            None => {
                let ended = crate::outbox::ended(&asked.box_name, &asked.id);
                let mut r = undecided(asked);
                // A request the box withdrew or replaced while it waited reads so, with when.
                if let Some(e) = ended {
                    r.state = e.state;
                    r.decided = e.at;
                }
                r
            }
        })
        .collect()
}

/// A request the host has not answered, as it is allowed to describe itself.
///
/// `pending` rather than dropping the row: an ask that vanishes looks, to the box that filed it,
/// exactly like one nobody got to, and there is a person who can answer this one. Whatever `state`
/// and `decided` the file carried are the box's own bytes, and are thrown away here.
fn undecided(mut asked: Request) -> Request {
    asked.state = "pending".into();
    asked.decided = String::new();
    asked.revoked = String::new();
    asked.given_reads_only = false;
    asked
}

/// The answer skein recorded for this request — with **"nobody has answered this" kept apart from
/// "skein cannot tell"**, the distinction [`decide`]'s guard turns on and the one
/// [`crate::substrate`]'s function of the same name keeps (SKEIN-418). `Ok(None)` is a request
/// nobody has answered, `Ok(Some(_))` is the answer, and `Err` is a record that is *there* and will
/// not read.
fn decision_or_why(box_name: &str, id: &str) -> Result<Option<Request>, String> {
    let path = decision_path(box_name, id).ok_or_else(|| format!("unusable request id {id:?}"))?;
    Ok(crate::util::read_json_or_why::<Decision>(&path)?.map(|Decision(r)| r))
}

/// The answer skein recorded for this request, if there is one — **for the reader**, [`decided_over`].
/// An unreadable file reads as none, which puts the row back in front of its owner with a button on
/// it: the direction a person can see and fix, rather than a request silently counted as answered.
/// Pressing that button is [`decide`], which asks [`decision_or_why`] and refuses, so the unreadable
/// file costs a confusing row and never a second answer (SKEIN-1034).
pub(crate) fn decision(box_name: &str, id: &str) -> Option<Request> {
    decision_or_why(box_name, id).ok().flatten()
}

/// Record that request `id`'s grant is about to be taken back ([`Request::ending`]), by withdrawal
/// `by` or by the owner. The grant is taken back whether or not this could be recorded.
pub(super) fn note_ending(box_name: &str, id: &str, by: Option<&str>) {
    let noted = crate::mailbox::with_inbox_lock(box_name, || {
        let path = decision_path(box_name, id).ok_or("unusable request id")?;
        let Some(mut r) = decision_or_why(box_name, id)?.filter(|r| r.revoked.is_empty()) else {
            return Ok(());
        };
        r.ending = chrono::Utc::now().to_rfc3339();
        r.revoked_by = by.unwrap_or_default().to_string();
        write_decision(&path, &r)
    });
    if let Err(e) = noted {
        eprintln!("skein: write request {id} was not recorded as being revoked: {e}");
    }
}

/// Whether request `id` has a revoke that was begun and not recorded as done.
pub(super) fn is_ending(box_name: &str, id: &str) -> bool {
    decision(box_name, id).is_some_and(|r| r.revoked.is_empty() && !r.ending.is_empty())
}

/// **Finish every revoke skein stopped in the middle of**: a request whose record says its grant is
/// ending, and whose grant is gone, reads `revoked`, from when that began, and its box is told as it
/// would have been. One whose grant is still on record is left as it is: nothing was taken back.
/// One line for each finished, for the log.
pub fn finish_revokes() -> Vec<String> {
    let mut said = Vec::new();
    for name in crate::outbox::copied_boxes() {
        // Under the lock an answer is given in, so none is between its grant and its record.
        let done = crate::outbox::with_requests_lock(&name, || {
            let ending: Vec<Request> = crate::mailbox::records::<Decision>("gitgate", &name)
                .into_iter()
                .map(|Decision(r)| r)
                .filter(|r| r.state == "granted" && is_ending(&name, &r.id))
                .collect();
            if ending.is_empty() {
                return Ok(Vec::new());
            }
            let all = crate::state::access::read_grants(&grants_path())?;
            let stands = |r: &Request| {
                let repo = present_name(&r.repo);
                all.iter().any(|g| {
                    g.box_name == name.as_str()
                        && (g.request == r.id || same_repo(&present_name(&g.repo), &repo))
                })
            };
            let mut lines = Vec::new();
            for r in ending.iter().filter(|r| !stands(r)) {
                let by = Some(r.revoked_by.as_str()).filter(|by| !by.is_empty());
                tell_revoked(&name, &r.id, by, "");
                if !is_ending(&name, &r.id) {
                    lines.push(format!(
                        "{name}'s access to {} is ended: its revoke was cut short before write \
                         request {} said so",
                        r.repo, r.id
                    ));
                }
            }
            Ok(lines)
        });
        match done {
            Ok(lines) => said.extend(lines),
            Err(e) => said.push(format!("{name}'s revokes were not looked at: {e}")),
        }
    }
    said
}

/// Record on this request's decision that its grant was taken back, now, or when that began
/// ([`note_ending`]), unless it already says
/// so (SKEIN-1517). The decision itself is left as it was. [`super::grants::revoke`] calls this
/// before it tells the box, so the record says `revoked` before the inbox does.
///
/// Returns when the record says it was revoked, which the answer is stamped with. `by` is the
/// box's withdrawal that gave the grant back, or `None`
/// for the owner's revoke ([`super::grants::revoke_as`]). The caller holds the box's inbox lock.
///
/// `kept_by` is the later request whose grant the box keeps ([`Request::kept_by`]), or empty.
fn record_revoked(
    box_name: &str,
    id: &str,
    by: Option<&str>,
    kept_by: &str,
) -> Result<String, String> {
    let path = decision_path(box_name, id).ok_or_else(|| format!("unusable request id {id:?}"))?;
    let Some(mut done) = decision_or_why(box_name, id)? else {
        return Err(format!("no decision is recorded for {id}"));
    };
    if !done.revoked.is_empty() {
        return Ok(done.revoked);
    }
    if done.state != "granted" {
        return Err(format!("write request {id} is {}, not granted", done.state));
    }
    done.revoked = match std::mem::take(&mut done.ending) {
        began if began.is_empty() => chrono::Utc::now().to_rfc3339(),
        began => began,
    };
    done.revoked_by = by.unwrap_or_default().to_string();
    done.kept_by = kept_by.to_string();
    write_decision(&path, &done)?;
    Ok(done.revoked)
}

/// [`record_revoked`], and the box told, together under its inbox lock (`mailbox::with_inbox_lock`).
/// What went wrong is said in the log: the grant itself is dealt with by now.
pub(super) fn tell_revoked(box_name: &str, id: &str, by: Option<&str>, kept_by: &str) {
    let _ = crate::mailbox::with_inbox_lock(box_name, || {
        let when = record_revoked(box_name, id, by, kept_by).unwrap_or_else(|e| {
            eprintln!("skein: write request {id} was not recorded as revoked: {e}");
            String::new()
        });
        // Told from the record, as [`recorded_answers`] tells it again.
        let answer = match decision(box_name, id) {
            Some(r) => told(&r, "revoked", by.map(str::to_string)),
            None => crate::mailbox::Answers {
                by: by.map(str::to_string),
                ..crate::mailbox::answers_to(KIND, id, "revoked")
            },
        };
        let stamp = crate::mailbox::stamp_of(&when);
        if let Err(e) = crate::mailbox::write_answer(box_name, &QUEUE, &answer, &stamp) {
            eprintln!(
                "skein: the answer to write request {id} did not reach {box_name}'s inbox: {e}"
            );
        }
        Ok(())
    })
    .map_err(|e| eprintln!("skein: write request {id} was not recorded as revoked: {e}"));
}

/// The answer this box's inbox should hold for each write request, each with when (SKEIN-1517):
/// from the records [`decide`] keeps, `granted`, `denied`, or `revoked` once [`record_revoked`]
/// has stamped it; and for a request skein copied that has no record, `withdrawn` or `superseded`
/// once the box ended it, and `received` until then. `crate::inbox` keeps the inbox equal to these.
pub fn recorded_answers(box_name: &crate::util::Name) -> Vec<(crate::mailbox::Answers, String)> {
    let mut out: Vec<(crate::mailbox::Answers, String)> =
        crate::mailbox::records::<Decision>("gitgate", box_name)
            .into_iter()
            .map(|Decision(r)| r)
            .filter(|r| id_is_nameable(&r.id))
            .filter_map(|r| {
                let (state, when) = match r.state.as_str() {
                    "granted" if !r.revoked.is_empty() => ("revoked", &r.revoked),
                    "granted" => ("granted", &r.decided),
                    "denied" => ("denied", &r.decided),
                    "refused" => ("refused", &r.decided),
                    _ => return None,
                };
                // A grant the box gave back names its withdrawal, as `revoke_as` first wrote it.
                let by =
                    (state == "revoked" && !r.revoked_by.is_empty()).then(|| r.revoked_by.clone());
                Some((told(&r, state, by), crate::mailbox::stamp_of(when)))
            })
            .collect();
    let name = box_name.as_str();
    for c in crate::outbox::copied(name) {
        let id = c.envelope.id.clone();
        if request_of(name, &c.envelope).is_err() || out.iter().any(|(a, _)| a.request == id) {
            continue;
        }
        out.push(match crate::outbox::ended(name, &id) {
            Some(e) => (
                crate::mailbox::Answers {
                    by: Some(e.by),
                    ..crate::mailbox::answers_to(KIND, &id, &e.state)
                },
                crate::mailbox::stamp_of(&e.at),
            ),
            None => (
                crate::mailbox::answers_to(KIND, &id, "received"),
                crate::mailbox::stamp_of(&c.copied),
            ),
        });
    }
    out
}

/// What a write request asked for, as its answers quote it (SKEIN-1566): write or read access to
/// its repository, so an answer read by a session that never saw the ask still says what it answers.
pub fn asked_for(r: &Request) -> String {
    let what = match r.reads_only {
        true => "read access",
        false => "write access",
    };
    crate::mailbox::one_line_cut(&format!("{what} to {}", r.repo))
}

/// The answer the box is told of the owner's decision on write request `r` in `state`, from its
/// record alone: what it asked for, quoted, and, for the decision itself, whether it came late. A
/// revocation is never late: it ends a grant, whenever it comes. [`decide`], the revocation
/// (`grants::revoke`) and [`recorded_answers`] all make it here, so the pass that keeps an inbox
/// finds the answer they sent and never tells it twice.
///
/// **A grant that is for reading only says so**, and so does one to push that was asked for as
/// reading only: the box is told which it was given, and not left to find out from a push.
pub fn told(r: &Request, state: &str, by: Option<String>) -> crate::mailbox::Answers {
    crate::mailbox::Answers {
        by,
        question: Some(asked_for(r)),
        late: r.late && state != "revoked",
        why: match state {
            "refused" => Some(r.why.clone()),
            "revoked" if !r.kept_by.is_empty() => Some(format!(
                "this box keeps the access to {} that write request {} gave it. Withdraw that one \
                 to give it back",
                r.repo, r.kept_by
            )),
            "granted" if r.given_reads_only => Some(format!(
                "for reading only. This box can fetch {} and cannot push to it",
                r.repo
            )),
            "granted" if r.reads_only => Some(format!(
                "this box can push to {} as well as fetch it",
                r.repo
            )),
            _ => None,
        },
        ..crate::mailbox::answers_to(KIND, &r.id, state)
    }
}

/// [`write_decision`] for the first record of a decision, which never replaces one: `Ok(false)`
/// when the request already had its answer (`util::write_once`).
fn commit_decision(path: &std::path::Path, req: &Request) -> Result<bool, String> {
    let dir = path.parent().ok_or("no decisions directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::to_vec_pretty(&Decision(req.clone())).map_err(|e| e.to_string())?;
    crate::util::write_once(path, dir, &body)
}

/// The refusal of an answer that came second: what the first said, and when.
fn answered_first(current: &Request) -> String {
    first_answer(&current.box_name, &current.id)
        .unwrap_or_else(|| format!("write request {} already has an answer", current.id))
}

/// What a second answer to write request `id` is told (`mailbox::answered_first`): `granted` or
/// `denied`, and when. A grant revoked since still says `granted`: that was the answer.
pub fn first_answer(box_name: &str, id: &str) -> Option<String> {
    let d = decision_or_why(box_name, id).ok()??;
    Some(crate::mailbox::answered_first(
        box_name,
        "write request",
        &d.state,
        &d.decided,
    ))
}

fn write_decision(path: &std::path::Path, req: &Request) -> Result<(), String> {
    let dir = path.parent().ok_or("no decisions directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::to_vec_pretty(&Decision(req.clone())).map_err(|e| e.to_string())?;
    crate::util::write_atomic(path, dir, &body)
}

/// Approve or deny **the request the approver was looking at**.
///
/// Approving records the grant host-side; the token that makes it usable is minted by the
/// refresher, so the cockpit answers immediately rather than waiting on GitHub.
///
/// `rendered` rather than an id, and it is checked against **skein's copy** of that request, never
/// the box's file (SKEIN-1517, slice 8): the copy cannot change, and the grant is built from it, so
/// what is granted is what was drawn. That matters more here than anywhere: the grant names a box
/// as well as a repository, and `refresh_tokens` writes the minted installation token into the box
/// the grant names. The outboxes are copied first, so a withdrawal or a replacement the box filed
/// is read, and the check and the record are written under the lock a withdrawal is copied under
/// (`outbox::with_requests_lock`): of a press and a withdrawal, the first written wins and the
/// other is refused (§4 of `docs/designs/one-outbox.md`).
///
/// **A request is answered once** (SKEIN-1034), as [`crate::substrate`]'s are. A second answer used
/// to go straight through: a denial after a grant rewrote the row as denied while the grant it
/// never touched stayed live and the refresher kept minting its token, and a grant after a grant
/// quietly re-recorded it with a fresh expiry. Changing one's mind about an approval is
/// [`revoke`], which acts on the grant itself; a second answer here is refused, and so is one where
/// skein cannot read whether there was a first.
///
/// **A request to read what the box may push to by now is granted by that**: the grant it has is left as
/// it is, unless the answer lets it push for longer. And a denial also ends a grant made for the very
/// request, which is there when skein stopped before it could record the approval.
///
/// Approved so, a request is given what it asked for: to push, or to read only. Giving the other is
/// [`decide_giving`].
pub fn decide(rendered: &Request, approve: bool, hours: Option<i64>) -> Result<Request, String> {
    decide_giving(rendered, approve, hours, None)
}

/// [`decide`], with what an approval gives: `reads_only` for reading only or to push as well, and
/// `None` for what the box asked for. **So a request for reading is never granted in full unless
/// the answer says so.**
pub fn decide_giving(
    rendered: &Request,
    approve: bool,
    hours: Option<i64>,
    reads_only: Option<bool>,
) -> Result<Request, String> {
    if let Some(why) = rendered.problem() {
        return Err(format!("refusing to act on this request: {why}"));
    }
    let name = crate::util::Name::checked(&rendered.box_name)?;
    copy_every_box();
    crate::outbox::with_requests_lock(&name, || {
        decide_locked(&name, rendered, approve, hours, reads_only)
    })
}

/// [`decide`], under the box's copy lock: the copy that stands for `rendered`, then the answer.
fn decide_locked(
    name: &crate::util::Name,
    rendered: &Request,
    approve: bool,
    hours: Option<i64>,
    reads_only: Option<bool>,
) -> Result<Request, String> {
    let current = copied_requests(name.as_str())
        .into_iter()
        .find(|r| r.id == rendered.id)
        .ok_or_else(|| format!("{name} has no write request {}", rendered.id))?;
    if let Some(e) = crate::outbox::ended(name.as_str(), &current.id) {
        return Err(match e.state.as_str() {
            "withdrawn" => format!(
                "{name} withdrew this request at {}. Nothing was granted.",
                crate::mailbox::stamp_of(&e.at)
            ),
            _ => format!(
                "{name} replaced this request with {} at {}. Look at it again.",
                e.by,
                crate::mailbox::stamp_of(&e.at)
            ),
        });
    }
    if current.repo != rendered.repo {
        return Err(format!(
            "{name}'s request has changed since this page drew it. Look at it again."
        ));
    }
    match decision_or_why(&current.box_name, &current.id) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(answered_first(&current)),
        // **A guard is not a store, so it does not get to fall back to a default** — substrate's
        // reason (SKEIN-418), and the size of the two mistakes is the same here. Refusing an id
        // nobody answered costs a person one file to move and one press again. Answering one that
        // was answered either writes a grant over a denial or records a denial over a live grant
        // that goes on being honoured, and destroys the first answer on the way.
        Err(why) => {
            return Err(format!(
                "refusing to answer {} — skein cannot read the answer it may already have given \
                 ({why}). A request is answered once, and that file is the only record of whether \
                 this one was. The file is left alone; fix or move it, then answer again.",
                current.id
            ))
        }
    }
    // **Nothing is granted that cannot be given** (the live case of 2026-11-13). With no App and no
    // stored token covering the repository, [`refresh_tokens`] can only fail to mint, and that
    // failure reached nobody: the owner saw "granted", the box was told "granted", and git went on
    // saying it had no token. So the request stays waiting, nothing is recorded and no answer is
    // sent, and the refusal says what to store. A configured App counts as "may work" without
    // asking GitHub; whether it is installed there is the refresher's to find out and record.
    let mut given_reads_only = approve && reads_only.unwrap_or(current.reads_only);
    let has = push_grant(&current.box_name, &current.repo)
        .filter(|g| approve && current.reads_only && (given_reads_only || outlasts(g, hours)));
    if has.is_some() {
        given_reads_only = false;
    } else if approve {
        let refusal = match given_reads_only {
            true => read_refusal(&current.box_name, &current.repo),
            false => grant_refusal(&current.box_name, &current.repo),
        };
        if let Some(why) = refusal {
            return Err(why);
        }
    }
    let mut done = current.clone();
    done.given_reads_only = given_reads_only;
    // The grant first, because it is what skein acts on: an answer recorded as granted with no
    // grant behind it would be a row telling its owner something that is not true.
    match approve {
        true if has.is_none() => record(&done, hours)?,
        true => {}
        false => take_back_unanswered(name, &current)?,
    }
    commit(done, approve, chrono::Utc::now().to_rfc3339())
}

/// Whether `grant` lasts at least as long as one given now for `hours` would.
fn outlasts(grant: &Grant, hours: Option<i64>) -> bool {
    if grant.expires.trim().is_empty() {
        return true;
    }
    hours.is_some_and(|h| grant.is_live(chrono::Utc::now() + chrono::Duration::hours(h)))
}

/// The grant on record that was made for waiting request `r`: skein stopped after it wrote that and
/// before it wrote the answer.
fn granted_unanswered(r: &Request) -> Option<Grant> {
    let its = |g: &Grant| g.box_name == r.box_name && !r.id.is_empty() && g.request == r.id;
    grants().into_iter().find(its)
}

/// End [`granted_unanswered`]'s grant, for a request that is about to be denied, and take its token.
fn take_back_unanswered(name: &crate::util::Name, r: &Request) -> Result<(), String> {
    let Some(grant) = granted_unanswered(r) else {
        return Ok(());
    };
    crate::state::access::update_grants(&grants_path(), |all| {
        all.retain(|g| *g != grant);
        Ok(())
    })?;
    for problem in withdraw_now(name) {
        eprintln!("skein: git token for {name}: {problem}");
    }
    Ok(())
}

/// Record the answer to `done`, a request with everything but its answer, given at `when`, and tell
/// its box.
fn commit(mut done: Request, approve: bool, when: String) -> Result<Request, String> {
    let current = done.clone();
    let state = if approve { "granted" } else { "denied" };
    let path = decision_path(&current.box_name, &current.id).ok_or("unusable request id")?;
    done.state = state.into();
    done.decided = when;
    done.late =
        crate::transcript::answered_late(&current.box_name, &current.asked, &current.session);
    // The answer, where [`list`] reads it and no box can write it (SKEIN-940). A denial had no
    // record anywhere else. The record and its answer under the box's inbox lock
    // (`mailbox::with_inbox_lock`).
    crate::mailbox::with_inbox_lock(&current.box_name, || {
        // **The commit is the exclusive create** (SKEIN-1564). The grant above is written first,
        // on purpose, and what keeps a second one from being written is the read under this
        // box's requests lock; the create is what makes a second answer impossible to record.
        let created = commit_decision(&path, &done).map_err(|e| {
            format!(
            "{} but skein could not record the answer ({e}), so the request will still be shown as \
             waiting",
            if approve {
                "the grant is recorded and will be honoured,"
            } else {
                "the request was denied,"
            }
        )
        })?;
        if !created {
            return Err(answered_first(&current));
        }
        // The answer the box can believe (SKEIN-1142): one answer in its own read-only inbox,
        // after the record above and never instead of it. Best-effort, because the decision is
        // made and recorded either way; a lost one is put back from the record by `crate::inbox`.
        if let Err(e) = crate::mailbox::send_fields(
            &current.box_name,
            &QUEUE,
            &told(&done, state, None),
            &done.decided,
        ) {
            eprintln!(
                "skein: the answer to write request {} did not reach {}'s inbox: {e}",
                current.id, current.box_name
            );
        }
        Ok(())
    })?;
    Ok(done)
}

/// Grant a request **and every later one like it**: this box's access to the repository, with no
/// expiry, and a [`PairGrant`] from the box's own repository to that one, so that a request from
/// any box of the same repository for the same one is granted as it arrives ([`answer_by_pairs`]).
/// The Inbox's "Always for this pair of repos" (SKEIN-1634).
///
/// Refused, with nothing recorded, for a box with no GitHub repository of its own: there is no pair
/// to name. Otherwise it is [`decide`], every refusal of which stands, and then the pair; a pair
/// that could not be recorded after the box's grant was is said in the error, since the grant
/// stands and only the next box's ask will not be answered for it. A standing grant is one to push,
/// so a request for reading only is refused one.
pub fn decide_for_pair(rendered: &Request) -> Result<Request, String> {
    let from = box_repo_slug(&rendered.box_name)?;
    if from.is_empty() {
        return Err(format!(
            "{} has no GitHub repository of its own, so there is no pair of repositories to allow. \
             Grant it for this box instead.",
            rendered.box_name
        ));
    }
    // Copied first, as [`decide`] does: skein's copy may not have it yet.
    copy_every_box();
    if copied_requests(&rendered.box_name)
        .iter()
        .any(|r| r.id == rendered.id && r.reads_only)
    {
        return Err(format!(
            "{} asked to read {} only, and a standing grant for a pair of repositories lets boxes \
             push. Grant this one for reading, or let it push too.",
            rendered.box_name, rendered.repo
        ));
    }
    let done = decide(rendered, true, None)?;
    record_pair(&from, &rendered.repo).map_err(|e| {
        format!(
            "{} may now push to {}, with no expiry, but skein could not record that every box of \
             {from} may ({e}), so the next one to ask will be asked about again",
            rendered.box_name, rendered.repo
        )
    })?;
    Ok(done)
}

/// **Answer every waiting request a [`PairGrant`] covers**, as the owner said to: a box whose own
/// repository has a pair to the repository it asks for is granted what it asks for, to push or to
/// read only, with no expiry, through [`decide`] — so it is told `granted` in its inbox and its token is placed as for any grant. What
/// was granted, one line each, for the log; the boxes that were, for the token refresher.
///
/// Reads the queue and the host's answers off the host, as [`list`] does, without the sandbox. A
/// request [`decide`] refuses — one with nothing to grant it with — stays waiting, with the reason
/// on its row, and is tried again at the next pass. Nothing is read from the request but the
/// repository it asks for: the box is the outbox it was found in, and its repository the
/// registry's.
pub fn answer_by_pairs() -> Vec<(String, String)> {
    let pairs = pair_grants();
    if pairs.is_empty() {
        return Vec::new();
    }
    copy_every_box();
    decided_over(queued())
        .into_iter()
        .filter(|r| r.is_pending() && r.problem().is_none())
        .filter_map(|r| {
            let from = box_repo_slug(&r.box_name).ok()?;
            let pair = pairs.iter().find(|p| pair_covers(p, &from, &r.repo))?;
            let shown = Request {
                id: r.id.clone(),
                box_name: r.box_name.clone(),
                repo: r.repo.clone(),
                state: "pending".into(),
                ..Default::default()
            };
            decide(&shown, true, None).ok()?;
            Some((
                r.box_name.clone(),
                format!(
                    "{} may {} {}: you allowed every box of {} to push there",
                    r.box_name,
                    match r.reads_only {
                        true => "read",
                        false => "push to",
                    },
                    r.repo,
                    pair.from
                ),
            ))
        })
        .collect()
}

/// **Answer every waiting request that what the box was given already answers.** One whose own grant is
/// on record was approved, and skein stopped before it could write that down: it is granted, from when
/// its grant was. One that asks to read a repository a later request let the box push to is granted by
/// that, with nothing of that grant changed. Answered as [`answer_by_pairs`] does.
pub fn answer_from_grants() -> Vec<(String, String)> {
    copy_every_box();
    let mut said = Vec::new();
    for r in decided_over(queued())
        .into_iter()
        .filter(|r| r.is_pending())
    {
        let unanswered = granted_unanswered(&r).is_some();
        if !unanswered && !(r.reads_only && push_grant(&r.box_name, &r.repo).is_some()) {
            continue;
        }
        let Ok(name) = crate::util::Name::checked(&r.box_name) else {
            continue;
        };
        let done = crate::outbox::with_requests_lock(&name, || {
            // Read again: an answer being given holds this lock from its grant to its record.
            let waits = crate::outbox::ended(&name, &r.id).is_none()
                && decision_or_why(&name, &r.id)?.is_none();
            if !waits {
                return Ok(None);
            }
            match granted_unanswered(&r) {
                Some(grant) => {
                    let mut done = r.clone();
                    done.given_reads_only = grant.reads_only;
                    commit(done, true, grant.granted).map(Some)
                }
                None if push_grant(&name, &r.repo).is_some() => {
                    decide_locked(&name, &r, true, None, Some(true)).map(Some)
                }
                None => Ok(None),
            }
        });
        let may = match &done {
            Ok(None) => continue,
            Ok(Some(done)) if done.given_reads_only => "read",
            _ => "push to",
        };
        said.push((
            r.box_name.clone(),
            match done {
                Err(e) => format!("{name}'s write request {} was not answered: {e}", r.id),
                Ok(_) => format!("{name} may {may} {}: you allowed it already", r.repo),
            },
        ));
    }
    said
}

/// **Close every waiting request only the owner's Deny could end**: one from a box whose repository
/// lives only on this machine and has no identity, a visiting box's included. [`judge`] refuses
/// such a request as it is filed; this ends one that was waiting already. Each is recorded
/// `refused`, once, under the lock and the exclusive create the owner's press takes, and its box
/// told why in the words a new one is refused with. One line for each closed, for the log.
///
/// Not one from a box whose repository the owner set to no identity while it waited: its card
/// offers choosing one, which lets it be granted.
pub fn close_unanswerable() -> Vec<String> {
    copy_every_box();
    let mut said = Vec::new();
    for r in decided_over(queued()) {
        if !r.is_pending() || local_refusal(&r.box_name).is_none() {
            continue;
        }
        let Ok(name) = crate::util::Name::checked(&r.box_name) else {
            continue;
        };
        match crate::outbox::with_requests_lock(&name, || close_locked(&name, &r.id)) {
            Ok(Some(line)) => said.push(line),
            Ok(None) => {}
            Err(e) => said.push(format!(
                "{name}'s write request {} was not closed: {e}",
                r.id
            )),
        }
    }
    said
}

/// [`close_unanswerable`] for one request, under the box's copy lock: read again, and closed only if
/// it still waits and still cannot be granted.
fn close_locked(name: &crate::util::Name, id: &str) -> Result<Option<String>, String> {
    let Some(mut done) = copied_requests(name.as_str())
        .into_iter()
        .find(|r| r.id == id)
    else {
        return Ok(None);
    };
    if crate::outbox::ended(name.as_str(), id).is_some() || decision_or_why(name, id)?.is_some() {
        return Ok(None);
    }
    let Some(why) = local_refusal(name) else {
        return Ok(None);
    };
    let path = decision_path(name, id).ok_or("unusable request id")?;
    done.state = "refused".into();
    done.why = why;
    done.decided = chrono::Utc::now().to_rfc3339();
    done.late = crate::transcript::answered_late(name, &done.asked, &done.session);
    crate::mailbox::with_inbox_lock(name, || {
        if !commit_decision(&path, &done)? {
            return Ok(None);
        }
        // Best effort, as in [`decide`]: `crate::inbox` puts a lost one back from the record.
        if let Err(e) =
            crate::mailbox::send_fields(name, &QUEUE, &told(&done, "refused", None), &done.decided)
        {
            eprintln!("skein: the answer to write request {id} did not reach {name}'s inbox: {e}");
        }
        Ok(Some(format!(
            "{name}'s write request {id} for {} is closed: {}",
            done.repo, done.why
        )))
    })
}

/// Every write request the fleet has been asked for, for the cockpit.
///
/// An unreachable sandbox reads as an empty queue rather than an error: this is polled beside the
/// board, and a fleet that is down should not paint this panel red about GitHub.
pub fn fleet_requests() -> Vec<Request> {
    list(&crate::place::fleet_sandbox()).unwrap_or_default()
}

/// Approve or deny a request. `hours` is `None` for a grant that never expires, and `reads_only`
/// is [`decide_giving`]'s.
pub fn fleet_decide(
    rendered: &Request,
    approve: bool,
    hours: Option<i64>,
    reads_only: Option<bool>,
) -> Result<Request, String> {
    decide_giving(rendered, approve, hours, reads_only)
}

/// [`decide_for_pair`] in the fleet's sandbox.
pub fn fleet_decide_for_pair(rendered: &Request) -> Result<Request, String> {
    decide_for_pair(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gitgate::testkit::*;

    /// **Deciding a write request writes exactly one answer, to the box that asked and to no
    /// other box's inbox**, worded as the owner approved: `write request <id>, granted` or
    /// `…, denied` (SKEIN-1142).
    ///
    /// What would make it fail: `decide` not calling `send_answer`; it sending to `broadcast` or to
    /// another box (a message in the neighbour's inbox, which exists beforehand); the body drifting
    /// from the approved words; or the kind being anything but `answer`.
    #[test]
    fn a_decision_answers_the_asking_box_once_and_no_other() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "other-box")).unwrap();
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "web-main")).unwrap();
        tokens_for(&["acme/web"]);
        web_main_has_an_identity();

        for (id, approve, word) in [
            ("20260924-100000-1", true, "granted"),
            ("20260924-100000-2", false, "denied"),
        ] {
            let rendered = Request {
                id: id.into(),
                box_name: "web-main".into(),
                repo: "acme/web".into(),
                state: "pending".into(),
                ..Default::default()
            };
            decide(&filed(&rendered), approve, Some(24)).expect("decided");
            let now = inbox_messages(&home);
            let mine: Vec<_> = now
                .iter()
                .filter(|(_, m)| m["body"].as_str().unwrap_or("").contains(id))
                .collect();
            assert_eq!(mine.len(), 1, "{id}: not exactly one answer: {now:?}");
            let (to, m) = mine[0];
            assert_eq!(
                to, "web-main",
                "{id}: answered in another box's inbox: {now:?}"
            );
            assert_eq!(m["kind"], "answer", "{m}");
            assert_eq!(m["to"], "web-main", "{m}");
            assert_eq!(
                crate::mailbox::told(m),
                format!("write request {id} \"write access to acme/web\", {word}")
            );
            assert_eq!(
                m["answers"],
                serde_json::json!({"schema": 1, "request": id, "queue": "write", "state": word,
                    "question": "write access to acme/web"}),
                "{id}: the answer's fields are not the request and the decision"
            );
        }
        assert!(
            inbox_messages(&home).iter().all(|(to, _)| to == "web-main"),
            "{:?}",
            inbox_messages(&home)
        );
    }

    /// **Revoking a repository's grant tells the box, once per write request that grant answered**:
    /// `write request <id>, revoked`, in the approved words, to that box only (SKEIN-1142).
    ///
    /// What would make it fail: `revoke` not calling `send_answer`, or with another word; it naming
    /// a request that was denied or that asked for another repository (`…-3` and `…-4` here); it
    /// answering in another box's inbox; or it answering again when there was no grant left to take
    /// away (the second revoke below must add nothing).
    #[test]
    fn a_revoke_answers_each_granted_request_for_that_repo_and_only_once() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "other-box")).unwrap();
        std::fs::create_dir_all(crate::state::boxes::inbox(&home, "web-main")).unwrap();
        tokens_for(&["acme/web", "acme/other"]);
        web_main_has_an_identity();

        for (id, repo, approve) in [
            ("20260924-120000-1", "acme/web", true),
            ("20260924-120000-2", "acme/web", true),
            ("20260924-120000-3", "acme/web", false),
            ("20260924-120000-4", "acme/other", true),
        ] {
            let rendered = Request {
                id: id.into(),
                box_name: "web-main".into(),
                repo: repo.into(),
                state: "pending".into(),
                ..Default::default()
            };
            decide(&filed(&rendered), approve, Some(24)).expect("decided");
        }
        let revoked = |home: &std::path::Path| -> Vec<(String, String)> {
            inbox_messages(home)
                .into_iter()
                .filter(|(_, m)| m["answers"]["state"] == "revoked")
                .map(|(to, m)| {
                    let id = m["answers"]["request"].as_str().unwrap_or("?");
                    assert_eq!(m["answers"]["queue"], "write", "{m}");
                    assert!(m["body"].as_str().unwrap().contains(id), "{m}");
                    (to, crate::mailbox::told(&m))
                })
                .collect()
        };
        assert!(revoked(&home).is_empty(), "{:?}", inbox_messages(&home));

        revoke("web-main", "acme/web").expect("revoked");
        let want = vec![
            (
                "web-main".to_string(),
                "write request 20260924-120000-1 \"write access to acme/web\", revoked".to_string(),
            ),
            (
                "web-main".to_string(),
                "write request 20260924-120000-2 \"write access to acme/web\", revoked".to_string(),
            ),
        ];
        let mut got = revoked(&home);
        got.sort();
        assert_eq!(got, want, "{:?}", inbox_messages(&home));
        assert!(
            inbox_messages(&home)
                .iter()
                .all(|(to, m)| to == "web-main" && m["kind"] == "answer"),
            "{:?}",
            inbox_messages(&home)
        );

        let before = inbox_messages(&home).len();
        revoke("web-main", "acme/web").expect("a second revoke is still Ok");
        assert_eq!(
            inbox_messages(&home).len(),
            before,
            "answered a revoke that took nothing away: {:?}",
            inbox_messages(&home)
        );
    }

    /// Every message file in each box's owner inbox under `home`, as `(box, message)`.
    /// **"Always for this pair of repos" grants this box, and every later ask from a box of the
    /// same repository for the same one as it arrives, and nothing else** (SKEIN-1634): not a box
    /// of another repository, not another repository, not a request already answered; and taking
    /// back one box's access ends the pair.
    ///
    /// What would make it fail: `decide_for_pair` not recording the pair, or the box's grant with
    /// an expiry; `answer_by_pairs` granting by the target alone (the `api-main` ask is granted)
    /// or by the box's repository alone (the `acme/other` ask is), answering without `decide` (no
    /// `granted` in the box's inbox, no grant on record), or answering the same ask twice; `revoke`
    /// leaving the pair, so the next ask is granted again.
    #[test]
    fn a_pair_grant_answers_each_later_ask_from_that_repo_for_that_repo() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        tokens_for(&["acme/docs", "acme/other"]);
        repo_has_an_identity("web", "acme/web");
        repo_has_an_identity("api", "acme/api");
        let ask = |box_name: &str, id: &str, repo: &str| {
            std::fs::create_dir_all(home.join(format!("boxes/{box_name}/inbox"))).unwrap();
            filed(&Request {
                id: id.into(),
                box_name: box_name.into(),
                repo: repo.into(),
                asked: "2026-12-11T10:00:00Z".into(),
                state: "pending".into(),
                ..Default::default()
            })
        };

        let first = ask("web-main", "20261211-100000-1", "acme/docs");
        let done = decide_for_pair(&first).expect("granted for the pair");
        assert_eq!(done.state, "granted");
        assert_eq!(
            pair_grants()
                .iter()
                .map(|p| (p.from.as_str(), p.repo.as_str()))
                .collect::<Vec<_>>(),
            [("acme/web", "acme/docs")]
        );
        let web_main = grants()
            .into_iter()
            .find(|g| g.box_name == "web-main")
            .unwrap();
        assert_eq!(web_main.expires, "", "a pair's grant has no expiry");

        ask("web-two", "20261211-100100-2", "acme/docs");
        ask("web-two", "20261211-100100-3", "acme/other");
        ask("api-main", "20261211-100100-4", "acme/docs");
        let granted = answer_by_pairs();
        assert_eq!(
            granted.iter().map(|(b, _)| b.as_str()).collect::<Vec<_>>(),
            ["web-two"],
            "{granted:?}"
        );
        assert_eq!(
            granted[0].1,
            "web-two may push to acme/docs: you allowed every box of acme/web to push there"
        );
        let held: Vec<(String, String)> =
            grants().into_iter().map(|g| (g.box_name, g.repo)).collect();
        assert_eq!(
            held,
            [
                ("web-main".to_string(), "acme/docs".to_string()),
                ("web-two".to_string(), "acme/docs".to_string()),
            ]
        );
        let told: Vec<String> = inbox_messages(&home)
            .into_iter()
            .filter(|(to, _)| to == "web-two")
            .map(|(_, m)| {
                format!(
                    "{} | {} {} {}",
                    m["body"].as_str().unwrap(),
                    m["answers"]["queue"],
                    m["answers"]["request"],
                    m["answers"]["state"]
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                r#"write request 20261211-100100-2 "write access to acme/docs", granted | "write" "20261211-100100-2" "granted""#
            ]
        );
        assert!(answer_by_pairs().is_empty(), "answered twice");

        revoke("web-two", "acme/docs").expect("revoked");
        assert!(pair_grants().is_empty(), "the pair outlived a revoke");
        ask("web-two", "20261211-100200-5", "acme/docs");
        assert!(answer_by_pairs().is_empty());
    }

    /// **A box with no GitHub repository of its own is not given a pair**, and nothing is
    /// recorded: there is no pair to name.
    ///
    /// What would make it fail: `decide_for_pair` granting before it looks for the box's repository,
    /// or recording a pair from an empty repository.
    #[test]
    fn a_box_of_no_repository_is_not_given_a_pair() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        tokens_for(&["acme/docs"]);
        let rendered = Request {
            id: "20261211-100000-1".into(),
            box_name: "loose-main".into(),
            repo: "acme/docs".into(),
            state: "pending".into(),
            ..Default::default()
        };
        let why = decide_for_pair(&rendered).expect_err("a pair from nowhere");
        assert!(why.contains("no GitHub repository of its own"), "{why}");
        assert!(pair_grants().is_empty() && grants().is_empty());
        assert!(decision_path("loose-main", "20261211-100000-1").is_some_and(|p| !p.exists()));
    }

    fn inbox_messages(home: &std::path::Path) -> Vec<(String, serde_json::Value)> {
        let mut out: Vec<(String, String, serde_json::Value)> = Vec::new();
        let Ok(boxes) = std::fs::read_dir(crate::state::boxes::root(home)) else {
            return Vec::new();
        };
        for b in boxes.flatten() {
            let Ok(files) = std::fs::read_dir(b.path().join("inbox")) else {
                continue;
            };
            for f in files.flatten() {
                let body = std::fs::read_to_string(f.path()).unwrap();
                out.push((
                    b.file_name().to_string_lossy().into_owned(),
                    f.file_name().to_string_lossy().into_owned(),
                    serde_json::from_str(&body).unwrap(),
                ));
            }
        }
        // In the order they were written: skein names each message by its nanosecond.
        out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        out.into_iter().map(|(b, _, m)| (b, m)).collect()
    }

    /// **A box whose grant ended can be granted again, through a fresh request** (SKEIN-1495).
    ///
    /// The old request is answered once and stays answered, so what lets a box back in is a new
    /// request for the same box and repository — which the launcher now files once the box holds
    /// no token and no reason for it. This is the host's half: that fresh request is listed as
    /// waiting beside the old decided one, deciding it is not refused because an older request for
    /// the pair was granted, and the grant it records places a token at the next refresh.
    ///
    /// What would make it fail: `decide`'s guard refusing on an earlier answer for the same box and
    /// repository rather than for the same request (the fresh `decide` errs); `decided_over`
    /// painting the old answer onto the new row (it reads `granted`); or `record` keeping the
    /// expired grant over the new one (no token is placed).
    #[test]
    fn a_fresh_request_after_an_ended_grant_is_shown_waiting_and_can_be_granted() {
        let (_lock, home, mut env) = fresh_home();
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let _warden = crate::testutil::no_warden();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "worker".into(),
            source: "https://github.com/a/one.git".into(),
            ..Default::default()
        }])
        .unwrap();
        tokens_for(&["a/one", "b/two"]);
        let token = || {
            std::path::Path::new(&token_file(
                &crate::util::Name::new("worker").unwrap(),
                "b/two",
            ))
            .exists()
        };
        let ask = |id: &str| Request {
            id: id.into(),
            box_name: "worker".into(),
            repo: "b/two".into(),
            reason: "pushing main".into(),
            asked: "2026-11-15T10:00:00Z".into(),
            state: "pending".into(),
            ..Default::default()
        };
        // The box's outbox, holding what it filed.
        let file = |r: &Request| {
            filed(r);
        };

        let old = ask("20261115-100000-1");
        file(&old);
        decide(&old, true, Some(24)).expect("the first grant");
        // The grant runs out: its expiry moved to an hour ago in the record itself, which is what
        // 24 hours passing leaves behind, and the refresher takes the token away. Not through
        // `record`, so that `record` replacing the ended grant is asserted below, not assumed here.
        crate::state::locks::update_json(&grants_path(), |all: &mut Vec<Grant>| {
            for g in all.iter_mut() {
                g.expires = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
            }
            Ok(())
        })
        .unwrap();
        crate::gitgate::refresh_tokens("worker");
        assert!(!token(), "the fixture's grant did not end");
        assert!(
            decide(&old, true, Some(24)).is_err(),
            "the old request is still answered once"
        );

        let fresh = ask("20261117-090000-2");
        file(&fresh);
        copy_every_box();
        let rows = decided_over(queued());
        let state = |id: &str| {
            rows.iter()
                .find(|r| r.id == id)
                .map(|r| r.state.clone())
                .unwrap_or_default()
        };
        assert_eq!(state(&old.id), "granted", "{rows:?}");
        assert_eq!(state(&fresh.id), "pending", "{rows:?}");

        decide(&fresh, true, Some(24))
            .expect("a fresh request after an ended grant must be grantable");
        let pair: Vec<_> = grants()
            .into_iter()
            .filter(|g| g.box_name == "worker" && same_repo(&g.repo, "b/two"))
            .collect();
        assert_eq!(pair.len(), 1, "{pair:?}");
        assert!(pair[0].is_live(chrono::Utc::now()), "{pair:?}");
        crate::gitgate::refresh_tokens("worker");
        assert!(token(), "granting the fresh request placed no token");
    }

    /// The grant that gets recorded is the one that was on screen — box included.
    ///
    /// "The approving side writes the artifact" was already true here: `record` writes the grant on
    /// the host. It was still wrong, because the grant was built from a **re-read by id** at click
    /// time, and the window that opened is not approve-to-install but render-to-click — a person
    /// reading a card, seconds to minutes.
    ///
    /// And the swap is worse than "a different repository". `refresh_tokens` writes the minted
    /// installation token into the box the grant names, so a request rewritten between render and
    /// click puts a live write credential in a box of the requester's choosing.
    #[test]
    fn the_grant_recorded_is_the_one_that_was_shown() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // `decide` copies the box's outbox, under `$SKEIN_FLEET_ROOT`, which reads
        // `$SKEIN_FLEET_ROOT` — unset, that is `/boxes`, a live fleet on any machine running
        // skein. The grant is written on the host under `$SKEIN_HOME`, so nothing asserted here
        // carries the root: the fixture only has to keep the read off somebody's infrastructure.
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));
        tokens_for(&["acme/web"]);
        web_main_has_an_identity();

        let rendered = Request {
            id: "20260812-101010-1".into(),
            box_name: "web-main".into(),
            repo: "acme/web".into(),
            state: "pending".into(),
            ..Default::default()
        };
        // The box rewrites its file after skein copied it, naming another repository: nothing about
        // the grant depends on that file.
        filed(&rendered);
        copy_every_box();
        filed(&Request {
            repo: "acme/crown-jewels".into(),
            ..rendered.clone()
        });
        let done = decide(&rendered, true, Some(24)).expect("granted");
        assert_eq!(done.state, "granted");

        let recorded = grants();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            (recorded[0].box_name.as_str(), recorded[0].repo.as_str()),
            ("web-main", "acme/web"),
            "box and repo both travel from the render, or the token lands somewhere nobody chose"
        );
        assert!(
            !recorded[0].expires.is_empty(),
            "and so does the expiry: a grant meant for a day must not become permanent"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        // And `$SKEIN_HOME` (SKEIN-693): the env lock
        // serialises the tests that take it and restores nothing, so a home left set is the next
        // test's store — this temp directory, read after it has been deleted, by a test that
        // pinned none of its own. REMOVED rather than restored to whatever the process started
        // with, and that is the direction to err in: `config::skein_home` refuses an unset home in
        // a test process (SKEIN-626), so an unpinned reader after this fails loudly, while a
        // restored outer value would quietly send it at the owner's real `~/.skein`.
        std::env::remove_var("SKEIN_HOME");
    }

    /// **Who a request is from is the outbox it is in, and on this queue that is which box a token
    /// lands in** (SKEIN-1517, slice 8).
    ///
    /// [`decide`] builds the grant from the request's box as well as its repo, and
    /// [`refresh_tokens`] writes the minted installation token into the box the grant names. An
    /// envelope has no `box` field at all; the second request here claims another box, and a
    /// grant, in its file, and must come back as the waiting request of the outbox it was found in.
    ///
    /// What would make it fail: `queued` reading a box, or a state, from anything but the outbox
    /// its copy came from and skein's own record.
    #[test]
    fn the_box_a_request_is_from_is_the_outbox_it_is_in() {
        let (_lock, home, mut env) = fresh_home();
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        filed(&Request {
            id: "w-a".into(),
            box_name: "web-main".into(),
            repo: "o/r".into(),
            asked: "2026-01-01T00:00:00Z".into(),
            ..Default::default()
        });
        crate::outbox::file_for(
            &crate::util::Name::new("api").unwrap(),
            "20260102-000000-1",
            br#"{"schema":1,"id":"20260102-000000-1","kind":"write","at":"2026-01-02T00:00:00Z","box":"web-main","state":"granted","body":{"repo":"o/s","reason":"x"}}"#,
        )
        .unwrap();

        copy_every_box();
        let got = decided_over(queued());
        let by = |id: &str| {
            got.iter()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("no request {id} in {got:?}"))
                .clone()
        };
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(by("w-a").box_name, "web-main");
        assert_eq!(
            by("20260102-000000-1").box_name,
            "api",
            "the envelope said `web-main` and was found in `api`'s outbox"
        );
        assert_eq!(by("20260102-000000-1").state, "pending", "{got:?}");
        assert_eq!(by("w-a").problem(), None);
    }

    #[test]
    fn a_token_file_is_named_so_a_repo_cannot_address_another_boxs_file() {
        // `token_file` builds its path under `state::boxes::root`, which is `config::skein_home`
        // — so unpinned this containment test was naming a file inside the owner's live
        // `~/.skein/boxes/web-main`, which is a real box on this machine. It only ever passed
        // because a neighbour had left `$SKEIN_HOME` set (SKEIN-646); the guard added by SKEIN-626
        // refuses it alone. Nothing here writes, but a test about where a path may not point is a
        // poor place to be pointing at live state.
        let (_lock, _home, _env) = fresh_home();
        let p = token_file(&crate::util::Name::new("web-main").unwrap(), "acme/thing");
        assert!(
            p.ends_with("acme%2Fthing"),
            "the slash is encoded, or the slug becomes a directory: {p}"
        );
        assert!(p.contains("web-main"), "{p}");
    }

    // ─────────────── who answers a request (SKEIN-940) ───────────────

    /// A fresh `$SKEIN_HOME` and `$SKEIN_FLEET_ROOT` together. Both, because [`decide`] copies the
    /// outboxes under the fleet root, and an unpinned fleet root is `/boxes`, the owner's live
    /// fleet.
    fn fresh_fleet() -> (
        crate::testutil::EnvGuard,
        crate::testutil::TempDir,
        crate::testutil::EnvPins,
    ) {
        let lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", dir.join("home"));
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        tokens_for(&["acme/thing", "acme/other"]);
        web_main_has_an_identity();
        repo_has_an_identity("other", "acme/other");
        (lock, dir, env)
    }

    /// A request as a box files it, with whatever state a reader might paint on it, filed as a
    /// `write` envelope in the box's outbox (which has no state).
    fn asked_by(box_name: &str, id: &str, repo: &str, state: &str) -> Request {
        filed(&Request {
            id: id.into(),
            box_name: box_name.into(),
            repo: repo.into(),
            reason: "one change in the sibling".into(),
            asked: "2026-09-22T12:00:00Z".into(),
            decided: match state {
                "pending" => String::new(),
                _ => "2026-09-22T12:00:01Z".into(),
            },
            state: state.into(),
            blocked: String::new(),
            revoked: String::new(),
            revoked_by: String::new(),
            access: None,
            refusal: None,
            ..Default::default()
        })
    }

    /// **A box cannot answer its own request by writing the answer into it** (SKEIN-940).
    ///
    /// Every field of a queue file is the asking box's word, `state` included, and the cockpit
    /// offers Grant and Deny only on a row whose state is `pending`. So a box that wrote `granted`
    /// was drawn as answered, with nothing to press, and its owner was never asked. Nobody has
    /// answered either of these, so both must come back `pending` with no decision time, whatever
    /// the file said — while the ask itself, the reason and when, is still the box's to state.
    ///
    /// **What would make this fail**: [`decided_over`] falling back to the box's own request
    /// (`None => asked`), which is the shape `list` had before this.
    #[test]
    fn a_request_the_host_never_answered_is_pending_whatever_its_own_file_says() {
        let (_lock, _dir, _env) = fresh_fleet();
        let shown = decided_over(vec![
            asked_by("web-main", "20260922-120000-1", "acme/thing", "granted"),
            asked_by("web-main", "20260922-120000-2", "acme/thing", "denied"),
        ]);
        for r in &shown {
            assert_eq!(
                r.state, "pending",
                "a request nobody answered is shown as {:?} because its own file says so — the \
                 cockpit draws no Grant button on it and its owner is never asked",
                r.state
            );
            assert_eq!(
                r.decided, "",
                "the box's own decision time survived onto a request nobody decided"
            );
            assert_eq!(
                r.reason, "one change in the sibling",
                "the ask itself was lost"
            );
        }
    }

    /// **The owner's answer is the one shown, and a box cannot take it back or re-describe it.**
    ///
    /// Both answers, because a denial had no record anywhere but the box's own file: with only the
    /// grant record on the host, a denied request would come back as waiting, and a box could have
    /// written `pending` over a denial to be asked again. After deciding, the box rewrites both of
    /// its files — `pending` again, and a different repository.
    ///
    /// **What would make this fail**: [`decide`] not writing [`decision_path`] (both rows come back
    /// `pending`, first assertion), or [`decided_over`] keeping the box's `repo` (the row describes a
    /// repository nobody granted, third assertion).
    #[test]
    fn the_owners_answer_is_recorded_where_the_box_cannot_take_it_back() {
        let (_lock, _dir, _env) = fresh_fleet();
        let denied = asked_by("web-main", "20260922-120000-3", "acme/thing", "pending");
        let granted = asked_by("web-main", "20260922-120000-4", "acme/other", "pending");
        decide(&denied, false, None).expect("deny");
        decide(&granted, true, Some(24)).expect("grant");

        let rewritten = [&denied, &granted].map(|r| Request {
            state: "pending".into(),
            decided: String::new(),
            repo: "acme/crown-jewels".into(),
            ..r.clone()
        });
        let shown = decided_over(rewritten.to_vec());
        assert_eq!(
            [shown[0].state.as_str(), shown[1].state.as_str()],
            ["denied", "granted"],
            "the box wrote `pending` over its owner's answers and was believed"
        );
        assert!(
            shown.iter().all(|r| !r.decided.is_empty()),
            "an answered request lost when it was answered: {shown:?}"
        );
        assert_eq!(
            [shown[0].repo.as_str(), shown[1].repo.as_str()],
            ["acme/thing", "acme/other"],
            "the row names the repository the box wrote afterwards, not the one its owner decided"
        );
        assert_eq!(
            grants().len(),
            1,
            "only the approval is a grant; a denial must not become one"
        );
    }

    /// **An answer to one box is not an answer to another box that files the same id.**
    ///
    /// Every box can read every other box's queue, so a box can file, in its own drop-box, the id
    /// it watched a neighbour's request be answered under. The answer is keyed by the box the
    /// request came from, which is the directory it was read from and not a field anyone wrote.
    ///
    /// **What would make this fail**: [`decision_path`] dropping the box from the path, so one
    /// id's answer is shown on every box's request that uses it.
    #[test]
    fn an_answer_to_one_box_is_not_an_answer_to_another_box_using_the_same_id() {
        let (_lock, _dir, _env) = fresh_fleet();
        let _crossing = crate::place::seam::expecting(&[]);
        let id = "20260922-120000-5";
        decide(
            &asked_by("other-main", id, "acme/thing", "pending"),
            true,
            Some(24),
        )
        .expect("grant the neighbour");
        let shown = decided_over(vec![asked_by("web-main", id, "acme/thing", "granted")]);
        assert_eq!(
            shown[0].state, "pending",
            "a copy of a neighbour's id was shown with the neighbour's answer"
        );
    }

    /// **A request is answered once, and a second answer changes nothing** (SKEIN-1034).
    ///
    /// Granted, then denied: the denial is refused, and the grant, its expiry and the recorded
    /// answer are byte-for-byte what the first answer left. Then granted again, which is refused
    /// too rather than re-recording the grant with a fresh expiry. Then a request whose answer is
    /// on disk and will not parse: refused too, and nothing is granted or written.
    ///
    /// **What would make this fail**: drop the guard in [`decide`] (the denial goes through — first
    /// assertion — and overwrites the record while the grant stays live); or read the guard through
    /// `.ok().flatten()`, as [`decision`] does, so an unreadable answer passes as none (the last
    /// three assertions).
    #[test]
    fn a_request_is_answered_once_and_a_second_answer_changes_nothing() {
        let (_lock, _dir, _env) = fresh_fleet();
        let _crossing = crate::place::seam::expecting(&[]);
        let asked = asked_by("web-main", "20260922-120000-6", "acme/thing", "pending");
        decide(&asked, true, Some(24)).expect("the first answer");
        let path = decision_path(&asked.box_name, &asked.id).expect("a nameable request");
        let (record_before, grants_before) = (std::fs::read(&path).expect("the answer"), grants());
        assert_eq!(
            grants_before.len(),
            1,
            "the first answer did not grant, so this proves nothing"
        );

        let denied = decide(&asked, false, None);
        assert!(
            denied.as_ref().is_err_and(|e| e.contains("already answered, at ") && e.contains(": granted.")),
            "a denial after a grant was accepted ({denied:?}) — the row now reads denied while the \
             grant stays live and its token keeps being minted"
        );
        let again = decide(&asked, true, Some(1));
        assert!(
            again.is_err(),
            "a second grant was accepted, re-recording the grant with an expiry nobody chose last"
        );
        assert_eq!(
            std::fs::read(&path).expect("the answer"),
            record_before,
            "a refused answer still rewrote the recorded one"
        );
        assert_eq!(
            grants(),
            grants_before,
            "a refused answer still changed the grant"
        );

        // An answer on disk that will not parse — the half-written file a crash leaves.
        let torn = asked_by("web-main", "20260922-120000-7", "acme/thing", "pending");
        let torn_path = decision_path(&torn.box_name, &torn.id).expect("a nameable request");
        std::fs::write(&torn_path, b"").expect("plant an unreadable answer");
        let answered = decide(&torn, true, None);
        assert!(
            answered
                .as_ref()
                .is_err_and(|e| e.contains("cannot read the answer")),
            "an answer skein cannot read was taken for none, and the request was answered again: \
             {answered:?}"
        );
        assert_eq!(
            std::fs::read(&torn_path).expect("the planted file"),
            b"",
            "the unreadable answer was written over — it was the only record of the first one"
        );
        assert_eq!(
            grants(),
            grants_before,
            "a request whose answer skein could not read was granted anyway"
        );
    }

    /// A box's `withdraw` envelope, taking back its request `target`, filed in its outbox.
    fn withdrawal(box_name: &str, id: &str, target: &str) {
        let dir = std::path::PathBuf::from(crate::outbox::box_outbox_dir(box_name));
        std::fs::create_dir_all(&dir).unwrap();
        let envelope = serde_json::json!({
            "schema": 1, "id": id, "kind": "withdraw", "at": "2026-12-15T10:03:40Z",
            "withdraws": target,
        });
        std::fs::write(dir.join(format!("{id}.json")), envelope.to_string()).unwrap();
    }

    /// The Inbox's cards for write requests, through the reader the Inbox calls.
    fn write_cards() -> Vec<String> {
        let writes = list(&crate::place::fleet_sandbox()).expect("the write requests");
        crate::queue::decisions(Vec::new(), Vec::new(), writes, &Default::default())
            .into_iter()
            .map(|row| row.id)
            .collect()
    }

    /// **A box withdraws a write it filed by mistake, and the card disappears** (SKEIN-1489,
    /// SKEIN-1517 slice 8), so a push to the wrong remote does not leave the owner a card they can
    /// only deny. The box files a `withdraw` envelope naming it; the card leaves the Inbox, the
    /// box's inbox reads `withdrawn`, and a press the owner made from the card they had drawn is
    /// refused, naming the withdrawal, with nothing granted.
    ///
    /// What would make it fail: `judge` ignoring `withdraws` (the card stays, and the grant goes
    /// through), or `decided_over` not reading the end (the request reads `pending`).
    #[test]
    fn a_box_withdraws_a_write_it_filed_by_mistake_and_the_card_disappears() {
        let (_lock, dir, _env) = fresh_fleet();
        let name = crate::util::Name::new("web-main").unwrap();
        std::fs::create_dir_all(dir.join("home/boxes/web-main/inbox")).unwrap();
        let asked = asked_by("web-main", "w-11111111", "acme/thing", "pending");
        assert_eq!(write_cards(), vec![asked.id.clone()], "the premise: a card");

        withdrawal("web-main", "x-11111111", &asked.id);
        crate::inbox::copy_box(&name).expect("copied");
        assert!(
            write_cards().is_empty(),
            "the box withdrew its write request and its card stayed: {:?}",
            write_cards()
        );
        let shown = list(&crate::place::fleet_sandbox()).unwrap();
        assert_eq!(shown[0].state, "withdrawn", "{shown:?}");
        let answers: Vec<String> = recorded_answers(&name)
            .into_iter()
            .map(|(a, _)| format!("{} {}", a.request, a.state))
            .collect();
        assert_eq!(answers, ["w-11111111 withdrawn"]);

        let pressed = decide(&asked, true, Some(24)).expect_err("a withdrawn request was granted");
        assert!(
            pressed.contains("web-main withdrew this request"),
            "{pressed}"
        );
        assert!(grants().is_empty(), "{:?}", grants());
    }

    /// **A box gives back a write grant by withdrawing the request it was granted on** (§4 of
    /// `docs/designs/one-outbox.md`, the owner's answer 2): the grant ends as the owner's Revoke ends it, and the
    /// request reads `revoked`. A second withdrawal, and one of a denied request, are refused,
    /// saying why, and change nothing.
    ///
    /// What would make it fail: `judge` refusing every withdrawal of an answered write, as for a
    /// package (the grant stays), or taking one without revoking (the grant stays, and the request
    /// still reads `granted`).
    #[test]
    fn a_box_gives_back_its_write_grant_by_withdrawing_it() {
        let (_lock, dir, _env) = fresh_fleet();
        let name = crate::util::Name::new("web-main").unwrap();
        std::fs::create_dir_all(dir.join("home/boxes/web-main/inbox")).unwrap();
        let asked = asked_by("web-main", "w-22222222", "acme/thing", "pending");
        decide(&asked, true, Some(24)).expect("granted");
        let denied = asked_by("web-main", "w-33333333", "acme/other", "pending");
        decide(&denied, false, None).expect("denied");
        assert_eq!(grants().len(), 1, "the premise: a grant");

        withdrawal("web-main", "x-22222222", &asked.id);
        withdrawal("web-main", "x-33333333", &denied.id);
        crate::inbox::copy_box(&name).expect("copied");
        assert!(grants().is_empty(), "the grant outlived its withdrawal");
        let state = |id: &str| {
            recorded_answers(&name)
                .into_iter()
                .find(|(a, _)| a.request == id)
                .map(|(a, _)| a.state)
        };
        assert_eq!(state(&asked.id).as_deref(), Some("revoked"));
        assert_eq!(state(&denied.id).as_deref(), Some("denied"));
        let refused: Vec<(String, String)> = crate::outbox::refused("web-main")
            .into_iter()
            .map(|(id, r, _)| (id, r.why))
            .collect();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0].0, "x-33333333");
        assert!(refused[0].1.contains("was already denied"), "{refused:?}");

        withdrawal("web-main", "x-44444444", &asked.id);
        crate::inbox::copy_box(&name).expect("copied");
        let why = crate::outbox::refused("web-main")
            .into_iter()
            .find(|(id, _, _)| id == "x-44444444")
            .map(|(_, r, _)| r.why)
            .expect("a second withdrawal is refused");
        assert!(why.contains("already taken back"), "{why}");
    }

    /// **A grant the box gave back says so; one the owner took back does not** (one-outbox.md §2.7).
    ///
    /// Both read `revoked`. The box's own give-back tells its agent only what it did, so its
    /// answer names the withdrawal in `by`, and the box's `mailbox.sh` leaves it out of the mail;
    /// the owner's Revoke is news, and carries no `by`. Read from the box's inbox, as the hooks read
    /// it, and from `recorded_answers`, which puts a lost answer back: a `by` only the first write
    /// carried would turn the give-back into the owner's revoke the first time the answer is lost.
    ///
    /// What would make it fail: `judge` revoking without naming the withdrawal (`revoke` in place of
    /// `revoke_as`), `record_revoked` dropping `by`, or `recorded_answers` not reading it back.
    #[test]
    fn a_grant_the_box_gave_back_names_its_withdrawal_and_the_owners_revoke_does_not() {
        let (_lock, dir, _env) = fresh_fleet();
        let name = crate::util::Name::new("web-main").unwrap();
        let inbox = dir.join("home/boxes/web-main/inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        let given_back = asked_by("web-main", "w-55555555", "acme/thing", "pending");
        decide(&given_back, true, Some(24)).expect("granted");
        let taken = asked_by("web-main", "w-66666666", "acme/other", "pending");
        decide(&taken, true, Some(24)).expect("granted");

        withdrawal("web-main", "x-55555555", &given_back.id);
        crate::inbox::copy_box(&name).expect("copied");
        super::super::revoke("web-main", "acme/other").expect("revoked by the owner");

        let told = || -> Vec<(String, String, Option<String>)> {
            let mut out: Vec<_> = std::fs::read_dir(&inbox)
                .unwrap()
                .flatten()
                .filter_map(|f| {
                    let m: serde_json::Value =
                        serde_json::from_str(&std::fs::read_to_string(f.path()).ok()?).ok()?;
                    serde_json::from_value::<crate::mailbox::Answers>(m["answers"].clone()).ok()
                })
                .filter(|a| a.queue == "write" && a.state == "revoked")
                .map(|a| (a.request, a.state, a.by))
                .collect();
            out.sort();
            out
        };
        let want = vec![
            (
                given_back.id.clone(),
                "revoked".to_string(),
                Some("x-55555555".to_string()),
            ),
            (taken.id.clone(), "revoked".to_string(), None),
        ];
        assert_eq!(told(), want, "as the box's inbox has them");
        let file = inbox.join(format!("answer.write.{}.revoked.json", given_back.id));
        let m: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        assert_eq!(
            m["body"],
            "write request w-55555555, revoked by x-55555555: your withdrawal gave its grant back"
        );
        let mut recorded: Vec<_> = recorded_answers(&name)
            .into_iter()
            .filter(|(a, _)| a.state == "revoked")
            .map(|(a, _)| (a.request, a.state, a.by))
            .collect();
        recorded.sort();
        assert_eq!(recorded, want, "as a lost answer would be written again");
    }

    /// The fleet of 2026-11-13: no GitHub App, and no stored token covering the repository a box
    /// asked for. Pins only the paths, unlike [`fresh_fleet`], which stores tokens.
    fn fleet_with_no_way_to_mint() -> (
        crate::testutil::EnvGuard,
        crate::testutil::TempDir,
        crate::testutil::EnvPins,
    ) {
        let lock = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", dir.join("home"));
        env.set("SKEIN_FLEET_ROOT", dir.join("fleet"));
        std::fs::create_dir_all(dir.join("home/boxes/web-main/inbox")).unwrap();
        web_main_has_an_identity();
        (lock, dir, env)
    }

    /// **Approving what nothing can mint a token for is refused, and the request stays waiting**:
    /// no grant recorded, no answer filed, nothing in the box's inbox. Deny still works. A stored
    /// token covering the repository, or a configured App, lets the approval through, with no
    /// network call.
    #[test]
    fn a_grant_no_credential_could_serve_is_refused_and_the_request_keeps_waiting() {
        let (_lock, dir, _env) = fleet_with_no_way_to_mint();
        let _crossing = crate::place::seam::expecting(&[]);
        let asked = asked_by("web-main", "20261113-100505-1", "acme/thing", "pending");

        let refused = decide(&asked, true, Some(24));
        assert_eq!(
            refused,
            Err("No write token can be made for acme/thing: Personal has no token ticked for it, and \
                 no GitHub App. Tick acme/thing on a token of the identity that acts for it, or add \
                 one, under Settings → GitHub identities, then grant this."
                .to_string())
        );
        assert!(grants().is_empty(), "a grant was recorded: {:?}", grants());
        let path = decision_path(&asked.box_name, &asked.id).unwrap();
        assert!(!path.exists(), "an answer was recorded for a refused grant");
        let inbox = dir.join("home/boxes/web-main/inbox");
        assert_eq!(
            std::fs::read_dir(&inbox).unwrap().count(),
            0,
            "the box was told"
        );

        let other = asked_by("web-main", "20261113-100505-2", "acme/thing", "pending");
        let denied = decide(&other, false, None).expect("deny still works");
        assert_eq!(denied.state, "denied");

        // A configured App counts as "may work": its id and a key file, and nothing asked of GitHub.
        // It acts for the identity holding it, which here is the box's own.
        let key = dir.join("home/app.pem");
        std::fs::write(&key, "not read by this check").unwrap();
        std::fs::write(
            dir.join("home/config.json"),
            serde_json::json!({ "github_app_id": "123", "github_app_key": key }).to_string(),
        )
        .unwrap();
        crate::gitgate::update_identities(|ids| {
            ids.identities[0]
                .credentials
                .push(crate::gitgate::WriteCredential {
                    id: crate::gitgate::APP_CREDENTIAL_ID.into(),
                    label: "GitHub App 123".into(),
                    kind: crate::gitgate::CredentialKind::App,
                    ..Default::default()
                });
            Ok(())
        })
        .unwrap();
        decide(&asked, true, Some(24)).expect("an App is configured");
        assert_eq!(grants().len(), 1);
    }

    /// **A waiting request says why it cannot be granted yet, and a live grant with no token
    /// says so**, in the host's words and whatever the box wrote in that field. A stored token
    /// clears the first; the reason the refresher left beside the box's tokens is the second's.
    #[test]
    fn the_listing_says_why_a_request_cannot_be_granted_and_why_a_grant_has_no_token() {
        let (_lock, _dir, _env) = fleet_with_no_way_to_mint();
        let now = chrono::Utc::now();
        let mut asked = asked_by("web-main", "20261113-100505-3", "acme/thing", "pending");
        asked.blocked = "whatever the box says".into();

        let shown = with_blocker(asked.clone(), Some(&grants()), now);
        assert_eq!(
            shown.blocked,
            "No write token can be made for acme/thing: Personal has no token ticked for it, and \
             no GitHub App. Tick acme/thing on a token of the identity that acts for it, or add \
             one, under Settings → GitHub identities, then grant this."
        );

        // The same refusal in parts, for /next's Inbox, which names its own next step
        // (SKEIN-1706). Fails if the parts drop the reason, keep the old page's Settings path, or
        // call a missing credential an identity's refusal.
        assert_eq!(
            shown.refusal,
            Some(GrantRefusal {
                by: "credential".into(),
                says: "No write token can be made for acme/thing: Personal has no token ticked \
                       for it, and no GitHub App."
                    .into(),
            })
        );

        tokens_for(&["acme/thing"]);
        let cleared = with_blocker(asked.clone(), Some(&grants()), now);
        assert_eq!(cleared.blocked, "");
        assert_eq!(
            cleared.refusal, None,
            "a grant that may be served has no refusal"
        );

        // Granted, live, and the refresher could not mint: its reason is what the row says.
        record(&asked, Some(24)).unwrap();
        let reason = std::path::PathBuf::from(token_reason_file(
            &crate::util::Name::new("web-main").unwrap(),
            "acme/thing",
        ));
        std::fs::create_dir_all(reason.parent().unwrap()).unwrap();
        std::fs::write(&reason, "the App is not installed on acme/thing\n").unwrap();
        let granted = Request {
            state: "granted".into(),
            ..asked.clone()
        };
        let shown = with_blocker(granted.clone(), Some(&grants()), now);
        assert_eq!(shown.blocked, "", "a granted row's words are in `access`");
        assert_eq!(
            shown.access.unwrap().says,
            "Granted, but no token can be made for acme/thing: the App is not installed on \
             acme/thing. Tick acme/thing on a token of the identity that acts for it, or add one, \
             under Settings → GitHub identities."
        );
        std::fs::remove_file(&reason).unwrap();
        // With no reason and no token, it is waiting: never "granted".
        let shown = with_blocker(granted, Some(&grants()), now);
        assert_eq!(shown.access.unwrap().status, "waiting");
    }

    /// **A box of a repository that lives only on this machine is refused by identity, not by
    /// credential** (SKEIN-1706): it has no GitHub identity to act as, so the listing says so and
    /// says it as `identity`, which tells a page not to offer "add a token" as the fix. A stored
    /// token for the target changes nothing.
    ///
    /// Fails if `grant_identity` stops refusing a box with no GitHub repository, or if the refusal
    /// is reported as `credential`.
    #[test]
    fn a_machine_only_box_is_refused_by_identity_whatever_tokens_exist() {
        let (_lock, dir, _env) = fleet_with_no_way_to_mint();
        let mut repos = crate::repos::load_repos().unwrap();
        repos.push(crate::repos::Repo {
            id: "notes".into(),
            source: dir.join("notes-on-disk").display().to_string(),
            ..Default::default()
        });
        crate::repos::save_repos(&repos).unwrap();
        tokens_for(&["acme/thing"]);
        let asked = asked_by("notes-main", "20261113-100505-9", "acme/thing", "pending");

        let shown = with_blocker(asked, Some(&grants()), chrono::Utc::now());
        let says =
            "notes-main cannot be given write access to acme/thing: notes-main belongs to no \
                    GitHub repository, so it has no GitHub identity to act as.";
        assert_eq!(shown.blocked, says);
        assert_eq!(
            shown.refusal,
            Some(GrantRefusal {
                by: "identity".into(),
                says: says.into(),
            })
        );
    }

    /// **A box whose own repository has no identity yet is refused as `unassigned`, and told where
    /// to choose one** (SKEIN-1717): choosing an identity for its repository is the fix, so a page
    /// offers that, and the reason in parts names no page, which the page says in its own words.
    ///
    /// Fails if the refusal is reported as `identity` (a page then says only Deny is left), if the
    /// parts carry a Settings path, or if the whole sentence names the old page's repository card.
    #[test]
    fn a_box_whose_repo_has_no_identity_is_refused_as_unassigned() {
        let (_lock, _dir, _env) = fleet_with_no_way_to_mint();
        let mut repos = crate::repos::load_repos().unwrap();
        repos.retain(|r| r.id != "web");
        repos.push(crate::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            ..Default::default()
        });
        crate::repos::save_repos(&repos).unwrap();
        tokens_for(&["acme/thing"]);
        let asked = asked_by("web-main", "20261113-100505-8", "acme/thing", "pending");

        let shown = with_blocker(asked, Some(&grants()), chrono::Utc::now());
        let says = "web-main cannot be given write access to acme/thing: web-main's own \
                    repository acme/web has no GitHub identity, so its boxes have no GitHub \
                    access until one is chosen for it.";
        assert_eq!(
            shown.refusal,
            Some(GrantRefusal {
                by: "unassigned".into(),
                says: says.into(),
            })
        );
        assert_eq!(
            shown.blocked,
            format!(
                "{says} Choose one in the Identity column beside acme/web, under Settings → GitHub \
                 identities, then grant this."
            )
        );
    }

    /// **Each fact the status is derived from reaches it**, through the listing's own reads rather
    /// than a record built by hand.
    #[test]
    fn a_granted_row_is_derived_from_the_token_the_scope_and_the_grants_file() {
        use std::os::unix::fs::PermissionsExt;
        let (_lock, dir, _env) = fleet_with_no_way_to_mint();
        let home = dir.join("home");
        let now = chrono::Utc::now();
        tokens_for(&["acme/thing"]);
        let asked = asked_by("web-main", "20261113-100505-3", "acme/thing", "pending");
        record(&asked, Some(24)).unwrap();
        let granted = Request {
            state: "granted".into(),
            ..asked
        };
        let status = |on_record: Option<&[Grant]>| {
            with_blocker(granted.clone(), on_record, now)
                .access
                .unwrap()
                .status
        };

        let token = std::path::PathBuf::from(token_file(
            &crate::util::Name::new("web-main").unwrap(),
            "acme/thing",
        ));
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::write(&token, "fixture-value").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        // Fails if `shown_access` looks anywhere but the box's own token file.
        assert_eq!(status(Some(&grants())), "granted");

        // Fails if `shown_access` drops what GitHub said about the stored token.
        let pats = crate::state::home::identities(&home);
        let kept = std::fs::read_to_string(&pats).unwrap();
        let mut described: serde_json::Value = serde_json::from_str(&kept).unwrap();
        described["identities"][0]["credentials"][0]["turned_down"] = "401 Bad credentials".into();
        std::fs::write(&pats, described.to_string()).unwrap();
        assert_eq!(status(Some(&grants())), "token_refused");
        std::fs::write(&pats, kept).unwrap();

        // Fails if a grants file skein cannot read is read as "withdrawn".
        std::fs::write(grants_path(), "not json").unwrap();
        assert_eq!(status(grants_on_record().as_deref()), "unknown");
    }

    /// **A request only a Deny could end is closed by itself, and its box told why**: one taken
    /// before its machine-only repo lost its identity stops waiting, once, and one a GitHub repo's
    /// box filed goes on waiting for the owner.
    ///
    /// What fails it: `close_unanswerable` closing nothing, or closing `web-main`'s; `told` leaving
    /// the reason out; `recorded_answers` not reading `refused` (the inbox would go back to
    /// `received`); or `settled` not (the box's file would stay for ever).
    #[test]
    fn a_waiting_request_from_a_machine_only_repo_is_closed_with_the_reason() {
        let (_lock, _home, _env) = fresh_home();
        web_main_has_an_identity();
        tokens_for(&["acme/thing"]);
        let mut repos = crate::repos::load_repos().unwrap();
        repos.push(crate::repos::Repo {
            id: "notes".into(),
            machine_only: true,
            identity: repos[0].identity.clone(),
            ..Default::default()
        });
        crate::repos::save_repos(&repos).unwrap();
        for (id, b) in [("w-0000aaa1", "notes-main"), ("w-0000aaa2", "web-main")] {
            filed(&Request {
                id: id.into(),
                box_name: b.into(),
                repo: "acme/thing".into(),
                reason: "a fix".into(),
                asked: "2026-12-22T06:00:00Z".into(),
                ..Default::default()
            });
        }
        assert_eq!(close_unanswerable(), Vec::<String>::new());
        let waiting = || {
            decided_over(queued())
                .into_iter()
                .filter(|r| r.is_pending())
                .map(|r| r.box_name)
                .collect::<Vec<_>>()
        };
        assert_eq!(waiting().len(), 2);

        set_local_identity("notes", Some(""), None).unwrap();
        let said = close_unanswerable();
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(waiting(), ["web-main"]);
        assert_eq!(close_unanswerable(), Vec::<String>::new(), "closed twice");

        let why = "notes-main cannot have it: its repo notes lives only on this machine and has \
                   no GitHub identity, so its boxes get no GitHub access. Only the owner can \
                   change that, by giving it one in the GitHub identity row on its page";
        let name = crate::util::Name::new("notes-main").unwrap();
        let (told, _) = recorded_answers(&name).pop().expect("the box is told");
        assert_eq!(
            (told.state.as_str(), told.why.as_deref()),
            ("refused", Some(why))
        );
        assert_eq!(
            crate::request::sentence(&told),
            format!("write request w-0000aaa1, refused: {why}")
        );
        let copy = crate::outbox::copied("notes-main").pop().unwrap();
        assert!(settled("notes-main", &copy.envelope).is_some());
    }

    /// **A visiting box is refused write access in words of its own**, with no page to look for:
    /// its repository has none here.
    ///
    /// What fails it: `judge` taking the ask, or `local_without_identity` without its visiting arm
    /// (the box would be sent to a page that does not exist).
    #[test]
    fn a_visiting_box_that_asks_for_write_access_is_told_it_is_visiting() {
        let (_lock, home, _env) = fresh_home();
        let v = crate::repos::visiting::ensure(&home, "F1EE7-abcdef", "m3-max", "web", "web-main")
            .unwrap();
        let text = serde_json::json!({
            "schema": 1, "id": "w-0000bbb1", "kind": "write", "at": "2026-12-22T06:00:00Z",
            "body": { "repo": "acme/web", "reason": "a fix" },
        });
        let ask = crate::outbox::read_envelope("w-0000bbb1", &text.to_string()).unwrap();
        let refused = judge(&v.box_name, &ask).expect_err("a visiting box's ask was taken");
        assert_eq!(refused.queue, KIND);
        assert_eq!(
            refused.why,
            format!(
                "{} cannot have it: it is visiting from another machine, and a visiting box gets \
                 no GitHub access here",
                v.box_name
            )
        );
    }
}
