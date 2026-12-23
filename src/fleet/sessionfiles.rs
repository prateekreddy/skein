//! What Claude Code keeps beside a box's chats, cleared by age at the box's start (SKEIN-1847).
//!
//! `cleanupPeriodDays` is one number for the chats and for everything else Claude Code clears by
//! age. skein sets it so high that chats stay ([`super::boxstart::KEEP_CHATS_DAYS`]), so what a
//! session leaves beside its chat goes here instead, after the 30 days Claude Code gives it by
//! default: its scratch folder, and its entry in each of [`KINDS`].
//!
//! Only an entry named for a session, by the id Claude Code made for it, is considered: nothing
//! else there says whose it is. So a file or folder with any other name stays, whoever put it there.
//! Every directory on the way is held open and entered without following a link ([`Dir`]).

use super::clean::{box_processes_under, Held as Running};
use super::model::MODEL_SCRATCH;
use crate::boxfile::Dir;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The directories of `~/.claude` that hold one entry per session, written by Claude Code alone: a
/// file's versions before each edit, what hooks added to the session's environment, its task list,
/// and its debug log.
const KINDS: [&str; 4] = ["file-history", "session-env", "tasks", "debug"];

/// How long an entry stays after anything in it last changed, in seconds: 30 days.
const KEPT_FOR: i64 = 30 * 24 * 3600;

/// Deeper than any session's files go. A tree deeper than this is left.
const DEPTH: usize = 64;

/// Clear what box `name`'s ended sessions left beside their chats. `home` is a path to the box's
/// home, held by the caller, `chats` where its chats are kept outside it, and `now` in seconds.
///
/// Whatever cannot be read is left, to be looked at again at the next start.
pub fn clear(name: &str, home: &Path, chats: &Path, now: i64) {
    clear_unless(
        home,
        chats,
        now,
        &box_processes_under(Path::new("/proc")).sessions(name),
    );
}

fn clear_unless(home: &Path, chats: &Path, now: i64, running: &Running) {
    // A process that cannot be read may run any session, and so may a chat that cannot be listed.
    let Ok(mut in_use) = chats_in_use(chats, now) else {
        return;
    };
    if !running.unreadable.is_empty() {
        return;
    }
    in_use.extend(running.by.keys().map(OsString::from));
    if let Ok(claude) = Dir::open(&home.join(".claude")) {
        for kind in KINDS {
            if let Ok(kind) = Dir::open(&claude.path(kind)) {
                clear_in(&kind, &in_use, now);
            }
        }
    }
    // `<scratch>/claude-<uid>/<project>/<session>`. Claude names a project's directory for its path,
    // each `/` made `-`; what else it keeps beside those is no session's.
    let mut scratch = Dir::open(&home.join("."));
    for part in MODEL_SCRATCH.split('/') {
        scratch = scratch.and_then(|at| Dir::open(&at.path(part)));
    }
    let Ok(scratch) = scratch else {
        return;
    };
    for user in below(&scratch, |n| n.starts_with("claude-")) {
        for project in below(&user, |n| n.starts_with('-')) {
            clear_in(&project, &in_use, now);
        }
    }
}

/// The directories in `dir` whose names `want` takes, each held.
fn below(dir: &Dir, want: impl Fn(&str) -> bool) -> Vec<Dir> {
    std::fs::read_dir(dir.path(""))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(&want))
        .filter_map(|e| Dir::open(&dir.path(e.file_name())).ok())
        .collect()
}

/// Remove from `dir` each session's entry that is not `in_use` and is old all through. A link with
/// a session's name is not one Claude Code made, and stays.
fn clear_in(dir: &Dir, in_use: &HashSet<OsString>, now: i64) {
    for entry in std::fs::read_dir(dir.path(""))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        let (Some(session), Ok(meta)) = (session_of(&name), entry.metadata()) else {
            continue;
        };
        if in_use.contains(OsStr::new(session))
            || !(meta.is_dir() || meta.is_file())
            || !old(dir, &name, &meta, now, DEPTH).unwrap_or(false)
        {
            continue;
        }
        let at = dir.path(&name);
        // Neither follows a link, so one inside goes as a link.
        let _ = match meta.is_dir() {
            true => std::fs::remove_dir_all(at),
            false => std::fs::remove_file(at),
        };
    }
}

/// The session `name` is named for: `<id>`, or `<id>.txt` and the like.
fn session_of(name: &OsStr) -> Option<&str> {
    let id = name.to_str()?.split('.').next()?;
    let groups: Vec<&str> = id.split('-').collect();
    let hex = |g: &&str| g.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12]) && groups.iter().all(hex)).then_some(id)
}

/// Whether `name` in `dir`, whose own status is `meta`, and everything in it last changed before
/// [`KEPT_FOR`]. By the later of a file's two times: one unpacked or copied with an old date is as
/// new as its arrival. A link's times are its own, not those of what it leads to.
fn old(
    dir: &Dir,
    name: &OsStr,
    meta: &std::fs::Metadata,
    now: i64,
    depth: usize,
) -> io::Result<bool> {
    if meta.mtime().max(meta.ctime()) >= now - KEPT_FOR {
        return Ok(false);
    }
    if !meta.is_dir() {
        return Ok(true);
    }
    if depth == 0 {
        return Err(io::Error::other("it is too deep"));
    }
    let held = Dir::open(&dir.path(name))?;
    for entry in std::fs::read_dir(held.path(""))? {
        let entry = entry?;
        if !old(
            &held,
            &entry.file_name(),
            &entry.metadata()?,
            now,
            depth - 1,
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The sessions whose chat was written in the last 30 days, and in each project the last one
/// written, however old, which is the one a restart continues.
fn chats_in_use(chats: &Path, now: i64) -> io::Result<HashSet<OsString>> {
    let mut in_use = HashSet::new();
    let chats = match Dir::open(chats) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(in_use),
        held => held?,
    };
    for project in std::fs::read_dir(chats.path(""))? {
        let project = project?;
        if !project.file_type()?.is_dir() {
            continue;
        }
        let held = Dir::open(&chats.path(project.file_name()))?;
        let mut last: Option<(i64, OsString)> = None;
        for chat in std::fs::read_dir(held.path(""))? {
            let chat = chat?;
            let file = std::path::PathBuf::from(chat.file_name());
            if file.extension() != Some(OsStr::new("jsonl")) {
                continue;
            }
            let (Some(session), written) = (file.file_stem(), chat.metadata()?.mtime()) else {
                continue;
            };
            if written >= now - KEPT_FOR {
                in_use.insert(session.to_owned());
            }
            if last.as_ref().is_none_or(|(at, _)| *at < written) {
                last = Some((written, session.to_owned()));
            }
        }
        in_use.extend(last.map(|(_, session)| session));
    }
    Ok(in_use)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::tempdir;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, SystemTime};

    /// **What a session left beside its chat goes 30 days after anything in it last changed, and
    /// nothing else does**: chats stay however old, and so do a session's files while it runs, while
    /// its chat is in use or is the one a restart continues, and anything not named for a session. No
    /// link is followed.
    ///
    /// The test's clock is 40 days on, so everything it makes is old unless it is dated then.
    ///
    /// What would make it fail: nothing cleared; a folder cleared for its own date with a new file in
    /// it; the running sessions, the chats in use or the last chat not asked; a name that is no
    /// session's taken; a link opened at a session's name or a kind's, or walked into while removing.
    #[test]
    fn old_session_files_go_and_chats_stay() {
        let dir = tempdir();
        let (home, chats) = (dir.join("home"), dir.join("claude-projects"));
        let then = SystemTime::now() + Duration::from_secs(40 * 24 * 3600);
        let now = then
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let put = |at: &Path| {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, "x").unwrap();
        };
        let touch = |at: &Path, days_ago: u64| {
            let file = std::fs::File::options().write(true).open(at).unwrap();
            let when = then - Duration::from_secs(days_ago * 24 * 3600);
            file.set_modified(when).unwrap();
        };
        let id = |n: u32| format!("{n:08x}-0000-4000-8000-000000000000");
        let (ended, busy, running, talked, last) = (id(1), id(2), id(3), id(4), id(5));
        let claude = home.join(".claude");
        let user = home.join(MODEL_SCRATCH).join("claude-1000");
        let scratch = user.join("-boxes-web-tree");

        for s in [&ended, &busy, &running, &talked, &last] {
            put(&scratch.join(s).join("scratchpad/deep/notes"));
        }
        touch(&scratch.join(&busy).join("scratchpad/deep/notes"), 0);
        for s in [&ended, &talked, &last] {
            put(&chats.join(format!("-boxes-web-tree/{s}.jsonl")));
        }
        touch(&chats.join(format!("-boxes-web-tree/{talked}.jsonl")), 10);
        // A later one beside it, so it is not kept as the last.
        let later = chats.join(format!("-boxes-web-tree/{}.jsonl", id(7)));
        put(&later);
        touch(&later, 0);
        // Old, and the last one written in a project of its own.
        std::fs::create_dir_all(chats.join("-other")).unwrap();
        std::fs::rename(
            chats.join(format!("-boxes-web-tree/{last}.jsonl")),
            chats.join(format!("-other/{last}.jsonl")),
        )
        .unwrap();
        put(&claude.join(format!("projects/-boxes-web-tree/{ended}/tool-results/a")));
        put(&claude.join("file-history").join(&ended).join("a@v1"));
        put(&claude.join(format!("debug/{ended}.txt")));
        std::fs::create_dir_all(claude.join("session-env").join(&ended)).unwrap();
        // What no session's name says is Claude Code's, and a kind that is not cleared.
        let by_hand = [
            claude.join("file-history/keep/notes"),
            claude.join("plans/old.md"),
            scratch.join("mine/notes"),
            user.join(format!("bundled-skills/{ended}/SKILL.md")),
        ];
        by_hand.iter().for_each(|at| put(at));
        // Another directory, linked to from inside a session's folder, at a session's name, and in
        // place of a whole kind.
        let elsewhere = dir.join("elsewhere");
        put(&elsewhere.join(&ended).join("theirs"));
        symlink(&elsewhere, scratch.join(&ended).join("scratchpad/out")).unwrap();
        symlink(&elsewhere, scratch.join(id(6))).unwrap();
        symlink(&elsewhere, claude.join("tasks")).unwrap();

        let run = Running {
            by: [(running.clone(), "python3 (pid 1)".to_string())].into(),
            unreadable: String::new(),
        };
        let cannot_tell = Running {
            unreadable: "sshd (pid 77)".into(),
            ..run.clone()
        };
        clear_unless(&home, &chats, now, &cannot_tell);
        assert!(
            scratch.join(&ended).exists(),
            "cleared with a process unread"
        );

        clear_unless(&home, &chats, now, &run);
        for gone in [
            scratch.join(&ended),
            claude.join("file-history").join(&ended),
            claude.join("session-env").join(&ended),
            claude.join(format!("debug/{ended}.txt")),
        ] {
            assert!(!gone.exists(), "{} is still there", gone.display());
        }
        for (why, s) in [
            ("a file in it is new", &busy),
            ("its session runs", &running),
            ("its chat was written lately", &talked),
            ("a restart continues its chat", &last),
        ] {
            assert!(
                scratch.join(s).join("scratchpad/deep/notes").exists(),
                "{why}"
            );
        }
        for stays in [
            chats.join(format!("-boxes-web-tree/{ended}.jsonl")),
            claude.join(format!("projects/-boxes-web-tree/{ended}/tool-results/a")),
            elsewhere.join(&ended).join("theirs"),
            scratch.join(id(6)),
        ]
        .iter()
        .chain(&by_hand)
        {
            assert!(stays.exists(), "{} went", stays.display());
        }
    }
}
