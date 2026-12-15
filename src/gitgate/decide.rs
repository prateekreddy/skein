//! Where requests and decisions live on disk, listing what is pending, and answering one —
//! once, where the box cannot take the answer back.

use super::*;

// ───────────────────────────── where things live ─────────────────────────────

/// The request queue, **inside the sandbox**: boxes must be able to write it, so it cannot be on the
/// host. Same reasoning as [`crate::substrate::substrate_dir`], and beside it for the same reason.
pub fn gitgate_dir() -> String {
    format!("{}/.skein/gitgate", crate::fleet::fleet_root())
}

/// The queue root, and **one directory below it is a box's identity**.
///
/// A request lives at `requests/<box>/<id>.json`. The launcher creates that directory outside the
/// box's mount namespace and binds it — alone — read-write into that box, so the path a request was
/// read from is the one thing about it no box chose. Everything else, the `box` field included, is
/// a value the requester wrote, which is why [`list`] overwrites that field from the path.
///
/// **This queue is where getting it wrong costs the most.** [`decide`] builds the grant from the
/// request's box as well as its repo, and [`refresh_tokens`] writes the minted installation token
/// into the box the grant names — so a box able to file under another box's name could have a live
/// GitHub write token placed in a box of its choosing, off one approval a person read as somebody
/// else's ask. Architecture §8.4 orders the three steps for exactly this: bind the artifact, make
/// the request path per box, *then* unmask the queue.
fn requests_dir() -> String {
    format!("{}/requests", gitgate_dir())
}

/// One box's drop-box in that queue, for the same reason as
/// [`crate::substrate::box_requests_dir`]: the directory outlives the box that asked through it,
/// and whatever removes it has to address it by the spelling that reads it (SKEIN-736).
pub(crate) fn box_requests_dir(box_name: &str) -> String {
    format!("{}/{box_name}", requests_dir())
}

/// The grant record, on the **host**, beside `repos.json`.
///
/// Not in the fleet root with the queue: the fleet root dies with the sandbox, and a grant that
/// vanished on rebuild would have every box asking again for access its owner already approved.
/// The queue is in the sandbox because boxes write it; the record is not, because only the host does.
pub(super) fn grants_path() -> std::path::PathBuf {
    crate::config::skein_home().join("git-grants.json")
}

/// The standing grants for a pair of repositories ([`PairGrant`]), on the host beside
/// [`grants_path`] and for its reasons.
pub(super) fn pairs_path() -> std::path::PathBuf {
    crate::config::skein_home().join("git-pair-grants.json")
}

/// Where the fleet owner's answer to one request is kept: on the **host**, one file per request,
/// under the box that asked (SKEIN-940).
///
/// The queue says what was ASKED and this says what was DECIDED, and the two are kept apart because
/// only one of them is a box's to write. The queue file is bound read-write into the asking box,
/// so its `state` is that box's word like every other field in it — and it used to be the only
/// record a denial ever had, and the only thing the cockpit read to decide whether to offer Grant.
/// A box that wrote `"state": "granted"` into its own ask was shown as answered, with nothing to
/// press, and its owner was never asked. [`grants_path`] could not stand in for this: it is keyed
/// by box and repository rather than by request, and it holds approvals only.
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
        crate::config::skein_home()
            .join("gitgate")
            .join(box_name)
            .join(format!("{id}.json"))
    })
}

/// The ids of every request of this box's that the owner granted for `repo`, from the host's own
/// decision records ([`decision_path`]), never from the box's queue.
///
/// What [`revoke`] answers. A grant is kept per box and repository, not per request, so the grant
/// it takes away is the one every granted request for that pair is reading as `granted`; each gets
/// its `revoked`. Oldest first, by the id, which starts with when it was asked.
pub(super) fn granted_request_ids(box_name: &str, repo: &str) -> Vec<String> {
    if !crate::util::valid_name(box_name) {
        return Vec::new();
    }
    let dir = crate::config::skein_home().join("gitgate").join(box_name);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            crate::util::read_json_or_why::<Request>(&e.path())
                .ok()
                .flatten()
        })
        .filter(|d| d.state == "granted" && same_repo(&d.repo, repo))
        .filter(|d| decision_path(box_name, &d.id).is_some())
        .map(|d| d.id)
        .collect();
    ids.sort();
    ids.dedup();
    ids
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
    crate::state::access::tokens_dir(std::path::Path::new(&crate::fleet::box_state(box_name)))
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

// ───────────────────────────── the queue ─────────────────────────────

/// Parse a JSON array of requests, the shape `boxfile::drop_box_objects` reads the queue into.
///
/// Malformed entries are dropped rather than failing the read: one unparseable file — a box writing
/// a request while this runs — must not blank the cockpit's whole list.
pub fn parse_requests(json: &str) -> Vec<Request> {
    requests_from(serde_json::from_str::<Vec<serde_json::Value>>(json).unwrap_or_default())
}

/// [`parse_requests`], over values already parsed.
fn requests_from(values: Vec<serde_json::Value>) -> Vec<Request> {
    let mut out: Vec<Request> = values
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Request>(v).ok())
        .filter(|r: &Request| !r.id.is_empty())
        .collect();
    out.sort_by(|a, b| a.asked.cmp(&b.asked).then(a.id.cmp(&b.id)));
    out
}

/// The requests the boxes have filed, **each stamped with the box whose directory it is in**.
///
/// This is the only thing that decides who a request is from, and on this queue that decides which
/// box a token lands in. The sibling is [`crate::substrate`]'s, deliberately the same — two queues,
/// one shape — and both read through `boxfile::drop_box`, so a link, a FIFO or an oversized file a
/// box puts in its drop-box is never read (SKEIN-1406).
///
/// The field is overwritten rather than compared, and a request found directly under the queue root
/// (from before the split) is stamped with the **empty** name: [`Request::problem`] already refuses
/// a box name that is not a name, so such a request is shown to its owner and cannot be acted on,
/// which is the honest answer when nothing can say any more which box wrote it.
fn queued() -> Vec<Request> {
    requests_from(crate::boxfile::drop_box_objects(
        std::path::Path::new(&requests_dir()),
        true,
    ))
}

/// Every access request the fleet knows about, oldest first.
pub fn list(sandbox: &str) -> Result<Vec<Request>, String> {
    crate::place::standing_in(sandbox)?;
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
/// it would fail before anyone presses it. A granted one carries [`shown_access`]: its `state` says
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
    r.access = (r.state == "granted").then(|| shown_access(&r.box_name, &r.repo, on_record, now));
    r
}

/// The host's answer wins over the box's copy of it, request by request (SKEIN-940).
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
                asked.repo = host.repo;
                asked.revoked = host.revoked;
                asked
            }
            None => undecided(asked),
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
    asked
}

/// The answer skein recorded for this request — with **"nobody has answered this" kept apart from
/// "skein cannot tell"**, the distinction [`decide`]'s guard turns on and the one
/// [`crate::substrate`]'s function of the same name keeps (SKEIN-418). `Ok(None)` is a request
/// nobody has answered, `Ok(Some(_))` is the answer, and `Err` is a record that is *there* and will
/// not read.
fn decision_or_why(box_name: &str, id: &str) -> Result<Option<Request>, String> {
    let path = decision_path(box_name, id).ok_or_else(|| format!("unusable request id {id:?}"))?;
    crate::util::read_json_or_why::<Request>(&path)
}

/// The answer skein recorded for this request, if there is one — **for the reader**, [`decided_over`].
/// An unreadable file reads as none, which puts the row back in front of its owner with a button on
/// it: the direction a person can see and fix, rather than a request silently counted as answered.
/// Pressing that button is [`decide`], which asks [`decision_or_why`] and refuses, so the unreadable
/// file costs a confusing row and never a second answer (SKEIN-1034).
fn decision(box_name: &str, id: &str) -> Option<Request> {
    decision_or_why(box_name, id).ok().flatten()
}

/// Record on this request's decision that its grant was taken back, now, unless it already says
/// so (SKEIN-1517). The decision itself is left as it was. [`super::grants::revoke`] calls this
/// before it tells the box, so the record says `revoked` before the inbox does.
///
/// Returns when the record says it was revoked, which the answer is stamped with. `at` is when,
/// or now: `crate::inbox::carry_old_revocations` passes the time of a revocation the box was told
/// before records carried one. The caller holds the box's inbox lock.
pub fn record_revoked(box_name: &str, id: &str, at: Option<&str>) -> Result<String, String> {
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
    done.revoked = at.map_or_else(|| chrono::Utc::now().to_rfc3339(), str::to_string);
    write_decision(&path, &done)?;
    Ok(done.revoked)
}

/// The answer this box's inbox should hold for each write request skein has decided, from the
/// records [`decide`] keeps, each with when it was decided or revoked (SKEIN-1517): `granted`,
/// `denied`, or `revoked` once [`record_revoked`] has stamped it. `crate::inbox` keeps the inbox
/// equal to these.
pub fn recorded_answers(box_name: &crate::util::Name) -> Vec<(crate::mailbox::Answers, String)> {
    crate::mailbox::records::<Request>("gitgate", box_name)
        .into_iter()
        .filter(|r| id_is_nameable(&r.id))
        .filter_map(|r| {
            let (state, when) = match r.state.as_str() {
                "granted" if !r.revoked.is_empty() => ("revoked", &r.revoked),
                "granted" => ("granted", &r.decided),
                "denied" => ("denied", &r.decided),
                _ => return None,
            };
            Some((
                crate::mailbox::answers_to("write", &r.id, state),
                crate::mailbox::stamp_of(when),
            ))
        })
        .collect()
}

fn write_decision(path: &std::path::Path, req: &Request) -> Result<(), String> {
    let dir = path.parent().ok_or("no decisions directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::to_vec_pretty(req).map_err(|e| e.to_string())?;
    crate::util::write_atomic(path, dir, &body)
}

/// The script that records a decision against a request.
///
/// Split out from [`decide`] so its shape can be asserted without a sandbox: this writes into a file
/// the box it belongs to can also write, so it must never shell a value in unquoted.
///
/// `box_name` is a path component now that the queue is per box, so it is quoted like the id and,
/// like the id, refused before it arrives — [`Request::problem`] already required it to be a name.
///
/// **It reads the request from its stdin, never from `$f`** (SKEIN-1406). `jq "$f"` follows a link
/// the box put there, and what it read would be written back into the box's own drop-box. The
/// caller reads the file with `boxfile::read_in` and feeds it in; the script only names `$f` to
/// replace it, and `mv` replaces a link rather than writing through it.
fn decision_script(box_name: &str, id: &str, state: &str) -> String {
    format!(
        "f={}/{}/{}.json; [ -f \"$f\" ] || {{ echo 'no such request' >&2; exit 1; }}; \
         t=$(mktemp \"$(dirname \"$f\")/.tmp.XXXXXX\") || exit 1; \
         jq --arg s {} --arg d \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\" \
            '.state=$s | .decided=$d' >\"$t\" \
           && mv -f \"$t\" \"$f\" || {{ rm -f \"$t\"; exit 1; }}",
        sh_quote(&requests_dir()),
        sh_quote(box_name),
        // Validated by the caller *and* quoted here, and the `.trim_matches('\'')` that used to sit
        // on this line took the quotes straight back off — so the comment claiming it was "quoted
        // anyway" described the opposite of what the code did, and the doc above promising never to
        // shell a value in unquoted was describing the one line that did. An id is a value a box
        // wrote, so `$(…)` in it ran the moment a person pressed approve or deny.
        //
        // Why the quoting is sound as written: `f=` takes one word, and shell concatenates
        // adjacent quoted and unquoted pieces into it. `'<dir>'/'<id>'.json` is therefore a single
        // word whose only unquoted parts are this module's own literals — a slash and `.json` —
        // while every byte either value contributed is inside single quotes, where nothing at all
        // is expanded. `sh_quote` is what makes that true of an id containing a quote of its own.
        sh_quote(id),
        sh_quote(state),
    )
}

/// Approve or deny a request. Approving records the grant host-side; the token that makes it usable
/// is minted by the refresher, so the cockpit answers immediately rather than waiting on GitHub.
/// Approve or deny **the request the approver was looking at**.
///
/// `rendered` rather than an id, and the difference is the whole of this fix. The queue lives in
/// the sandbox and every box can write it, so re-reading by id at click time grants whatever the
/// file says *then* — and the grant is built from the request's **box** as well as its repo, so the
/// swap is not merely "a different repository". It is *put a live installation token in a box of my
/// choosing*: the box field decides which box `refresh_tokens` writes the minted token into.
///
/// So box, repo and expiry all travel from the render. Nothing about the grant comes from a read
/// that happened after the person decided.
///
/// **A request is answered once** (SKEIN-1034), as [`crate::substrate`]'s are. A second answer used
/// to go straight through: a denial after a grant rewrote the row as denied while the grant it
/// never touched stayed live and the refresher kept minting its token, and a grant after a grant
/// quietly re-recorded it with a fresh expiry. Changing one's mind about an approval is
/// [`revoke`], which acts on the grant itself; a second answer here is refused, and so is one where
/// skein cannot read whether there was a first.
pub fn decide(
    sandbox: &str,
    rendered: &Request,
    approve: bool,
    hours: Option<i64>,
) -> Result<Request, String> {
    if let Some(why) = rendered.problem() {
        return Err(format!("refusing to act on this request: {why}"));
    }
    let path = decision_path(&rendered.box_name, &rendered.id).ok_or("unusable request id")?;
    match decision_or_why(&rendered.box_name, &rendered.id) {
        Ok(None) => {}
        Ok(Some(already)) => {
            return Err(format!(
                "request {} is already {} — a request is answered once; to take back a grant, \
                 revoke it",
                rendered.id, already.state
            ))
        }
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
                rendered.id
            ))
        }
    }
    // **Nothing is granted that cannot be given** (the live case of 2026-11-13). With no App and no
    // stored token covering the repository, [`refresh_tokens`] can only fail to mint, and that
    // failure reached nobody: the owner saw "granted", the box was told "granted", and git went on
    // saying it had no token. So the request stays waiting, nothing is recorded and no answer is
    // sent, and the refusal says what to store. A configured App counts as "may work" without
    // asking GitHub; whether it is installed there is the refresher's to find out and record.
    if approve {
        if let Some(why) = grant_refusal(&rendered.box_name, &rendered.repo) {
            return Err(why);
        }
    }
    let state = if approve { "granted" } else { "denied" };
    // The grant first, because it is what skein acts on: an answer recorded as granted with no
    // grant behind it would be a row telling its owner something that is not true.
    if approve {
        record(rendered, hours)?;
    }
    let mut done = rendered.clone();
    done.state = state.into();
    done.decided = chrono::Utc::now().to_rfc3339();
    // The answer, where [`list`] reads it and no box can write it (SKEIN-940). A denial had no
    // record anywhere else. The record and its answer under the box's inbox lock
    // (`mailbox::with_inbox_lock`).
    crate::mailbox::with_inbox_lock(&rendered.box_name, || {
        write_decision(&path, &done).map_err(|e| {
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
        // The answer the box can believe (SKEIN-1142): one message in its own read-only inbox, after
        // the record above and never instead of it. Best-effort, because the decision is made and
        // recorded either way; a lost answer leaves the request reading as waiting in the box, which
        // is the direction that is not a lie.
        if let Err(e) = crate::mailbox::send_answer(
            &rendered.box_name,
            "write",
            &rendered.id,
            if approve { "granted" } else { "denied" },
            None,
            &done.decided,
        ) {
            eprintln!(
                "skein: the answer to write request {} did not reach {}'s inbox: {e}",
                rendered.id, rendered.box_name
            );
        }
        Ok(())
    })?;
    // Courtesy only, and it must stay that way: the box reads its own file to learn what happened,
    // and skein never reads that answer back — [`list`] takes the state from the record above.
    // Best-effort, because a box that deletes its request has changed nothing that matters.
    courtesy(sandbox, &rendered.box_name, &rendered.id, state);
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
/// stands and only the next box's ask will not be answered for it.
pub fn decide_for_pair(sandbox: &str, rendered: &Request) -> Result<Request, String> {
    let from = box_repo_slug(&rendered.box_name);
    if from.is_empty() {
        return Err(format!(
            "{} has no GitHub repository of its own, so there is no pair of repositories to allow. \
             Grant it for this box instead.",
            rendered.box_name
        ));
    }
    let done = decide(sandbox, rendered, true, None)?;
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
/// repository has a pair to the repository it asks for is granted it, with no expiry, through
/// [`decide`] — so it is told `granted` in its inbox and its token is placed as for any grant. What
/// was granted, one line each, for the log; the boxes that were, for the token refresher.
///
/// Reads the queue and the host's answers off the host, as [`list`] does, without the sandbox. A
/// request [`decide`] refuses — one with nothing to grant it with — stays waiting, with the reason
/// on its row, and is tried again at the next pass. Nothing is read from the request but the
/// repository it asks for: the box is the drop-box it was found in, and its repository the
/// registry's.
pub fn answer_by_pairs(sandbox: &str) -> Vec<(String, String)> {
    let pairs = pair_grants();
    if pairs.is_empty() {
        return Vec::new();
    }
    decided_over(queued())
        .into_iter()
        .filter(|r| r.is_pending() && r.problem().is_none())
        .filter_map(|r| {
            let from = box_repo_slug(&r.box_name);
            let pair = pairs.iter().find(|p| pair_covers(p, &from, &r.repo))?;
            let shown = Request {
                id: r.id.clone(),
                box_name: r.box_name.clone(),
                repo: r.repo.clone(),
                state: "pending".into(),
                ..Default::default()
            };
            decide(sandbox, &shown, true, None).ok()?;
            Some((
                r.box_name.clone(),
                format!(
                    "{} may push to {}: you allowed every box of {} to",
                    r.box_name, r.repo, pair.from
                ),
            ))
        })
        .collect()
}

/// Write the answer back into the box's own copy of its request: [`decision_script`], with the
/// request it rewrites on its stdin. Best-effort, like the write itself.
///
/// The request is read here, by `boxfile::read_in`'s rules, and the script never opens it by name:
/// a box that swapped its request for a link after it was listed would otherwise have the link's
/// target read and written back into its own drop-box (SKEIN-1406). A file that will not read that
/// way — a link, a FIFO, over the cap, gone — gets no courtesy copy.
fn courtesy(sandbox: &str, box_name: &str, id: &str, state: &str) {
    if let Ok(own) = crate::boxfile::read_in(
        std::path::Path::new(&box_requests_dir(box_name)),
        &format!("{id}.json"),
        crate::boxfile::DROP_BOX_CAP,
    ) {
        let _ = crate::place::own_sandbox(sandbox).attempt(
            &decision_script(box_name, id, state),
            own.as_bytes(),
            Duration::from_secs(30),
        );
    }
}

/// Every write request the fleet has been asked for, for the cockpit.
///
/// An unreachable sandbox reads as an empty queue rather than an error: this is polled beside the
/// board, and a fleet that is down should not paint this panel red about GitHub.
pub fn fleet_requests() -> Vec<Request> {
    list(&crate::place::fleet_sandbox()).unwrap_or_default()
}

/// Approve or deny a request. `hours` is `None` for a grant that never expires.
pub fn fleet_decide(
    rendered: &Request,
    approve: bool,
    hours: Option<i64>,
) -> Result<Request, String> {
    decide(&crate::place::fleet_sandbox(), rendered, approve, hours)
}

/// [`decide_for_pair`] in the fleet's sandbox.
pub fn fleet_decide_for_pair(rendered: &Request) -> Result<Request, String> {
    decide_for_pair(&crate::place::fleet_sandbox(), rendered)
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
        std::fs::create_dir_all(home.join("boxes/other-box/inbox")).unwrap();
        std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();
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
            decide("no-such-sandbox", &rendered, approve, Some(24)).expect("decided");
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
                format!("write request {id}, {word}")
            );
            assert_eq!(
                m["answers"],
                serde_json::json!({"schema": 1, "request": id, "queue": "write", "state": word}),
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
        std::fs::create_dir_all(home.join("boxes/other-box/inbox")).unwrap();
        std::fs::create_dir_all(home.join("boxes/web-main/inbox")).unwrap();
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
            decide("no-such-sandbox", &rendered, approve, Some(24)).expect("decided");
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
                "write request 20260924-120000-1, revoked".to_string(),
            ),
            (
                "web-main".to_string(),
                "write request 20260924-120000-2, revoked".to_string(),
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
            let dir = std::path::PathBuf::from(box_requests_dir(box_name));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::create_dir_all(home.join(format!("boxes/{box_name}/inbox"))).unwrap();
            let r = Request {
                id: id.into(),
                box_name: box_name.into(),
                repo: repo.into(),
                asked: "2026-12-11T10:00:00Z".into(),
                state: "pending".into(),
                ..Default::default()
            };
            std::fs::write(
                dir.join(format!("{id}.json")),
                serde_json::to_string(&r).unwrap(),
            )
            .unwrap();
            r
        };

        let first = ask("web-main", "20261211-100000-1", "acme/docs");
        let done = decide_for_pair("no-such-sandbox", &first).expect("granted for the pair");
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
        let granted = answer_by_pairs("no-such-sandbox");
        assert_eq!(
            granted.iter().map(|(b, _)| b.as_str()).collect::<Vec<_>>(),
            ["web-two"],
            "{granted:?}"
        );
        assert_eq!(
            granted[0].1,
            "web-two may push to acme/docs: you allowed every box of acme/web to"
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
            [r#"write request 20261211-100100-2, granted | "write" "20261211-100100-2" "granted""#]
        );
        assert!(
            answer_by_pairs("no-such-sandbox").is_empty(),
            "answered twice"
        );

        revoke("web-two", "acme/docs").expect("revoked");
        assert!(pair_grants().is_empty(), "the pair outlived a revoke");
        ask("web-two", "20261211-100200-5", "acme/docs");
        assert!(answer_by_pairs("no-such-sandbox").is_empty());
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
        let why = decide_for_pair("no-such-sandbox", &rendered).expect_err("a pair from nowhere");
        assert!(why.contains("no GitHub repository of its own"), "{why}");
        assert!(pair_grants().is_empty() && grants().is_empty());
        assert!(decision_path("loose-main", "20261211-100000-1").is_some_and(|p| !p.exists()));
    }

    fn inbox_messages(home: &std::path::Path) -> Vec<(String, serde_json::Value)> {
        let mut out: Vec<(String, String, serde_json::Value)> = Vec::new();
        let Ok(boxes) = std::fs::read_dir(home.join("boxes")) else {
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
        // The box's drop-box, holding what it filed.
        let file = |r: &Request| {
            let dir = std::path::PathBuf::from(box_requests_dir("worker"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!("{}.json", r.id)),
                serde_json::to_vec(r).unwrap(),
            )
            .unwrap();
        };

        let old = ask("20261115-100000-1");
        file(&old);
        decide("no-such-sandbox", &old, true, Some(24)).expect("the first grant");
        // The grant runs out: its expiry moved to an hour ago in the record itself, which is what
        // 24 hours passing leaves behind, and the refresher takes the token away. Not through
        // `record`, so that `record` replacing the ended grant is asserted below, not assumed here.
        crate::util::update_json(&grants_path(), |all: &mut Vec<Grant>| {
            for g in all.iter_mut() {
                g.expires = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
            }
            Ok(())
        })
        .unwrap();
        crate::gitgate::refresh_tokens("worker");
        assert!(!token(), "the fixture's grant did not end");
        assert!(
            decide("no-such-sandbox", &old, true, Some(24)).is_err(),
            "the old request is still answered once"
        );

        let fresh = ask("20261117-090000-2");
        file(&fresh);
        let rows = decided_over(queued());
        let state = |id: &str| {
            rows.iter()
                .find(|r| r.id == id)
                .map(|r| r.state.clone())
                .unwrap_or_default()
        };
        assert_eq!(state(&old.id), "granted", "{rows:?}");
        assert_eq!(state(&fresh.id), "pending", "{rows:?}");

        decide("no-such-sandbox", &fresh, true, Some(24))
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
        // `decide` addresses the box's copy of the request through `requests_dir()`, which reads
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
        // No sandbox, so the courtesy write-back into the box's file fails and is ignored — which
        // is the point: nothing about the grant depends on that file.
        let done = decide("no-such-sandbox", &rendered, true, Some(24)).expect("granted");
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
        // And `$SKEIN_HOME`, which this test did not put back until SKEIN-693: the env lock
        // serialises the tests that take it and restores nothing, so a home left set is the next
        // test's store — this temp directory, read after it has been deleted, by a test that
        // pinned none of its own. REMOVED rather than restored to whatever the process started
        // with, and that is the direction to err in: `config::skein_home` refuses an unset home in
        // a test process (SKEIN-626), so an unpinned reader after this fails loudly, while a
        // restored outer value would quietly send it at the owner's real `~/.skein`.
        std::env::remove_var("SKEIN_HOME");
    }

    #[test]
    fn one_unparseable_request_does_not_hide_the_others() {
        let json = r#"[{"id":"a","box":"x","repo":"o/r","asked":"2026-01-01"},
                       {"box":"x"},
                       "not an object",
                       {"id":"b","box":"y","repo":"o/s","asked":"2026-01-02"}]"#;
        let got = parse_requests(json);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].id, "a", "oldest first");
    }

    /// **Who a request is from is the directory it is in, and on this queue that is which box a
    /// token lands in.**
    ///
    /// [`decide`] builds the grant from the request's box as well as its repo, and
    /// [`refresh_tokens`] writes the minted installation token into the box the grant names. While
    /// the queue was one shared read-write directory, the `box` field was whatever the requester
    /// typed into its own file — so an approval a person read as one box's ask put a live GitHub
    /// write token in another's. This runs [`queued`] over a real tree: the first request lies
    /// in its file and must come back attributed to the directory it was found in.
    ///
    /// The last case is a request from before the split. It comes back with no box, and
    /// [`Request::problem`] refuses it — shown, so its owner sees an ask exists, and unactionable,
    /// because nothing can say now which box would receive the token.
    #[test]
    fn the_box_a_request_is_from_is_the_directory_it_is_in() {
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &*root);
        let queue = std::path::Path::new(&requests_dir()).to_path_buf();
        for (dir, name, body) in [
            (
                queue.join("web-main"),
                "a.json",
                r#"{"id":"a","box":"api","repo":"o/r","asked":"2026-01-01"}"#,
            ),
            (
                queue.join("api"),
                "b.json",
                r#"{"id":"b","box":"api","repo":"o/s","asked":"2026-01-02"}"#,
            ),
            (
                queue.clone(),
                "c.json",
                r#"{"id":"c","box":"web-main","repo":"o/t","asked":"2026-01-03"}"#,
            ),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), body).unwrap();
        }
        std::fs::write(queue.join("web-main/arr.json"), "[1,2]").unwrap();

        let got = queued();
        let by = |id: &str| {
            got.iter()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("no request {id} in {got:?}"))
                .clone()
        };
        assert_eq!(got.len(), 3, "one request per readable file: {got:?}");
        assert_eq!(
            by("a").box_name,
            "web-main",
            "the request said `api` and was found in `web-main`; a grant is built from this name"
        );
        assert_eq!(by("b").box_name, "api");
        assert_eq!(
            by("c").box_name,
            "",
            "a request from before the split has no directory to be attributed by"
        );
        assert!(
            by("c").problem().is_some(),
            "an unattributable request must not be grantable"
        );
        assert!(by("a").problem().is_none(), "{:?}", by("a").problem());
        // Put back, because the env lock serialises the tests that take it and does not
        // restore what one of them changed: a `$SKEIN_FLEET_ROOT` left set makes every
        // later test that reads the DEFAULT read this one's temp directory instead.
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    #[test]
    fn a_decision_never_splices_a_value_into_the_script_unquoted() {
        // Building the script reads `$SKEIN_FLEET_ROOT` through `requests_dir()`; the fixture
        // keeps that off the `/boxes` default without changing anything asserted below.
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &*root);
        let s = decision_script("web-main", "20260813-1-1", "granted");
        assert!(s.contains("--arg s 'granted'"), "{s}");
        assert!(
            s.contains("mv -f"),
            "the request is replaced atomically: {s}"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// The field that actually carries a stranger's bytes reaches the shell inside quotes.
    ///
    /// Named for the **id**, and that is the whole point of it existing beside the test above.
    /// That one is called "never splices a value in unquoted" and asserts it of `state` — which
    /// this module chooses between two of its own string literals and which no box has ever been
    /// able to influence. So it passed for as long as `id` was spliced in bare — and `id` is the
    /// one field a box writes that reaches the shell at all, so it is the only one that could ever
    /// have been the injection. A test aimed at the safe field is not a weaker version of this
    /// one; it is a test of nothing.
    #[test]
    fn a_request_id_reaches_the_decision_script_only_inside_its_own_quotes() {
        // Same read of `$SKEIN_FLEET_ROOT`, same fixture: what is asserted is what the box's bytes
        // did to the script around the root, never the root itself.
        let _g = crate::testutil::env_lock();
        let root = crate::testutil::tempdir();
        std::env::set_var("SKEIN_FLEET_ROOT", &*root);
        let nasty = "20260813-1-1'; touch /tmp/skein-pwned; :'$(id)`id`";
        // The box name is the second value a box's bytes reach this script through, since the
        // queue was split per box and the name became a path component. Both are checked, and
        // one at a time, so a hole in either is attributed rather than masked by the other.
        for (box_name, id) in [("web-main", nasty), (nasty, "20260813-1-1")] {
            let s = decision_script(box_name, id, "granted");
            let quoted = sh_quote(id);
            assert!(
                s.contains(&format!("/{quoted}.json")),
                "the id is the filename and arrives as one single-quoted word: {s}"
            );
            assert!(
                s.contains(&format!("/{}/", sh_quote(box_name))),
                "the box is the directory and arrives as one single-quoted word: {s}"
            );
            // Now take away everything the box's values contributed. What is left is this module's
            // own script, and none of the box's bytes may survive in it: a bare copy standing
            // beside the quoted one is the same hole with a witness.
            let rest = s.replace(&sh_quote(nasty), "");
            assert!(
                !rest.contains("touch") && !rest.contains("$(id)") && !rest.contains('`'),
                "something arrived outside the quotes it was wrapped in: {rest}"
            );
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// The same property, settled by a shell instead of by reading one.
    ///
    /// `$(…)` is the shape that needs no quote-balancing to work: it expands inside double quotes
    /// and inside no quotes at all, and only single quotes stop it. So it is exactly what an
    /// unquoted splice costs, and the marker file is the evidence rather than an argument about
    /// one. Nothing else in the script runs — the file the id names does not exist, so
    /// `[ -f "$f" ]` fails and it exits long before `mktemp`.
    ///
    /// The scenario is not hypothetical. The queue this writes into lives in the sandbox and every
    /// box can write it, so `id` is a value a box chose; `decide` runs this the moment a person
    /// presses approve or deny. The approval gate is the trust boundary, so a payload that runs
    /// when it is *used* is a box helping itself to the host through the one act meant to stop it.
    #[test]
    fn a_request_id_cannot_run_a_command_when_the_decision_script_does() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        // This script is RUN, and its first act is to stat a path under the fleet root. Unpinned
        // that is `/boxes/.skein/gitgate/requests/…` on the owner's live fleet — the queue boxes
        // write — reached here with a payload built to be hostile. The fixture is the same
        // directory the marker is watched in, so the whole test acts inside one tree that goes
        // when it ends.
        std::env::set_var("SKEIN_FLEET_ROOT", &*dir);
        let marker = dir.join("pwned");
        let payload = format!("$(touch {})", marker.display());
        for (box_name, id) in [
            ("web-main", payload.as_str()),
            (payload.as_str(), "20260813-1-1"),
        ] {
            let script = decision_script(box_name, id, "denied");
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(&script)
                .current_dir(&*dir)
                .output()
                .expect("sh");
            assert!(
                !marker.exists(),
                "a value a box wrote ran a command while the script was being read:\n{script}\n{out:?}"
            );
        }
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **The write-back into a box's own request never reads a link the box put there**
    /// (SKEIN-1406). The decision is recorded on the host first; then the box's copy is rewritten
    /// as a courtesy, by a script that writes inside the box's drop-box. If that script, or what
    /// feeds it, read the request by its path, a box that swapped its request for a link after it
    /// was listed would get the link's target, which skein-server can read and the box cannot,
    /// written back to it as a regular file.
    ///
    /// Two halves, each with its own sabotage, both watched failing:
    /// * the courtesy as decide runs it, over a link: fails if `O_NOFOLLOW` is dropped from
    ///   `boxfile::open`, because the target is read, fed in, and written back;
    /// * the script alone, handed a harmless request on its stdin while a link sits at the path,
    ///   which is the swap landing after the read: fails if `jq` is given `"$f"` again, because
    ///   it then reads the link instead of its stdin.
    #[test]
    fn the_write_back_into_a_boxs_request_never_reads_a_link_it_planted() {
        if std::process::Command::new("sh")
            .args(["-c", "command -v jq >/dev/null"])
            .status()
            .map(|s| !s.success())
            .unwrap_or(true)
        {
            crate::testutil::skip("no jq, so the write-back script cannot run at all");
            return;
        }
        let _lock = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", fleet.as_ref() as &std::path::Path);
        let _real = crate::place::seam::real_crossings();
        let dir = std::path::PathBuf::from(box_requests_dir("web-main"));
        std::fs::create_dir_all(&dir).unwrap();
        let secret = home.join("private.json");
        std::fs::write(
            &secret,
            r#"{"id":"r1","repo":"acme/thing","reason":"skein-test-not-a-secret"}"#,
        )
        .unwrap();
        let file = dir.join("r1.json");
        let leaked = || {
            std::fs::read_dir(&dir).unwrap().flatten().any(|e| {
                std::fs::read_to_string(e.path())
                    .is_ok_and(|s| s.contains("skein-test-not-a-secret"))
                    && !std::fs::symlink_metadata(e.path())
                        .unwrap()
                        .file_type()
                        .is_symlink()
            })
        };

        std::os::unix::fs::symlink(&secret, &file).unwrap();
        courtesy(&crate::place::fleet_sandbox(), "web-main", "r1", "granted");
        assert!(
            !leaked(),
            "the courtesy write-back read the link and wrote its target into the box's drop-box"
        );
        assert!(
            std::fs::symlink_metadata(&file)
                .unwrap()
                .file_type()
                .is_symlink(),
            "a link the write-back refused is left as the box made it"
        );

        let ran = crate::place::own_sandbox(&crate::place::fleet_sandbox())
            .attempt(
                &decision_script("web-main", "r1", "granted"),
                br#"{"id":"r1"}"#,
                Duration::from_secs(30),
            )
            .expect("the script ran");
        assert_eq!(ran.code, 0, "{ran:?}");
        assert!(
            !leaked(),
            "the write-back script read the request by its path, not from its stdin"
        );

        // The control: a regular request is rewritten, so the two absences above are the script
        // refusing a link and not a script that writes nothing.
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, r#"{"id":"r1"}"#).unwrap();
        courtesy(&crate::place::fleet_sandbox(), "web-main", "r1", "granted");
        let back: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(back["state"], "granted", "{back}");
        drop(env);
    }

    #[test]
    fn a_token_file_is_named_so_a_repo_cannot_address_another_boxs_file() {
        // `token_file` builds its path under `fleet::box_state_root`, which is `config::skein_home`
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

    /// A fresh `$SKEIN_HOME` and `$SKEIN_FLEET_ROOT` together. Both, because [`decide`]'s courtesy
    /// write names the queue under the fleet root, and an unpinned fleet root is `/boxes`, the
    /// owner's live queue.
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

    /// A request as a box files it, with whatever state the box chose to write into it.
    fn asked_by(box_name: &str, id: &str, repo: &str, state: &str) -> Request {
        Request {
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
            access: None,
            refusal: None,
        }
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
        // The courtesy write into the box's file is a crossing; it is best-effort and nothing here
        // is about it.
        let _crossing = crate::place::seam::doing_nothing();
        let denied = asked_by("web-main", "20260922-120000-3", "acme/thing", "pending");
        let granted = asked_by("web-main", "20260922-120000-4", "acme/other", "pending");
        decide("example-fleet", &denied, false, None).expect("deny");
        decide("example-fleet", &granted, true, Some(24)).expect("grant");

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
        let _crossing = crate::place::seam::doing_nothing();
        let id = "20260922-120000-5";
        decide(
            "example-fleet",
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
    /// answer are byte-for-byte what the first answer left. Then granted again, for the fresh-expiry
    /// half of the bug. Then a request whose answer is on disk and will not parse: refused too, and
    /// nothing is granted or written.
    ///
    /// **What would make this fail**: drop the guard in [`decide`] (the denial goes through — first
    /// assertion — and overwrites the record while the grant stays live); or read the guard through
    /// `.ok().flatten()`, as [`decision`] does, so an unreadable answer passes as none (the last
    /// three assertions).
    #[test]
    fn a_request_is_answered_once_and_a_second_answer_changes_nothing() {
        let (_lock, _dir, _env) = fresh_fleet();
        let _crossing = crate::place::seam::doing_nothing();
        let asked = asked_by("web-main", "20260922-120000-6", "acme/thing", "pending");
        decide("example-fleet", &asked, true, Some(24)).expect("the first answer");
        let path = decision_path(&asked.box_name, &asked.id).expect("a nameable request");
        let (record_before, grants_before) = (std::fs::read(&path).expect("the answer"), grants());
        assert_eq!(
            grants_before.len(),
            1,
            "the first answer did not grant, so this proves nothing"
        );

        let denied = decide("example-fleet", &asked, false, None);
        assert!(
            denied.as_ref().is_err_and(|e| e.contains("already granted")),
            "a denial after a grant was accepted ({denied:?}) — the row now reads denied while the \
             grant stays live and its token keeps being minted"
        );
        let again = decide("example-fleet", &asked, true, Some(1));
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
        let answered = decide("example-fleet", &torn, true, None);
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
        let _crossing = crate::place::seam::doing_nothing();
        let asked = asked_by("web-main", "20261113-100505-1", "acme/thing", "pending");

        let refused = decide("example-fleet", &asked, true, Some(24));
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
        let denied = decide("example-fleet", &other, false, None).expect("deny still works");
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
        decide("example-fleet", &asked, true, Some(24)).expect("an App is configured");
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
        let mut repos = crate::repos::load_repos();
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
        let mut repos = crate::repos::load_repos();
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
                "{says} Choose one with Change beside acme/web, under Settings → GitHub \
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
        let pats = home.join("identities.json");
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
}
