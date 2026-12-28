//! Each box's host-side state directory, `boxes/<box>/` under the skein home, and what lives in it.
//! The launcher binds the directory read-only into its box, at `$SKEIN_STATE`, and binds the
//! agent's conversations back read-write at their own path, so what is here is what skein tells a
//! box and what a box's agent wrote. What skein *decides* about a box is not here but in
//! `state::declared`, which no box can reach at all.
//!
//! One function per path, each given the home. The caller has checked the box's name: a name is
//! one path component, so nothing here can climb out of `boxes/`.

use std::path::{Path, PathBuf};

/// Every box's state directory: `boxes/`.
///
/// Where boxes keep the state that must outlive the sandbox, on the **host**.
///
/// A host path, mounted into the sandbox at that same absolute path — so this one string addresses
/// it from both sides, exactly as a repo store does. The *parent* is mounted, so a box added later
/// needs no recreate.
///
/// Distinct from a repo's store on purpose: this is per-box and skein-owned, not project-scoped
/// shared data, so nothing here crosses between boxes and it is not somewhere the user puts files.
pub fn root(home: &Path) -> PathBuf {
    home.join("boxes")
}

/// Box `name`'s state directory: `boxes/<name>/`.
///
/// One box's durable host-side state directory — **which the box reads and does not write.**
///
/// The doc here said "and the box can write it" for a long time and had stopped being true. The
/// launcher covers the state parent with a tmpfs and binds this directory back `--ro-bind`
/// (`box-session.sh`, the state cover), and `tests/isolation_bwrap/` reads it back from a real
/// namespace as `see` rather than `write`. What the box writes are its conversation and
/// transcripts, and those reach it through a *different, read-write* mount of the same directories
/// at `$HOME/.claude/projects` — a separate mount, so read-only here
/// costs nothing there. `git-tokens/` is the other half and is the reason: the host mints and
/// places those, and a box that could write this path could write itself a token for a repository
/// it was never given.
///
/// It is still the wrong home for anything skein *decides*, which is what `state::declared` exists
/// for, and the read-only bind is what makes putting one back here impossible rather than merely
/// discouraged (SKEIN-7). Reported state here; declared state there (architecture §2.1).
pub fn of_box(home: &Path, name: &str) -> PathBuf {
    root(home).join(name)
}

/// The box's inbox, which skein writes its answers into: `boxes/<name>/inbox/`.
pub fn inbox(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("inbox")
}

/// The box's agent conversations, bound back read-write into the box:
/// `boxes/<name>/claude-projects/`.
pub fn projects(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("claude-projects")
}

/// The owner's record of the box's standing rules, which the box reads as
/// `$SKEIN_STATE/rules.jsonl`.
pub fn rules(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("rules.jsonl")
}

/// The owner's answers to the box's permission prompts, one file each:
/// `boxes/<name>/permission/`.
pub fn permission(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("permission")
}

/// Which work-tracking connection the box was set to: `boxes/<name>/tracking`.
pub fn tracking(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("tracking")
}

/// Where the box's work-tracking token was minted, so it is revoked there:
/// `boxes/<name>/tracking-minted`.
pub fn tracking_minted(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("tracking-minted")
}

/// The repository the box was made for, by its id: `boxes/<name>/repo-id`.
pub fn repo_id(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("repo-id")
}

/// The address of that repository, for conversations that outlived their box and the copy of the
/// repo that was deleted here: `boxes/<name>/repo-url`.
pub fn repo_url(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("repo-url")
}

/// The box's git tokens, one file per repository (`state::access` names the files):
/// `boxes/<name>/git-tokens/`.
pub fn git_tokens(home: &Path, name: &str) -> PathBuf {
    crate::state::access::tokens_dir(&of_box(home, name))
}

/// Whether the launcher put the box's session behind the signal wall at its last start, as it left
/// it: `boxes/<name>/signals.state`.
pub fn signals_state(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("signals.state")
}

/// The name of [`gh_broker_route`] in a box's state directory.
pub const GH_BROKER_ROUTE: &str = "ghbroker.route";

/// How the box's running namespace reaches GitHub, as its last start left it
/// (SKEIN-2024): `boxes/<name>/ghbroker.route`, `broker` or `direct`, or skein's `expect-broker` or
/// `expect-direct` between deciding a start and the start answering. Read by
/// `ghbroker::routed`.
pub fn gh_broker_route(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join(GH_BROKER_ROUTE)
}

/// The box's memory ceiling, as the launcher left it at its last start: `boxes/<name>/limits.state`.
pub fn limits_state(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("limits.state")
}

/// Which folder of the fleet a start made for the box: `boxes/<name>/folder`, written by
/// `fleet::leftover`.
pub fn folder(home: &Path, name: &str) -> PathBuf {
    of_box(home, name).join("folder")
}

/// A copy of the box saved out of the sandbox by run `run`: `boxes/<name>/<run>.tar`.
pub fn archive(home: &Path, name: &str, run: &str) -> PathBuf {
    of_box(home, name).join(format!("{run}.tar"))
}

/// The box's resource signal, which its plugin's hooks read: `boxes/<name>/signals/resources.json`.
pub fn resource_signal(home: &Path, name: &str) -> PathBuf {
    signal_in(&of_box(home, name))
}

/// [`resource_signal`] for a state directory already in hand.
pub fn signal_in(state: &Path) -> PathBuf {
    state.join("signals").join("resources.json")
}

/// Whether the resource signal in state directory `state` asks the box to free memory: an ask of
/// kind `memory` in it. A signal not there, or not one, asks nothing.
///
/// The signal's whole type, and its writer, are `resource_signal`'s; this is the one field read
/// outside it (`jobs`, which holds a box's queued jobs while it is asked), read through the part of
/// the type it needs so that the reader does not depend on the writer and through it on `fleet`.
pub fn asked_to_free_memory(state: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Asks {
        #[serde(default)]
        asks: Vec<Kind>,
    }
    #[derive(serde::Deserialize)]
    struct Kind {
        #[serde(default)]
        kind: String,
    }
    std::fs::read_to_string(signal_in(state))
        .ok()
        .and_then(|t| serde_json::from_str::<Asks>(&t).ok())
        .is_some_and(|s| s.asks.iter().any(|a| a.kind == "memory"))
}

/// What the box's agent is told of a restart to come, beside its resource signal:
/// `boxes/<name>/signals/notice.json` ([`super::notice::Told`]).
pub fn notice_in(state: &Path) -> PathBuf {
    signal_in(state).with_file_name("notice.json")
}

/// The box's own spend, which an older skein wrote and nothing reads:
/// `boxes/<name>/signals/usage.json`.
fn old_spend_in(state: &Path) -> PathBuf {
    signal_in(state).with_file_name("usage.json")
}

/// Remove each box's [`old_spend_in`], at the server's start, since a box can still read that old
/// figure as its spend. The lines to log; none once no box has one.
pub fn remove_old_spend(home: &Path) -> Vec<String> {
    let states = std::fs::read_dir(root(home))
        .into_iter()
        .flatten()
        .flatten();
    states
        .map(|entry| old_spend_in(&entry.path()))
        .filter_map(|at| match std::fs::remove_file(&at) {
            Ok(()) => Some(format!("removed {}, which nothing reads", at.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => None,
            Err(e) => Some(format!("{} could not be removed: {e}", at.display())),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A memory ask in a box's resource signal is read as one, and nothing else is.** `jobs`
    /// holds the box's queued work while it is asked; the signal is written by `resource_signal`
    /// in the shape below, its `asks` beside fields this reader never needs.
    ///
    /// What would make it fail: the reader looking at another file, another field, or another
    /// kind, or a signal it cannot read answering yes.
    #[test]
    fn a_memory_ask_in_the_resource_signal_is_read_as_one() {
        let state = crate::testutil::tempdir();
        assert!(!asked_to_free_memory(&state), "no signal asks nothing");
        let signal = signal_in(&state);
        std::fs::create_dir_all(signal.parent().unwrap()).unwrap();
        let write = |asks: &str| {
            let text = format!(
                r#"{{"at":"2026-12-16T09:00:00Z","disk":{{"used_pct":40}},"asks":{asks}}}"#
            );
            std::fs::write(&signal, text).unwrap();
        };
        write(r#"[{"kind":"disk","why":"","amount":10,"since":"x"}]"#);
        assert!(
            !asked_to_free_memory(&state),
            "a disk ask is not a memory ask"
        );
        write(
            r#"[{"kind":"disk","amount":10,"since":"x"},{"kind":"memory","why":"w","amount":90,"since":"x"}]"#,
        );
        assert!(asked_to_free_memory(&state));
        std::fs::write(&signal, "{not json").unwrap();
        assert!(
            !asked_to_free_memory(&state),
            "a signal that is not one asks nothing"
        );
    }

    /// **The spend an older skein left in each box's signals goes, and nothing beside it does.**
    ///
    /// What would make it fail: the file left, or a box's signals or conversation taken with it.
    #[test]
    fn the_old_spend_goes_from_every_box_and_nothing_else_does() {
        let home = crate::testutil::tempdir();
        let kept = |name: &str| {
            [
                resource_signal(&home, name),
                projects(&home, name).join("t"),
            ]
        };
        let old = |name: &str| home.join("boxes").join(name).join("signals/usage.json");
        for name in ["web-a", "web-b"] {
            for at in kept(name).into_iter().chain([old(name)]) {
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(at, "{}").unwrap();
            }
        }
        std::fs::write(root(&home).join("a-file"), "").unwrap();
        assert_eq!(remove_old_spend(&home).len(), 2);
        for name in ["web-a", "web-b"] {
            assert!(!old(name).exists() && kept(name).iter().all(|at| at.exists()));
        }
        assert_eq!(remove_old_spend(&home), Vec::<String>::new());
    }

    /// **Every part of a box's state is under that box's directory, at the name its readers
    /// expect.** The plugin and the kit read these names from inside the box (`$SKEIN_STATE/inbox`,
    /// `rules.jsonl`, `permission/`, `signals/resources.json`), so a rename here is a box that
    /// reads nothing.
    ///
    /// What would make it fail: any of the names changed, or a part placed outside the box's own
    /// directory.
    #[test]
    fn each_part_of_a_box_is_under_its_own_directory() {
        let home = Path::new("/h");
        let at = |p: PathBuf| p.strip_prefix("/h/boxes/web-main").unwrap().to_path_buf();
        assert_eq!(root(home), Path::new("/h/boxes"));
        assert_eq!(at(inbox(home, "web-main")), Path::new("inbox"));
        assert_eq!(at(projects(home, "web-main")), Path::new("claude-projects"));
        assert_eq!(at(rules(home, "web-main")), Path::new("rules.jsonl"));
        assert_eq!(at(permission(home, "web-main")), Path::new("permission"));
        assert_eq!(at(tracking(home, "web-main")), Path::new("tracking"));
        assert_eq!(
            at(tracking_minted(home, "web-main")),
            Path::new("tracking-minted")
        );
        assert_eq!(at(repo_id(home, "web-main")), Path::new("repo-id"));
        assert_eq!(at(repo_url(home, "web-main")), Path::new("repo-url"));
        assert_eq!(at(git_tokens(home, "web-main")), Path::new("git-tokens"));
        assert_eq!(
            at(signals_state(home, "web-main")),
            Path::new("signals.state")
        );
        assert_eq!(
            at(limits_state(home, "web-main")),
            Path::new("limits.state")
        );
        assert_eq!(
            at(gh_broker_route(home, "web-main")),
            Path::new("ghbroker.route")
        );
        assert_eq!(
            at(resource_signal(home, "web-main")),
            Path::new("signals/resources.json")
        );
    }
}
