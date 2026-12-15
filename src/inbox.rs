//! **Each box's inbox, kept equal to skein's records on every pass** (SKEIN-1517, slice 2 of
//! `docs/designs/one-outbox.md`).
//!
//! A box learns that a request of its own was answered from one place: the answer in its read-only
//! inbox (`crate::mailbox::write_answer`, one file per request). That file used to be written once,
//! when the owner decided, and nothing wrote it again. So an answer that was lost — removed by
//! hand, never written because the disk was full, or written to an inbox that was then cleared —
//! left the request reading as waiting in the box for ever, and five such questions held the box at
//! `skein_ask_person`'s cap with nobody left to answer (SKEIN-1895).
//!
//! The records are skein's own and are kept on the host: questions in `asks/<box>/`, packages in
//! `substrate/<box>/`, writes in `gitgate/<box>/`, the disk ask and what skein did with a restart
//! or measure ask in the box's declared state. Each
//! kind turns its own records into answers (`recorded_answers` in `asks`, `substrate`, `gitgate`
//! and `diskask`), and this pass writes whatever an inbox lacks. It is an Operation in
//! architecture.md's sense: desired state from the records, the check is reading the inbox, and
//! the doer is the write. An inbox that already holds an answer is left alone, so the pass is free
//! when nothing is lost.
//!
//! An answer in an inbox that no record names is not removed: an answer the box already read is not
//! the pass's to take back.

use crate::util::Name;

/// How often the pass runs. A lost answer is back within this long.
pub const KEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Every answer `box_name`'s inbox should hold, from every kind's records, each with the time it
/// is stamped with.
pub fn recorded(box_name: &Name) -> Vec<(crate::mailbox::Answers, String)> {
    let mut all = crate::asks::recorded_answers(box_name);
    all.extend(crate::permask::recorded_answers(box_name));
    all.extend(crate::box_rules::recorded_answers(box_name));
    all.extend(crate::substrate::recorded_answers(box_name));
    all.extend(crate::gitgate::recorded_answers(box_name));
    all.extend(crate::diskask::recorded_answers(box_name));
    all.extend(crate::fleet::self_asks::recorded_answers(box_name));
    all.extend(refused_envelopes(box_name));
    all
}

/// `refused`, with the reason, for each envelope skein refused from this box's outbox
/// (SKEIN-1517).
fn refused_envelopes(box_name: &Name) -> Vec<(crate::mailbox::Answers, String)> {
    crate::outbox::refused(box_name.as_str())
        .into_iter()
        .map(|(id, r, at)| {
            (
                crate::mailbox::Answers {
                    why: Some(crate::mailbox::one_line_cut(&r.why)),
                    ..crate::mailbox::answers_to(&r.queue, &id, "refused")
                },
                crate::mailbox::stamp_of(&at),
            )
        })
        .collect()
}

/// **Copy what is new in one box's outbox, judging every kind skein reads there** (SKEIN-1517):
/// a question and its withdrawal by `asks`, a permission prompt and its withdrawal by `permask`, a
/// rule ask by `box_rules`, a disk ask and its withdrawal by `diskask`, a package request and its
/// withdrawal by `substrate`, a write request and its withdrawal by `gitgate`, a restart or measure
/// ask and a restart's withdrawal by `fleet::self_asks`, and anything else refused, since no kind
/// reads it. What a box started before the outbox filed in its old drop-box is carried first, by
/// each kind. A withdrawal is judged by the kind of the request it names; one that names nothing
/// skein holds goes to `asks`, which refuses it. Then each rewrite is told once, and each settled envelope's file goes seven
/// days after its final answer. Returns how many envelopes were new.
pub fn copy_box(box_name: &Name) -> Result<usize, String> {
    crate::asks::carry_old_questions(box_name);
    crate::permask::carry_old_prompts(box_name);
    crate::box_rules::carry_old_asks(box_name);
    crate::diskask::carry_old_ask(box_name);
    crate::substrate::carry_old_requests(box_name);
    crate::gitgate::carry_old_requests(box_name);
    crate::fleet::self_asks::carry_old_asks(box_name);
    let name = box_name.as_str();
    let mut questions = crate::asks::Judge::default();
    let pass = crate::outbox::copy_box(box_name, |env| {
        if crate::permask::reads(name, env) {
            crate::permask::judge(name, env)
        } else if crate::box_rules::reads(name, env) {
            crate::box_rules::judge(name, env)
        } else if crate::diskask::reads(name, env) {
            crate::diskask::judge(name, env)
        } else if crate::substrate::reads(name, env) {
            crate::substrate::judge(name, env)
        } else if crate::gitgate::reads(name, env) {
            crate::gitgate::judge(name, env)
        } else if crate::fleet::self_asks::reads(name, env) {
            crate::fleet::self_asks::judge(name, env)
        } else {
            // A question, or a withdrawal no other kind reads. Any other kind is refused there too
            // (`asks::question_of`): none reaches it since slice 8, but a kind added to
            // `outbox::KINDS` before its judge would, and is refused with a reason, not taken.
            questions.judge(name, env)
        }
    })?;
    for id in pass.rewritten {
        crate::asks::tell_rewrite(box_name, &id);
    }
    let settled = |env: &crate::outbox::Envelope| match env.kind.as_str() {
        crate::permask::KIND => crate::permask::settled(name, env),
        crate::box_rules::KIND => crate::box_rules::settled(name, env),
        crate::diskask::KIND => crate::diskask::settled(name, env),
        crate::substrate::KIND => crate::substrate::settled(name, env),
        crate::gitgate::KIND => crate::gitgate::settled(name, env),
        k if k == crate::fleet::self_asks::RESTART.name
            || k == crate::fleet::self_asks::MEASURE.name =>
        {
            crate::fleet::self_asks::settled(name, env)
        }
        _ => crate::asks::settled(name, env),
    };
    if let Err(e) = crate::outbox::delete_settled(box_name, chrono::Utc::now(), settled) {
        eprintln!("skein: {name}'s settled envelopes were not deleted: {e}");
    }
    Ok(pass.copied)
}

/// One pass over the outboxes (SKEIN-1517): copy every box's new envelopes ([`copy_box`]), and
/// tell each box that had any at once rather than at this module's own next pass. Returns what
/// could not be done.
pub fn read_outboxes() -> Vec<String> {
    let mut failed = Vec::new();
    for name in crate::asks::asking_boxes() {
        match copy_box(&name) {
            Ok(0) => {}
            Ok(_) => {
                // Something a box asked arrived: the request lists are read again, and the Inbox
                // recomputed at the event stream's next turn rather than at its floor (SKEIN-1523).
                crate::queue::forget_decisions();
                failed.extend(keep(&name).1)
            }
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    failed
}

/// The outbox loop skein-server runs, on `outbox::COPY_EVERY`. Never returns.
pub async fn watch_outboxes() {
    let mut tick = tokio::time::interval(crate::outbox::COPY_EVERY);
    loop {
        tick.tick().await;
        match tokio::task::spawn_blocking(read_outboxes).await {
            Ok(failed) if !failed.is_empty() => {
                eprintln!(
                    "skein: the boxes' outboxes were not all read: {}",
                    failed.join("; ")
                )
            }
            Err(e) => eprintln!("skein: the boxes' outboxes were not read: {e}"),
            Ok(_) => {}
        }
    }
}

/// One pass over one box: write each recorded answer its inbox lacks. Returns how many were
/// written, and the reasons any could not be.
///
/// Under the box's inbox lock, from reading the records to the last write
/// ([`crate::mailbox::with_inbox_lock`]), so a decision or an install recorded meanwhile is never
/// written over by an answer read before it.
///
/// Waits at most [`LOCK_WAIT`] for the lock, and skips the box for this pass when it is still held
/// then, so one box whose lock is stuck never stalls the pass for every other box.
pub fn keep(box_name: &Name) -> (usize, Vec<String>) {
    match crate::util::with_lock_within(
        &crate::mailbox::inbox_lock_path(box_name),
        LOCK_WAIT,
        || Ok(keep_locked(box_name)),
    ) {
        Ok(Some(kept)) => kept,
        Ok(None) => (
            0,
            vec![format!(
                "{box_name}: its inbox lock was held for {}s, so this pass skipped it",
                LOCK_WAIT.as_secs()
            )],
        ),
        Err(e) => (0, vec![format!("{box_name}: {e}")]),
    }
}

/// The longest a pass waits for one box's inbox lock. A decision holds it for two small writes.
pub const LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// [`keep`], with the lock already held.
fn keep_locked(box_name: &Name) -> (usize, Vec<String>) {
    let mut wrote = 0;
    let mut failed = Vec::new();
    let recorded = recorded(box_name);
    #[cfg(test)]
    if let Some(hook) = AFTER_READ.lock().unwrap().as_ref() {
        hook();
    }
    for (answer, ts) in recorded {
        match crate::mailbox::write_answer(box_name.as_str(), &answer, &ts) {
            Ok(true) => wrote += 1,
            Ok(false) => {}
            Err(e) => failed.push(format!(
                "{} request {} of {box_name}: {e}",
                answer.queue, answer.request
            )),
        }
    }
    (wrote, failed)
}

/// For tests: run between a pass reading a box's records and writing its answers, where the race
/// the lock closes would fall.
#[cfg(test)]
pub(crate) static AFTER_READ: std::sync::Mutex<Option<Box<dyn Fn() + Send>>> =
    std::sync::Mutex::new(None);

/// One pass over every box with a state directory. Returns how many answers were written.
pub fn keep_every_box() -> Result<usize, String> {
    let root = crate::fleet::box_state_root();
    let entries = std::fs::read_dir(&root).map_err(|e| format!("{root}: {e}"))?;
    let mut wrote = 0;
    let mut failed = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().and_then(Name::new) else {
            continue;
        };
        if !entry.path().is_dir() {
            continue;
        }
        let (n, why) = keep(&name);
        wrote += n;
        failed.extend(why);
    }
    match failed.is_empty() {
        true => Ok(wrote),
        false => Err(failed.join("; ")),
    }
}

/// **Once, at start: a revocation a box was told before records carried one is put on the record**
/// (SKEIN-1517). Until slice 2 a revoked write's record kept saying `granted`, and only the inbox
/// said `revoked`; the pass, which writes what the records say, would put `granted` back. Each
/// typed `write` answer in a box's inbox that says `revoked` stamps its granted record with the
/// answer's time. Returns how many records were stamped. A no-op once every one carries it.
pub fn carry_old_revocations() -> usize {
    let root = crate::fleet::box_state_root();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return 0;
    };
    let mut stamped = 0;
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().and_then(Name::new) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(crate::mailbox::owner_inbox(&name)) else {
            continue;
        };
        let revoked: Vec<(String, String)> = files
            .flatten()
            .filter_map(|f| {
                let m: serde_json::Value =
                    serde_json::from_str(&std::fs::read_to_string(f.path()).ok()?).ok()?;
                let a = &m["answers"];
                (m["kind"] == "answer" && a["queue"] == "write" && a["state"] == "revoked").then(
                    || {
                        (
                            a["request"].as_str().unwrap_or_default().to_string(),
                            m["ts"].as_str().unwrap_or_default().to_string(),
                        )
                    },
                )
            })
            .collect();
        for (id, ts) in revoked {
            let carried = crate::mailbox::with_inbox_lock(name.as_str(), || {
                let had = crate::gitgate::recorded_answers(&name)
                    .into_iter()
                    .any(|(a, _)| a.request == id && a.state == "revoked");
                let at = (!ts.is_empty()).then_some(ts.as_str());
                crate::gitgate::record_revoked(name.as_str(), &id, at, None).map(|_| !had)
            });
            match carried {
                Ok(true) => stamped += 1,
                Ok(false) => {}
                Err(e) => eprintln!("skein: write request {id} of {name} kept its old answer: {e}"),
            }
        }
    }
    stamped
}

/// The loop skein-server runs. Never returns.
pub async fn watch_inboxes() {
    let mut tick = tokio::time::interval(KEEP_EVERY);
    loop {
        tick.tick().await;
        match tokio::task::spawn_blocking(keep_every_box).await {
            Ok(Err(e)) => eprintln!("skein: answers not put back in the boxes' inboxes: {e}"),
            Err(e) => eprintln!("skein: the boxes' inboxes were not checked: {e}"),
            Ok(Ok(_)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **An answer that was lost is back after one pass, the same file it was** (SKEIN-1517).
    ///
    /// The owner answers a question, its answer is deleted from the box's inbox, and one pass puts
    /// it back under the same name with the same bytes. A second pass writes nothing, because the
    /// inbox already holds what the records say.
    ///
    /// What would make it fail: the pass returning before it writes (`keep` doing nothing); a kind's
    /// `recorded_answers` not reading its records; the pass writing a different name, time or body
    /// than the decision did, which a box would be told again; or writing on every pass.
    #[test]
    fn a_deleted_answer_is_back_after_one_pass() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let inbox = home.join("boxes/web-main/inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        let ask = crate::asks::Ask {
            id: "q-1e5e0000".into(),
            box_name: "web-main".into(),
            question: "keep the table?".into(),
            options: vec!["Keep it".into()],
            asked: "2026-09-24T10:00:00Z".into(),
            ..Default::default()
        };
        crate::asks::answer(&ask, &crate::asks::Reply::Answer("Keep it".into())).expect("answered");
        let files = || -> Vec<(String, Vec<u8>)> {
            let mut all: Vec<_> = std::fs::read_dir(&inbox)
                .unwrap()
                .flatten()
                .map(|e| {
                    (
                        e.file_name().into_string().unwrap(),
                        std::fs::read(e.path()).unwrap(),
                    )
                })
                .collect();
            all.sort();
            all
        };
        let before = files();
        assert_eq!(before.len(), 1, "the answer was not delivered: {before:?}");
        std::fs::remove_file(inbox.join(&before[0].0)).unwrap();

        assert_eq!(keep_every_box(), Ok(1));
        assert_eq!(
            files(),
            before,
            "the pass did not put back the answer that was deleted"
        );
        assert_eq!(
            keep_every_box(),
            Ok(0),
            "a pass over a whole inbox wrote again"
        );
    }

    /// **The first pass after the deploy tells no box an answer again** (SKEIN-1517): over an inbox
    /// of answers in every old shape, moved to their fields once, with the records skein kept
    /// before this slice, the pass rewrites no file. A rewritten file is an answer told again.
    ///
    /// The records are as they were: a revoked write's still says `granted`, and only its inbox
    /// said `revoked`, which [`carry_old_revocations`] puts on the record. The oldest question
    /// answers quoted no question.
    ///
    /// What would make it fail: `write_answer` comparing a moved answer's old sentence, or the
    /// question an old answer never quoted (the file is written again); the revocation not carried
    /// (`granted` is written back over `revoked`).
    #[test]
    fn the_first_pass_after_the_move_rewrites_no_old_answer() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let inbox = home.join("boxes/web-main/inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        let mut n = 0;
        let mut plant = |body: &str| {
            n += 1;
            let m = serde_json::json!({"from": "skein", "to": "web-main", "kind": "answer",
                                       "body": body, "ts": format!("2026-12-01T10:00:{n:02}Z")});
            std::fs::write(inbox.join(format!("{n:02}-skein.json")), m.to_string()).unwrap();
        };
        let record = |kind: &str, id: &str, r: serde_json::Value| {
            let dir = home.join(kind).join("web-main");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{id}.json")), r.to_string()).unwrap();
        };
        let at = "2026-12-01T10:00:00Z";
        // A package granted and then installed: two answers, one record.
        plant("package request p1, granted");
        plant("package request p1, installed");
        record(
            "substrate",
            "p1",
            serde_json::json!({"id": "p1", "box": "web-main",
            "kind": "apt", "packages": ["jq"], "state": "installed", "decided": at, "log": "ok"}),
        );
        plant("package request p2, denied: not a browser");
        record(
            "substrate",
            "p2",
            serde_json::json!({"id": "p2", "box": "web-main",
            "kind": "apt", "packages": ["jq"], "state": "denied", "decided": at,
            "log": "not a browser"}),
        );
        plant("package request p3, granted");
        plant("package request p3, not installed: E: no such package");
        record(
            "substrate",
            "p3",
            serde_json::json!({"id": "p3", "box": "web-main",
            "kind": "apt", "packages": ["jq"], "state": "failed", "decided": at,
            "log": "Reading package lists...\nE: no such package"}),
        );
        // A write granted and then revoked: the record still says granted.
        plant("write request w1, granted");
        plant("write request w1, revoked");
        record(
            "gitgate",
            "w1",
            serde_json::json!({"id": "w1", "box": "web-main",
            "repo": "acme/web", "state": "granted", "decided": at}),
        );
        plant("write request w2, denied");
        record(
            "gitgate",
            "w2",
            serde_json::json!({"id": "w2", "box": "web-main",
            "repo": "acme/web", "state": "denied", "decided": at}),
        );
        plant(r#"question q-1 "keep the table?", answered "Keep it""#);
        record(
            "asks",
            "q-1",
            serde_json::json!({"id": "q-1", "box": "web-main",
            "question": "keep the table?", "state": "answered", "answer": "Keep it",
            "decided": at}),
        );
        plant(r#"question q-2 "which port?", answered late, after you had moved on: "7979""#);
        record(
            "asks",
            "q-2",
            serde_json::json!({"id": "q-2", "box": "web-main",
            "question": "which port?", "state": "answered", "answer": "7979", "late": true,
            "decided": at}),
        );
        plant(r#"question q-3 "still wanted?" was dismissed without an answer"#);
        record(
            "asks",
            "q-3",
            serde_json::json!({"id": "q-3", "box": "web-main",
            "question": "still wanted?", "state": "dismissed", "decided": at}),
        );
        plant(r#"question q-4, "use the new table""#);
        record(
            "asks",
            "q-4",
            serde_json::json!({"id": "q-4", "box": "web-main",
            "question": "which table?", "state": "answered", "answer": "use the new table",
            "decided": at}),
        );

        assert_eq!(crate::mailbox::type_old_answers(), (12, 0));
        assert_eq!(carry_old_revocations(), 1);
        let before: std::collections::BTreeMap<String, Vec<u8>> = std::fs::read_dir(&inbox)
            .unwrap()
            .flatten()
            .map(|e| {
                (
                    e.file_name().into_string().unwrap(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        assert_eq!(
            keep_every_box(),
            Ok(0),
            "the pass told a box an answer again"
        );
        let after: std::collections::BTreeMap<String, Vec<u8>> = std::fs::read_dir(&inbox)
            .unwrap()
            .flatten()
            .map(|e| {
                (
                    e.file_name().into_string().unwrap(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        // What goes is each request's superseded answer, `granted`, and nothing is rewritten.
        let gone: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
        assert_eq!(gone, ["01-skein.json", "04-skein.json", "06-skein.json"]);
        assert!(
            after.iter().all(|(k, v)| before.get(k) == Some(v)),
            "{after:?}"
        );
        assert_eq!(
            carry_old_revocations(),
            0,
            "the revocation was carried twice"
        );
    }

    /// **A box whose inbox lock is held does not stall the pass for the other boxes** (SKEIN-1517).
    /// `web-main`'s lock is held from another descriptor for the whole test; `api-main` has lost
    /// an answer. The pass gives up on `web-main` after [`LOCK_WAIT`], says so, and puts
    /// `api-main`'s answer back, all well within a bound.
    ///
    /// What would make it fail: the pass waiting on a lock without a bound (it never returns while
    /// the lock is held); a held lock failing the whole pass rather than the one box.
    #[test]
    fn a_held_inbox_lock_skips_its_box_and_the_others_are_served() {
        use fs2::FileExt;
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        for b in ["web-main", "api-main"] {
            std::fs::create_dir_all(home.join("boxes").join(b).join("inbox")).unwrap();
        }
        let ask = crate::asks::Ask {
            id: "q-10c40000".into(),
            box_name: "api-main".into(),
            question: "keep the table?".into(),
            options: vec!["Keep it".into()],
            ..Default::default()
        };
        crate::asks::answer(&ask, &crate::asks::Reply::Answer("Keep it".into())).expect("answered");
        let inbox = home.join("boxes/api-main/inbox");
        for e in std::fs::read_dir(&inbox).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        let held = crate::mailbox::inbox_lock_path(&Name::new("web-main").unwrap());
        std::fs::create_dir_all(held.parent().unwrap()).unwrap();
        let holder = std::fs::File::create(&held).unwrap();
        holder.lock_exclusive().unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(keep_every_box());
        });
        let got = rx
            .recv_timeout(LOCK_WAIT + std::time::Duration::from_secs(3))
            .expect("one box's held lock stalled the pass for every box");
        let _ = FileExt::unlock(&holder);
        let why = got.expect_err("the skipped box was not said");
        assert!(
            why.contains("web-main: its inbox lock was held for 2s, so this pass skipped it"),
            "{why}"
        );
        assert_eq!(
            std::fs::read_dir(&inbox).unwrap().count(),
            1,
            "the other box's lost answer was not put back"
        );
    }
}
