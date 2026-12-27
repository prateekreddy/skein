//! **What a box asks for, filed from inside it**: a package, write access to a repository, and which
//! agent session is asking (SKEIN-1518).
//!
//! `skein box-request package <box> <argv…>` is what the `sudo` shim runs, `skein box-request write
//! <box> <owner/name> [reason…]` what the `git` shim runs, and `skein-mcp`'s request tools run both,
//! so there is one path per queue: one validation, one collapse of a repeated ask, and one set of
//! sentences. `skein box-request session` prints the session an envelope is stamped with
//! ([`live_session`]).
//!
//! Filing is all this does. Nothing here grants anything: the owner answers in the cockpit, and the
//! host checks every name again, because the outbox is a directory a box can write without this.
//!
//! **The directory says whose request it is.** A request is one envelope
//! (`docs/designs/one-outbox.md` §2.2) at `.skein/outbox/<box>/<id>.json`. The start covers every
//! box's outbox with a read-only tmpfs and binds this box's alone back writable
//! (`fleet::binds::wall_binds`), so a request filed under another box's name is a write that fails
//! rather than an impersonation that succeeds, and an envelope has no box field at all. The name
//! argument is only a hint, and it comes before `$SKEIN_BOX` because the shims have it from the
//! start, while the variable is any process's to set.
//!
//! Runs in the box, as the box, so it reads nothing under skein's home and trusts nothing it finds.

use crate::state::access::{read_reason_path, read_token_path, reason_path, token_path};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The verb: `skein box-request <what> …`.
pub const VERB: &str = "box-request";

/// Filed, or the same ask is already open.
const FILED: i32 = 0;
/// Not an install command at all: the `sudo` shim says the usual thing.
const NOT_AN_ASK: i32 = 2;
/// Refused for what was asked.
const REFUSED: i32 = 3;
/// It was an ask and could not be filed, so nobody may be told to try again.
const NOT_FILED: i32 = 4;

/// What a request came to: the exit code, the lines for each stream, and the id of the request filed
/// or found, which is told to a caller that asks for it and read out of no sentence (SKEIN-1517).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Said {
    pub code: i32,
    pub out: Vec<String>,
    pub err: Vec<String>,
    pub id: Option<String>,
}

impl Said {
    fn no(code: i32, why: String) -> Said {
        Said {
            code,
            err: vec![why],
            ..Said::default()
        }
    }

    fn filed(id: &str, out: Vec<String>) -> Said {
        Said {
            code: FILED,
            out,
            id: Some(id.to_string()),
            ..Said::default()
        }
    }
}

/// Before the repository of a `write` ask: to read it and not push to it.
const READ_FLAG: &str = "--read";

/// A name in the box's environment, or nothing; one set to nothing is not set.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// What a request is filed from.
pub struct Asker<'a> {
    pub env: Env<'a>,
    /// The wait before a second look ([`Asker::settled`]).
    pub wait: &'a dyn Fn(),
}

/// Is this process `skein box-request`? The caller hands over the words after the verb.
pub fn run(args: &[String]) -> ! {
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let asker = Asker {
        env: &env,
        wait: &|| std::thread::sleep(std::time::Duration::from_millis(10)),
    };
    let said = match args.split_first() {
        Some((what, rest)) if what == "package" => asker.package(rest),
        Some((what, rest)) if what == "write" => asker.write(rest),
        Some((what, _)) if what == "session" => {
            if let Some(session) = live_session(&env) {
                println!("{session}");
            }
            std::process::exit(0)
        }
        _ => Said::no(
            2,
            format!("skein: {VERB} takes package, write or session, and is run by a box's tools"),
        ),
    };
    for line in &said.err {
        eprintln!("{line}");
    }
    for line in &said.out {
        println!("{line}");
    }
    if let (Some(id), Some(fd)) = (&said.id, env("SKEIN_REQUEST_ID_FD")) {
        tell_id(id, &fd);
    }
    std::process::exit(said.code)
}

/// The id, on the descriptor the caller named for it and left open, `$SKEIN_REQUEST_ID_FD`. The
/// shims name none.
fn tell_id(id: &str, fd: &str) {
    let Ok(fd) = fd.parse::<std::os::fd::RawFd>() else {
        return;
    };
    let line = format!("{id}\n");
    // SAFETY: a buffer and its length; a descriptor that is not open is an error, ignored.
    unsafe { libc::write(fd, line.as_ptr().cast(), line.len()) };
}

/// The fleet root as the box names it.
fn fleet_root(get: Env) -> String {
    get("SKEIN_FLEET_ROOT").unwrap_or_else(|| "/boxes".into())
}

/// **The agent session this box's engine names now**, or nothing (SKEIN-1951): the `session` of the
/// box's engine signal, `mod.json` in its own reports (SKEIN-1896), which the plugin's attention
/// module moves to the new session at a `/clear` or a resume. What an envelope's `session` is
/// stamped from, by the two requests here and by `skein-mcp`, because it is what the host judges an
/// answer late against (`transcript::session_ended`): stamped from anything else, the two can
/// disagree. `CLAUDE_CODE_SESSION_ID` is fixed when a process starts, and `skein-mcp` outlives a
/// `/clear`.
///
/// Nothing when the box or its reports are unknown, or the file is not the engine's own for this
/// box; the envelope then names no session, and no answer to it is late for its session's sake. The
/// reports are found as `box-self.sh`'s `skein_box_reports` finds them: a real directory, writable.
pub fn live_session(env: Env) -> Option<String> {
    let name = env("SKEIN_BOX")?.replace('/', "-");
    let dir = format!("{}/.skein/reports/{name}", fleet_root(env));
    let dir = Path::new(&dir);
    if !std::fs::symlink_metadata(dir).ok()?.is_dir() || !writable(dir) {
        return None;
    }
    let signal = json_at(&dir.join(crate::reports::ENGINE))?;
    let is = |field: &str, want: &str| signal.get(field).and_then(|v| v.as_str()) == Some(want);
    if !is("from", "mod") || !is("box", &name) {
        return None;
    }
    signal
        .get("session")?
        .as_str()
        .filter(|s| crate::outbox::session_is_nameable(s))
        .map(str::to_string)
}

/// The JSON in the regular file at `path`. A FIFO a box left there is not waited on.
fn json_at(path: &Path) -> Option<serde_json::Value> {
    std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// May this process write in `dir`, as the kernel answers it: a read-only mount says no whatever the
/// mode bits say.
fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(dir.as_os_str().as_bytes())
        // SAFETY: a NUL-terminated path.
        .is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0)
}

impl Asker<'_> {
    /// `look`, and once more after a moment when it finds nothing.
    ///
    /// **A file the host replaces can briefly look missing** (SKEIN-1553). The state and the outbox
    /// are on the virtiofs share, where a file being replaced by rename can fail to open for a
    /// moment (5 in 24,653 opens). A scan that takes that miss as final skips a live request and
    /// files a duplicate, or reads a live grant as ended.
    fn settled<T>(&self, look: impl Fn() -> Option<T>) -> Option<T> {
        look().or_else(|| {
            (self.wait)();
            look()
        })
    }

    /// The box asking: the argument, else `$SKEIN_BOX` for a call typed by hand.
    fn asking(&self, arg: Option<&String>) -> String {
        arg.filter(|b| !b.is_empty())
            .cloned()
            .or_else(|| (self.env)("SKEIN_BOX"))
            .unwrap_or_default()
    }

    /// `package <box> [--why <text>] <argv…>`: file what a box asked `sudo` to install.
    ///
    /// The names end on a command line that runs as root, so each is held to the host's own rule
    /// ([`crate::substrate::package_is_nameable`]) before it is filed: approving a request must not
    /// be a way to get an argument of somebody's choosing onto it.
    pub fn package(&self, args: &[String]) -> Said {
        let not_an_ask = Said {
            code: NOT_AN_ASK,
            ..Said::default()
        };
        let box_name = self.asking(args.first());
        let mut rest = args.get(1..).unwrap_or_default();
        // What the box wants it for, from `skein_request_package` (SKEIN-1061): first and only
        // first, so it is never taken for one of sudo's own options. One line, as the card shows it.
        let mut why = String::new();
        if rest.first().is_some_and(|w| w == "--why") {
            why = rest.get(1).cloned().unwrap_or_default();
            why = why.replace(['\r', '\n'], " ");
            rest = rest.get(2..).unwrap_or_default();
        }
        // sudo's own options are not the command's, nor the tool's its verb.
        let mut words = rest.iter().skip_while(|w| w.starts_with('-'));
        let kind = match words.next().map(String::as_str) {
            Some("apt" | "apt-get") => "apt",
            Some("npm") => "npm",
            Some("playwright") => "playwright",
            _ => return not_an_ask,
        };
        let mut words = words.skip_while(|w| w.starts_with('-'));
        match (kind, words.next().map(String::as_str)) {
            (_, Some("install")) | ("npm", Some("i" | "add")) => {}
            _ => return not_an_ask,
        }
        let packages: Vec<&str> = words
            .map(String::as_str)
            .filter(|w| !w.starts_with('-'))
            .collect();
        if let Some(bad) = packages
            .iter()
            .find(|p| !crate::substrate::package_is_nameable(kind, p))
        {
            return Said::no(
                REFUSED,
                format!("skein: '{bad}' is not a package name that can be asked for"),
            );
        }
        if packages.is_empty() {
            return not_an_ask;
        }
        if kind == "playwright" && packages.len() != 1 {
            return Said::no(
                REFUSED,
                "skein: ask for one browser at a time, like chromium@1.56.1".into(),
            );
        }
        let outbox = match self.outbox(&box_name) {
            Ok(dir) => dir,
            Err(why) => return Said::no(NOT_FILED, why),
        };

        // What it would install is what a request is, in no order, so a stuck agent that asks again
        // is one decision to make. The same ask from another box is the host's to merge
        // (`substrate::merged_cards`).
        let sorted = |names: &mut Vec<&str>| {
            names.sort_unstable();
            names.dedup();
        };
        let mut wanted = packages.clone();
        sorted(&mut wanted);
        let queue = crate::substrate::KIND;
        let mine = self.asked(&outbox, queue);
        for (id, body) in &mine {
            let mut names: Vec<&str> = body
                .get("packages")
                .and_then(|p| p.as_array())
                .map(|p| p.iter().filter_map(|n| n.as_str()).collect())
                .unwrap_or_default();
            sorted(&mut names);
            if manager(body) != kind || names != wanted {
                continue;
            }
            if let Some(open) = self.open(queue, id) {
                let line = format!(
                    "skein: already asked for ({}) — request {id} is {open}.",
                    packages.join(" ")
                );
                return Said::filed(id, vec![line]);
            }
        }
        // One browser at a time per box (SKEIN-1341): skein fetches them without the owner, so this
        // is what keeps one box from queueing the whole of Playwright's history.
        let browser = |(id, body): &&(String, serde_json::Value)| {
            manager(body) == "playwright" && self.open(queue, id).is_some()
        };
        if kind == "playwright" {
            if let Some((id, _)) = mine.iter().find(browser) {
                return Said::no(
                    REFUSED,
                    format!(
                        "skein: this box already has a browser request waiting ({id}). Ask again \
                         once it is answered."
                    ),
                );
            }
        }

        let body = serde_json::json!({"manager": kind, "packages": packages, "why": why});
        let id = match self.file(&outbox, "p-", queue, body) {
            Ok(id) => id,
            Err(why) => return Said::no(NOT_FILED, why),
        };
        let names = packages.join(" ");
        let lines = if kind == "playwright" {
            vec![
                format!("skein: asked the fleet for {names}. Request {id} is pending."),
                "skein: skein fetches it for every box, with no approval needed. Until then, npx \
                 playwright install still downloads it for this box alone."
                    .into(),
            ]
        } else {
            vec![
                format!(
                    "skein: asked the fleet for {kind} ({names}). Request {id} is pending approval."
                ),
                "skein: it installs for every box once approved in the cockpit; nothing is \
                 installed yet."
                    .into(),
            ]
        };
        Said::filed(&id, lines)
    }

    /// `write <box> [--read] <owner/name> [reason…]`: ask for write access to another repository, or
    /// with `--read` to read it and not push to it.
    ///
    /// The box holds a token for its own repo and a read-only one for everything else, so a push
    /// elsewhere has no credential to make it with whatever this queue says. The request exists so
    /// the refusal has somewhere to go.
    pub fn write(&self, args: &[String]) -> Said {
        let box_name = self.asking(args.first());
        let reading = args.get(1).is_some_and(|a| a == READ_FLAG);
        let words = args.get(1 + usize::from(reading)..).unwrap_or_default();
        let repo = words.first().map(String::as_str).unwrap_or_default();
        if box_name.is_empty() || repo.is_empty() {
            return Said::no(
                NOT_FILED,
                format!("usage: skein {VERB} write <box> [{READ_FLAG}] <owner/name> [reason…]"),
            );
        }
        let reason = words[1..].join(" ");
        if !crate::gitgate::slug_is_nameable(repo) {
            // **A box of a repo that lives only on this machine asking for its own repo**
            // (SKEIN-1674). It has no GitHub name, so what such a box names for it is its id, its
            // `origin` or the master copy's path. It already pushes there, and no grant could add
            // anything. The variable is the box's to set, and setting it only turns away its own ask.
            if let Some(master) = (self.env)("SKEIN_BOX_MASTER") {
                return Said::no(
                    REFUSED,
                    format!(
                        "skein: this box's repo lives only on this machine, so there is no write \
                         access to ask for: the box already pushes to it (`git push origin` sends \
                         to its master copy at {master}). To write to a repository on GitHub, name \
                         it as owner/name."
                    ),
                );
            }
            return Said::no(
                REFUSED,
                format!("skein: '{repo}' is not a repository name (expected owner/name)"),
            );
        }
        let outbox = match self.outbox(&box_name) {
            Ok(dir) => dir,
            Err(why) => return Said::no(NOT_FILED, why),
        };

        // One open ask per box and repository. **A `granted` one counts only while its grant is live
        // here** (SKEIN-1495): the inbox says `granted` until the owner revokes it, and nothing
        // answers again when a 24-hour grant lapses. What the box can see is what the host keeps
        // true on every refresh, a token file for the repository or the line saying why a live grant
        // has none; neither means it ended, and this asks again. Only their presence is asked. A box
        // told of no token directory has nothing to check against, and the ask counts.
        //
        // **An ask to read and one to push are two asks.** One waiting does not stand in for the
        // other, and a grant for reading only does not stand in for one to push, so a push after it
        // asks. One to push reads as well, so with it there is nothing left to ask for.
        let queue = crate::gitgate::KIND;
        let what = if reading { "read" } else { "write" };
        let mut lines = Vec::new();
        for (id, body) in &self.asked(&outbox, queue) {
            let (asked_for, to_read) = match body.get("reads") {
                Some(slug) => (slug, true),
                None => (&body["repo"], false),
            };
            if !asked_for
                .as_str()
                .is_some_and(|asked| crate::gitgate::same_repo(asked, repo))
            {
                continue;
            }
            let Some(open) = self.open(queue, id) else {
                continue;
            };
            if open == "granted" {
                let tokens = (self.env)("SKEIN_GIT_TOKENS").map(PathBuf::from);
                let live = |one_of: [PathBuf; 2]| {
                    one_of
                        .into_iter()
                        .any(|p| self.settled(|| is_there(&p).then_some(())).is_some())
                };
                let (pushes, reads) = match &tokens {
                    None => (true, true),
                    Some(t) => (
                        live([token_path(t, repo), reason_path(t, repo)]),
                        live([read_token_path(t, repo), read_reason_path(t, repo)]),
                    ),
                };
                if !pushes && !(reading && reads) {
                    lines = vec![match reads {
                        true => format!(
                            "skein: request {id} for {repo} was granted for reading only, so this \
                             box cannot push there — asking to push."
                        ),
                        false => format!(
                            "skein: request {id} for {repo} was granted, but that grant has ended \
                             (expired or revoked) — asking again."
                        ),
                    }];
                    continue;
                }
            } else if to_read != reading {
                continue;
            }
            let line = format!("skein: already asked to {what} {repo} — request {id} is {open}.");
            return Said::filed(id, vec![line]);
        }

        // Under a name of its own, so the version before reading only never takes it for a push
        // (`gitgate::request_of`).
        let body = match reading {
            true => serde_json::json!({"reads": repo, "reason": reason}),
            false => serde_json::json!({"repo": repo, "reason": reason}),
        };
        match self.file(&outbox, "w-", queue, body) {
            Ok(id) => {
                lines.push(format!(
                    "skein: asked to {what} {repo}. Request {id} is pending approval in the cockpit."
                ));
                Said::filed(&id, lines)
            }
            Err(why) => Said {
                out: lines,
                ..Said::no(NOT_FILED, why)
            },
        }
    }

    /// This box's own outbox, or why nothing can be filed. The name is a path component before it is
    /// anything else, so it is checked as one. A box with no outbox was started before boxes had
    /// one, and skein reads requests nowhere else (SKEIN-1517), so it is refused with the way out.
    fn outbox(&self, box_name: &str) -> Result<PathBuf, String> {
        if !crate::util::valid_name(box_name) {
            return Err(format!(
                "skein: '{box_name}' is not a box name, so there is no queue to file this in."
            ));
        }
        let dir = format!("{}/.skein/outbox/{box_name}", fleet_root(self.env));
        let dir = PathBuf::from(dir);
        if !dir.is_dir() {
            return Err(format!(
                "skein: {box_name} has no outbox, because it was started before boxes had one, and \
                 skein reads requests nowhere else, so this one could not be filed. Restarting the \
                 box gives it an outbox."
            ));
        }
        if !writable(&dir) {
            return Err(format!(
                "skein: the request could not be recorded — {} is not writable from inside a box.",
                dir.display()
            ));
        }
        Ok(dir)
    }

    /// The requests of one kind in this box's outbox, `(id, body)`, in the order of their names.
    fn asked(&self, outbox: &Path, kind: &str) -> Vec<(String, serde_json::Value)> {
        let mut ids: Vec<String> = std::fs::read_dir(outbox)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !n.starts_with('.'))
            .filter_map(|n| n.strip_suffix(".json").map(str::to_string))
            .collect();
        ids.sort_unstable();
        ids.into_iter()
            .filter_map(|id| {
                let mut asked = self.settled(|| json_at(&outbox.join(format!("{id}.json"))))?;
                let ours = asked.get("schema").and_then(|s| s.as_u64())
                    == Some(crate::outbox::SCHEMA)
                    && asked.get("kind").and_then(|k| k.as_str()) == Some(kind);
                ours.then(|| (id, asked["body"].take()))
            })
            .collect()
    }

    /// What skein last answered request `id` in `queue`, when that leaves it open: no answer yet
    /// (`waiting`), `received` or `granted`.
    ///
    /// The state is the answer's file name in the box's read-only inbox (`mailbox::write_answer`),
    /// never a field of the request, which is the box's to write. With no inbox to read, nothing is
    /// open, so a box is never told "already asked" about an ask skein may have answered.
    fn open(&self, queue: &str, id: &str) -> Option<String> {
        let inbox = Path::new(&(self.env)("SKEIN_STATE")?).join("inbox");
        let prefix = format!("answer.{queue}.{id}.");
        let mut said: Vec<String> = std::fs::read_dir(inbox)
            .ok()?
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|n| {
                let state = n.strip_prefix(&prefix)?.strip_suffix(".json")?;
                Some(state.to_string())
            })
            .collect();
        said.sort_unstable();
        let state = said.pop().unwrap_or_else(|| "waiting".into());
        matches!(state.as_str(), "waiting" | "received" | "granted").then_some(state)
    }

    /// One new envelope in the outbox, and its id. Named only once it is whole: skein reads this
    /// directory, and a half-written request would be refused rather than arrive a moment later. A
    /// name starting with a dot is one skein never reads.
    fn file(
        &self,
        outbox: &Path,
        prefix: &str,
        kind: &str,
        body: serde_json::Value,
    ) -> Result<String, String> {
        use std::os::unix::fs::OpenOptionsExt;
        let not = |what: &str, e: std::io::Error| {
            format!("skein: the request could not be recorded — it could not be {what}: {e}")
        };
        let mut random = [0u8; 4];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut random))
            .map_err(|e| not("given an id", e))?;
        let id = format!("{prefix}{:08x}", u32::from_be_bytes(random));
        // The box's own clock, trusted for nothing.
        let at = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let mut envelope = serde_json::json!({
            "schema": crate::outbox::SCHEMA, "id": id, "kind": kind, "at": at, "body": body,
        });
        if let Some(session) = live_session(self.env) {
            envelope["session"] = session.into();
        }
        let tmp = outbox.join(format!(".tmp.{id}"));
        let done = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&tmp)
            .and_then(|mut f| {
                use std::os::unix::fs::PermissionsExt;
                f.write_all(envelope.to_string().as_bytes())?;
                // Whatever the box's umask: skein reads it from outside.
                f.set_permissions(std::fs::Permissions::from_mode(0o644))
            })
            .map_err(|e| not("written", e))
            .and_then(|()| {
                std::fs::rename(&tmp, outbox.join(format!("{id}.json")))
                    .map_err(|e| not("put in place", e))
            });
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done.map(|()| id)
    }
}

/// Whether the file is there, in whatever case its name is spelled: GitHub reads two spellings of a
/// repository's name as one, and the host names each file as the repo was added or granted.
fn is_there(file: &Path) -> bool {
    let same = |n: &std::ffi::OsStr| file.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n));
    file.exists()
        || file
            .parent()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .is_some_and(|there| there.flatten().any(|e| same(&e.file_name())))
}

/// Which installer a package request's body names.
fn manager(body: &serde_json::Value) -> &str {
    body.get("manager").and_then(|m| m.as_str()).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::tempdir;
    use std::cell::Cell;

    fn write(at: PathBuf, body: &str) {
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, body).unwrap();
    }

    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_string).collect()
    }

    /// **A file the host is replacing is looked at twice before it is believed gone** (SKEIN-1553):
    /// a request already in the outbox, a granted one's token, and the line saying why it has none.
    /// The wait puts the file there, as the rename finishing would.
    ///
    /// What makes it fail: any of the three reduced to one look. The request is then filed a second
    /// time, and a live grant is called ended.
    #[test]
    fn a_file_that_arrives_during_the_second_look_is_found() {
        for (what, repo_file) in [
            ("the request", "fleet/.skein/outbox/web-main/w-1.json"),
            ("its token", "tokens/acme%2Fthing"),
            ("why it has no token", "tokens/why/acme%2Fthing"),
        ] {
            let dir = tempdir();
            let at = |rel: &str| -> PathBuf { dir.join(rel) };
            let asked = r#"{"schema":1,"id":"w-1","kind":"write","body":{"repo":"acme/thing"}}"#;
            let request = at("fleet/.skein/outbox/web-main/w-1.json");
            write(request.clone(), asked);
            write(at("state/inbox/answer.write.w-1.granted.json"), "{}");
            std::fs::create_dir_all(at("tokens/why")).unwrap();
            let late = at(repo_file);
            if what == "the request" {
                write(at("tokens/acme%2Fthing"), "");
                // Half-way through being replaced: its name is listed and it does not open.
                std::fs::remove_file(&request).unwrap();
                std::os::unix::fs::symlink("nowhere", &request).unwrap();
            }
            let waits = Cell::new(0);
            let env = |name: &str| {
                let of = |rel: &str| Some(at(rel).to_string_lossy().into_owned());
                match name {
                    "SKEIN_FLEET_ROOT" => of("fleet"),
                    "SKEIN_STATE" => of("state"),
                    "SKEIN_GIT_TOKENS" => of("tokens"),
                    _ => None,
                }
            };
            let wait = || {
                waits.set(waits.get() + 1);
                let last = what != "why it has no token" || waits.get() == 2;
                if last && !late.is_file() {
                    let _ = std::fs::remove_file(&late);
                    write(late.clone(), if what == "the request" { asked } else { "" });
                }
            };
            let said = Asker {
                env: &env,
                wait: &wait,
            }
            .write(&words("web-main acme/thing"));
            assert_eq!(said.id.as_deref(), Some("w-1"), "{what}: {said:?}");
            assert_eq!(
                said.out,
                ["skein: already asked to write acme/thing — request w-1 is granted."],
                "{what}"
            );
            assert!(waits.get() > 0, "{what}: found without a second look");
        }
    }

    /// **The session is the one this box's engine names, in this box's own reports, or none.**
    ///
    /// What makes it fail: a signal the engine did not write, or that names another box, believed; a
    /// session that is not one stamped into an envelope, which the host then refuses; reports
    /// reached through a link.
    #[test]
    fn the_session_asking_is_the_one_the_boxs_engine_names() {
        let dir = tempdir();
        let reports: PathBuf = dir.join(".skein/reports");
        let root = dir.to_string_lossy().into_owned();
        let ask = |name: Option<&str>| {
            live_session(&|n| match n {
                "SKEIN_FLEET_ROOT" => Some(root.clone()),
                "SKEIN_BOX" => name.map(str::to_string),
                _ => None,
            })
        };
        let mine = reports.join("web-main/mod.json");
        for (body, session) in [
            (
                r#"{"from":"mod","box":"web-main","session":"s-1_a"}"#,
                Some("s-1_a"),
            ),
            (r#"{"from":"hook","box":"web-main","session":"s-1"}"#, None),
            (r#"{"from":"mod","box":"api-main","session":"s-1"}"#, None),
            (r#"{"from":"mod","box":"web-main","session":"../s"}"#, None),
            (r#"{"from":"mod","box":"web-main","session":7}"#, None),
            (r#"{"from":"mod","box":"web-main"}"#, None),
            ("not json", None),
        ] {
            write(mine.clone(), body);
            assert_eq!(ask(Some("web-main")).as_deref(), session, "{body}");
        }
        write(mine, r#"{"from":"mod","box":"web-main","session":"s-1"}"#);
        assert_eq!(ask(None), None, "a process that names no box");
        assert_eq!(ask(Some("api-main")), None, "a box with no reports");
        write(
            reports.join("real/mod.json"),
            r#"{"from":"mod","box":"linked","session":"s-1"}"#,
        );
        std::os::unix::fs::symlink("real", reports.join("linked")).unwrap();
        assert_eq!(ask(Some("linked")), None, "reports through a link");
    }
}
