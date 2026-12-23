//! **Each box's inbox, kept equal to skein's records on every pass** (SKEIN-1517, slice 2 of
//! `docs/designs/one-outbox.md`).
//!
//! A box learns that a request of its own was answered from one place: the answer in its read-only
//! inbox (`crate::mailbox::write_answer`, one file per request). An answer can be lost: removed by
//! hand, never written because the disk was full, or written to an inbox that was then cleared.
//! Written once and never again, it would leave the request reading as waiting in the box for ever,
//! and five such questions would hold the box at `skein_ask_person`'s cap with nobody left to
//! answer (SKEIN-1895). So this pass writes it again.
//!
//! The records are skein's own and are kept on the host: questions in `asks/<box>/`, packages in
//! `substrate/<box>/`, writes in `gitgate/<box>/`, the disk ask and what skein did with a restart
//! or measure ask in the box's declared state. Each
//! kind turns its own records into answers (`recorded_answers` in `asks`, `substrate`, `gitgate`
//! and `diskask`), and this pass writes whatever an inbox lacks. It is an Operation in
//! architecture.md's sense: desired state from the records, the check is reading the inbox, and
//! the doer is the write. An inbox that already holds an answer is left alone.
//!
//! An inbox and its records are read only when one of them was written since the last pass that found
//! nothing to do ([`sources`]). They are on the host's own disk, where each open is a round trip, and
//! both only grow (SKEIN-2029).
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
/// reads it. A withdrawal is judged by the kind of the request it names; one that names nothing
/// skein holds goes to `asks`, which refuses it. Then each rewrite is told once, and each settled envelope's file goes seven
/// days after its final answer. Returns how many envelopes were new.
pub fn copy_box(box_name: &Name) -> Result<usize, String> {
    let look = crate::outbox::look(box_name);
    if crate::outbox::nothing_new(box_name, &look) {
        return Ok(0);
    }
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
            // (`asks::question_of`): every kind in `outbox::KINDS` has its judge above, but a kind
            // added there before its judge would reach here, and is refused with a reason.
            questions.judge(name, env)
        }
    })?;
    let mut quiet = pass.copied == 0 && pass.rewritten.is_empty();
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
            || k == crate::fleet::self_asks::MEASURE.name
            || k == crate::fleet::self_asks::MORE_TIME.name =>
        {
            crate::fleet::self_asks::settled(name, env)
        }
        _ => crate::asks::settled(name, env),
    };
    match crate::outbox::delete_settled(box_name, chrono::Utc::now(), settled) {
        Ok(deleted) => quiet &= deleted.is_empty(),
        Err(e) => {
            quiet = false;
            eprintln!("skein: {name}'s settled envelopes were not deleted: {e}");
        }
    }
    if quiet {
        crate::outbox::all_read(box_name, look);
    }
    Ok(pass.copied)
}

/// One pass over the outboxes (SKEIN-1517): copy every box's new envelopes ([`copy_box`]), and
/// tell each box that had any at once rather than at this module's own next pass. A list of
/// requests copies before it lists, so an envelope can be copied between two of these passes: when
/// the count of copies says so ([`crate::outbox::copies`]), every box is looked at ([`keep`]), since
/// the count does not say whose it was. Returns what could not be done. skein-server runs it on the
/// reconciler registry every `outbox::COPY_EVERY`.
pub fn read_outboxes() -> Vec<String> {
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    /// The count of copies whose boxes a pass has told.
    static TOLD: AtomicU64 = AtomicU64::new(0);
    let before = crate::outbox::copies();
    let elsewhere = TOLD.load(SeqCst) != before;
    let mut own = 0;
    let mut failed = Vec::new();
    for name in crate::outbox::filing_boxes() {
        match copy_box(&name) {
            Ok(0) if !elsewhere => {}
            Ok(copied) => {
                own += copied as u64;
                failed.extend(keep(&name).1)
            }
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    // This pass's own copies and those before it, so one another reader made during the pass is
    // left for the next.
    TOLD.store(before + own, SeqCst);
    failed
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
    static KEPT: crate::unmoved::Unmoved<()> = crate::unmoved::Unmoved::new();
    let key = crate::mailbox::owner_inbox(box_name).display().to_string();
    let look = sources(box_name);
    if KEPT.get(&key, &look).is_some() {
        return (0, Vec::new());
    }
    let (wrote, failed) = keep_now(box_name);
    if wrote == 0 && failed.is_empty() {
        KEPT.keep(&key, look, ());
    }
    (wrote, failed)
}

/// The inbox, and every place an answer it should hold is recorded: each kind's
/// `recorded_answers` reads from these and nowhere else.
fn sources(box_name: &Name) -> crate::unmoved::Look {
    let name = box_name.as_str();
    crate::unmoved::Look::default()
        .at(crate::mailbox::owner_inbox(box_name))
        .at(crate::outbox::copies_dir(name))
        .at(crate::state::home::decisions_of(
            &crate::config::skein_home(),
            "asks",
            name,
        ))
        .at(crate::state::home::decisions_of(
            &crate::config::skein_home(),
            "substrate",
            name,
        ))
        .at(crate::state::home::decisions_of(
            &crate::config::skein_home(),
            "gitgate",
            name,
        ))
        .at(crate::state::boxes::permission(
            &crate::config::skein_home(),
            name,
        ))
        .at(crate::state::boxes::rules(
            &crate::config::skein_home(),
            name,
        ))
        .at(crate::state::declared::of_box(
            &crate::config::skein_home(),
            name,
        ))
}

/// [`keep`], whatever the last pass found.
fn keep_now(box_name: &Name) -> (usize, Vec<String>) {
    match crate::state::locks::hold_within(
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
    if recorded.is_empty() {
        return (0, failed);
    }
    let mut had = crate::mailbox::answers_in(box_name);
    for (answer, ts) in recorded {
        match crate::mailbox::write_answer_among(&mut had, box_name.as_str(), &answer, &ts) {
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
/// skein-server runs it on the reconciler registry every [`KEEP_EVERY`].
pub fn keep_every_box() -> Result<usize, String> {
    let root = crate::state::boxes::root(&crate::config::skein_home());
    let entries = std::fs::read_dir(&root).map_err(|e| format!("{}: {e}", root.display()))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// **A pass reads a box's inbox once, and not at all when nothing was written since the last**
    /// (SKEIN-2029), counted by the kernel: an inotify watch on the inbox reports each file opened
    /// in it. An answer lost after a pass that read nothing is back at the next.
    ///
    /// What would make it fail: the inbox read again for each answer (`mailbox::write_answer` in the
    /// loop), a pass reading what it has read before, or a removal not seen.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_pass_reads_an_inbox_once_and_a_quiet_one_not_at_all() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let name = Name::new("web-main").unwrap();
        let inbox = crate::state::boxes::inbox(&home, "web-main");
        std::fs::create_dir_all(&inbox).unwrap();
        let asks = crate::state::home::asks_box(&home, "web-main");
        std::fs::create_dir_all(&asks).unwrap();
        for n in 0..20 {
            let ask = crate::asks::Ask {
                id: format!("q-{n:08x}"),
                box_name: "web-main".into(),
                question: format!("keep table {n}?"),
                state: "answered".into(),
                answer: "Keep it".into(),
                decided: "2026-12-01T10:00:00Z".into(),
                ..Default::default()
            };
            let body = serde_json::to_vec(&ask).unwrap();
            std::fs::write(asks.join(format!("{}.json", ask.id)), body).unwrap();
        }
        assert_eq!(keep(&name), (20, Vec::new()));
        // A look at what was written this moment is not trusted (`unmoved`).
        std::thread::sleep(std::time::Duration::from_secs(4));

        use std::os::unix::ffi::OsStrExt;
        let at = std::ffi::CString::new(inbox.as_os_str().as_bytes()).unwrap();
        // SAFETY: a descriptor of this test's own, and a path that ends in NUL.
        let mut watch = unsafe {
            use std::os::fd::FromRawFd;
            let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
            assert!(fd >= 0 && libc::inotify_add_watch(fd, at.as_ptr(), libc::IN_OPEN) >= 0);
            std::fs::File::from_raw_fd(fd)
        };
        // Every event is a header, then `len` bytes of the file's name; the directory's own has none.
        let mut opened = || {
            use std::io::Read;
            let (mut n, mut buf) = (0, vec![0u8; 256 * 1024]);
            while let Ok(got) = watch.read(&mut buf) {
                let mut at = 0;
                while at < got {
                    let len = u32::from_ne_bytes(buf[at + 12..at + 16].try_into().unwrap());
                    n += usize::from(len > 0);
                    at += 16 + len as usize;
                }
            }
            n
        };
        assert_eq!(keep(&name), (0, Vec::new()));
        assert_eq!(
            opened(),
            20,
            "one pass over 20 answers in an inbox of 20 files"
        );
        for _ in 0..5 {
            assert_eq!(keep(&name), (0, Vec::new()));
        }
        assert_eq!(
            opened(),
            0,
            "five passes with nothing written since the last"
        );

        let lost = std::fs::read_dir(&inbox).unwrap().next().unwrap().unwrap();
        std::fs::remove_file(lost.path()).unwrap();
        assert_eq!(keep(&name), (1, Vec::new()));
        assert!(lost.path().exists());
    }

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
        let inbox = crate::state::boxes::inbox(&home, "web-main");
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

    /// **A box whose inbox lock is held does not stall the pass for the other boxes** (SKEIN-1517).
    /// `web-main`'s lock is held from another descriptor for the whole test; `api-main` has lost
    /// an answer. The pass gives up on `web-main` after [`LOCK_WAIT`], says so, and puts
    /// `api-main`'s answer back, all well within a bound.
    ///
    /// What would make it fail: the pass waiting on a lock without a bound (it never returns while
    /// the lock is held); a held lock failing the whole pass rather than the one box.
    #[test]
    fn a_held_inbox_lock_skips_its_box_and_the_others_are_served() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        for b in ["web-main", "api-main"] {
            std::fs::create_dir_all(crate::state::boxes::of_box(&home, b).join("inbox")).unwrap();
        }
        let ask = crate::asks::Ask {
            id: "q-10c40000".into(),
            box_name: "api-main".into(),
            question: "keep the table?".into(),
            options: vec!["Keep it".into()],
            ..Default::default()
        };
        crate::asks::answer(&ask, &crate::asks::Reply::Answer("Keep it".into())).expect("answered");
        let inbox = crate::state::boxes::inbox(&home, "api-main");
        for e in std::fs::read_dir(&inbox).unwrap().flatten() {
            std::fs::remove_file(e.path()).unwrap();
        }
        let held = crate::mailbox::inbox_lock_path(&Name::new("web-main").unwrap());
        let holder = crate::state::locks::take(&held).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(keep_every_box());
        });
        let got = rx
            .recv_timeout(LOCK_WAIT + std::time::Duration::from_secs(3))
            .expect("one box's held lock stalled the pass for every box");
        drop(holder);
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
