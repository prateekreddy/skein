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
//! `substrate/<box>/`, writes in `gitgate/<box>/`, the disk ask in the box's declared state. Each
//! kind turns its own records into answers (`recorded_answers` in `asks`, `substrate`, `gitgate`
//! and `diskask`), and this pass writes whatever an inbox lacks. It is an Operation in
//! architecture.md's sense: desired state from the records, the check is reading the inbox, and
//! the doer is the write. An inbox that already holds an answer is left alone, so the pass is free
//! when nothing is lost.
//!
//! An answer in an inbox that no record names is not removed: the disk ask keeps only its latest
//! record, and an answer the box already read is not the pass's to take back.

use crate::util::Name;

/// How often the pass runs. A lost answer is back within this long.
pub const KEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// Every answer `box_name`'s inbox should hold, from every kind's records, each with the time it
/// is stamped with.
pub fn recorded(box_name: &Name) -> Vec<(crate::mailbox::Answers, String)> {
    let mut all = crate::asks::recorded_answers(box_name);
    all.extend(crate::substrate::recorded_answers(box_name));
    all.extend(crate::gitgate::recorded_answers(box_name));
    all.extend(crate::diskask::recorded_answers(box_name));
    all
}

/// One pass over one box: write each recorded answer its inbox lacks. Returns how many were
/// written, and the reasons any could not be.
pub fn keep(box_name: &Name) -> (usize, Vec<String>) {
    let mut wrote = 0;
    let mut failed = Vec::new();
    for (answer, ts) in recorded(box_name) {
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
}
