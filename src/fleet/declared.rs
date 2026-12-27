//! What skein decides about a box — privileged, uncovered, identity, disk allowance — kept
//! where the box itself cannot write it.

use super::*;

/// Is this the workshop box — the one that may see every box's files and act at fleet scope?
///
/// Ordinary boxes get a mount namespace that hides the other boxes' directories, and an empty file
/// over the fleet agent's token. That is right for a box doing a repo's work and wrong for the box
/// used to debug and extend skein itself, which needs to read the fleet to be any use at all.
///
/// **Off unless the file says exactly `1`.** Anything else — absent, empty, half-written, corrupted
/// — is off, because the two failure directions are nothing like each other: guessing "privileged"
/// hands one box every other box's credentials, and guessing "ordinary" costs a restart.
pub fn box_is_privileged(name: &Name) -> bool {
    crate::state::declared::is_on(&skein_home(), name.as_str(), "privileged")
}

/// Make `name` the workshop box, or return it to being ordinary. Takes effect at its **next start**:
/// a namespace is built when a box comes up, and a running box already has the one it was given.
///
/// Deliberately not exclusive — skein does not clear the flag on other boxes when one is set. Two
/// privileged boxes is a thing someone may want and the cockpit shows plainly; silently un-privileging
/// a box someone is working in, because they ticked a box elsewhere, is not.
pub fn set_box_privileged(name: &Name, on: bool) -> Result<(), String> {
    crate::state::declared::turn(&skein_home(), name.as_str(), "privileged", on)
}

/// Has somebody deliberately allowed this box to start with no mount cover?
///
/// The other half of [`refuse_if_uncovered`]. An uncovered box reaches every other repository's
/// store and work tree, and on a fleet whose state sits on a mounted volume it reaches the volume
/// holding `credentials/`, `api-token` and `github-pats/` — the same reach the workshop box has,
/// and until now the only difference between them was that the workshop box was *chosen*. So it is
/// chosen here too, through the same machinery and for the same reason: **`declared/`, not the
/// box's own state directory** (docs/decisions/a-box-is-covered-not-enumerated.md, R8). A box that could write this file could hand itself the
/// fleet, which is exactly the vulnerability [`box_declared`] exists to have closed.
///
/// **Off unless the file says exactly `1`**, like [`box_is_privileged`] and by the same argument:
/// guessing "allowed" starts an exposed box silently, and guessing "not" costs one command.
///
/// Harmless once stale. It is only ever read for a box that is *already* uncovered, so a box that
/// later matches a repository is covered whatever this says, and nothing has to clear it.
pub fn uncovered_is_allowed(name: &Name) -> bool {
    crate::state::declared::is_on(&skein_home(), name.as_str(), "uncovered")
}

/// The switch for [`allow_uncovered`] in the box's settings, as the refusal and the settings name it.
pub const START_UNCOVERED: &str = "Start uncovered";

/// Let `name` start with no mount cover, or take that permission away.
///
/// Written by `skein start <box> --uncovered`, or by the [`START_UNCOVERED`] switch on the box's
/// settings in the cockpit (`POST /api/boxes/<name>/settings`, SKEIN-863) — the two deliberate
/// acts [`refuse_if_uncovered`] names. It persists on purpose: the refusal is met once, and every later restart, attach and
/// heal of that box would otherwise meet it again with no way to answer from where the person is
/// standing — `ensure_box_session` runs inside the server, where nobody is typing flags.
pub fn allow_uncovered(name: &Name, on: bool) -> Result<(), String> {
    crate::state::declared::turn(&skein_home(), name.as_str(), "uncovered", on)
}

/// Where skein keeps what it has **decided** about a box, as opposed to what the box reports.
///
/// Host-only, and never in [`fleet_mounts`] — so it is not merely covered inside a box's namespace,
/// it is not in the sandbox at all. That is the difference between this and a bind a box could be
/// handed by a launcher that skipped a cover.
///
/// **Why it is a separate directory and not a file mode.** Four security-deciding answers used to
/// live in `box_state`, beside the conversation, in a directory the box writes read-write:
/// `privileged`, `git-scope`, `disk` and `identity`. From inside any box, `echo 1 > .../privileged`
/// made it the workshop box at its next start — every isolation bind skipped and the fleet agent's
/// token readable, which runs scripts as root at fleet scope and reaches every other box's
/// credentials and conversations. `git-scope` was the same shape for the account-wide GitHub token,
/// `disk` for its own allowance on a shared disk, `identity` for who it commits as.
///
/// None of those was a bug in how the file was read. Each was a decision stored where the party it
/// constrains could write it, so the fix is where it lives rather than how it is parsed.
pub fn box_declared(name: &Name) -> std::path::PathBuf {
    crate::state::declared::of_box(&skein_home(), name.as_str())
}

/// Read one declared answer, or `None`.
///
/// Only from `declared/`. A value left at the old path in the box's state directory is **not
/// read, not migrated and not mentioned**: any box could have written any of those files at any
/// point before the split, so a value found there proves nothing about who chose it. The cost is
/// that someone re-ticks a setting; the cost of trusting it is the workshop box.
pub fn declared_read(name: &Name, flag: &str) -> Option<String> {
    crate::state::declared::read(&skein_home(), name.as_str(), flag)
}

pub(crate) fn declared_write(name: &Name, flag: &str, body: &[u8]) -> Result<(), String> {
    crate::state::declared::write(&skein_home(), name.as_str(), flag, body)
}

/// [`declared_write`] that never replaces: `Ok(false)` when `flag` is already there, which is
/// left as it was (`util::write_once`). For a record that is written once, an owner's decision.
pub(crate) fn declared_write_once(name: &Name, flag: &str, body: &[u8]) -> Result<bool, String> {
    crate::state::declared::write_once(&skein_home(), name.as_str(), flag, body)
}

pub(crate) fn declared_clear(name: &Name, flag: &str) -> Result<(), String> {
    crate::state::declared::clear(&skein_home(), name.as_str(), flag)
}

/// This box's disk allowance in MiB: its own if it has one, else the fleet-wide default, `None` for
/// unlimited. Read at every check, so changing it takes effect on the next refresh — no restart.
///
/// Its own that cannot be read is not no limit, which nobody chose: the default stands in for it, and
/// [`box_disk_problem`] says so. A box over an allowance is told and asked, and is stopped in nothing
/// for it, so a default smaller than what was meant costs the box no work.
pub fn box_disk_limit(name: &Name) -> Option<u64> {
    match own_disk_limit(name) {
        Ok(Some(own)) => own,
        Ok(None) | Err(_) => super::limits::default_box_disk_mib(),
    }
}

/// The allowance the owner gave this box, `Some(None)` for the whole disk and `None` for none of its
/// own, or why what is stored cannot be read.
fn own_disk_limit(name: &Name) -> Result<Option<Option<u64>>, String> {
    let stored = crate::state::declared::read_or_why(&skein_home(), name.as_str(), "disk")
        .map_err(|e| format!("cannot be read ({e})"))?;
    match stored.as_deref().map(str::trim) {
        None => Ok(None),
        // An empty override is a decision — this box is allowed to use the whole disk.
        Some("") => Ok(Some(None)),
        Some(v) => match parse_mib(v).filter(|mib| *mib > 0) {
            Some(mib) => Ok(Some(Some(mib))),
            None => Err(format!("is {v:?}, which is not a size")),
        },
    }
}

/// What is wrong with the disk share stored for this box, and what is used instead.
pub fn box_disk_problem(name: &Name) -> Option<String> {
    let why = own_disk_limit(name).err()?;
    Some(format!(
        "{name}'s own disk share {why}. It has the fleet's share until it is set again, in the box's \
         settings."
    ))
}

/// Give one box a different allowance, or hand it back to the default. Takes effect immediately.
pub fn set_box_disk_limit(name: &Name, limit: Option<&str>) -> Result<(), String> {
    let Some(limit) = limit else {
        return declared_clear(name, "disk");
    };
    // Three states, and only two of them are a size: `none` says this box may use the whole disk,
    // which is different from having no opinion (that is `None`, and inherits the default).
    let limit = match super::limits::says_no_limit(limit) {
        true => "",
        false => limit.trim(),
    };
    // Nor is 0 a size: it would be an allowance every box is over.
    if !limit.is_empty() && parse_mib(limit).is_none_or(|mib| mib == 0) {
        return Err(format!(
            "{limit:?} is not a size — try 10g, 512m, or `none` for unlimited"
        ));
    }
    declared_write(name, "disk", limit.as_bytes())
}

/// Each box's own disk share of 0 made `none` (SKEIN-2131), at the server's start: a box's settings
/// took one and showed it as "unlimited", so that is what whoever typed it was told. The lines to
/// log; none once no share is 0.
pub fn zero_disk_shares_are_none() -> Vec<String> {
    let names = crate::state::declared::boxes(&skein_home());
    let zero = |name: &Name| {
        declared_read(name, "disk").is_some_and(|v| parse_mib(&v).is_some_and(|mib| mib == 0))
    };
    names
        .iter()
        .filter_map(|name| Name::new(name))
        .filter(zero)
        .map(|name| match set_box_disk_limit(&name, Some("none")) {
            Ok(()) => format!("{name}'s disk share was 0 and is now none, for unlimited"),
            Err(e) => format!("{name}'s disk share of 0 could not be made none: {e}"),
        })
        .collect()
}

/// Who a box commits as: its own choice, else its repository's GitHub identity's committer, else
/// this host's git config.
///
/// Three sources because each answers a different question. A box set at creation is working on
/// someone else's behalf — a shared machine, a different identity per client. A repository's
/// identity is the account its boxes act as on GitHub, and its commits are that account's too
/// (SKEIN-1601, `crate::gitgate::identity_committer`). And falling back to this host's git config
/// means an untouched skein commits as you without anyone configuring anything. (A fleet-wide
/// default between the last two went with the old page, SKEIN-1735: each identity carries its own.)
///
/// "This host's git config" means its **global** one, and the scope is load-bearing rather than
/// incidental — see `from_host` below (SKEIN-541).
pub fn box_identity(name: &Name) -> (String, String) {
    box_identity_with(name, &[])
}

/// `box_identity`, with `git_env` added to the environment of the `git` it asks. Production passes
/// nothing. A test passes the repository and the configs it owns here, on the one `git` it means,
/// rather than with `set_var`: a process-wide `GIT_DIR` is read by every `git` any other test runs
/// meanwhile, and `env_lock` only holds off the tests that take it (SKEIN-1857).
pub(crate) fn box_identity_with(
    name: &Name,
    git_env: &[(&str, &std::path::Path)],
) -> (String, String) {
    // The host's own git identity. This used to ask an adopted repo's checkout first, for the
    // per-repo identity somebody may have set in its `.git/config` — there is no checkout to ask
    // now, and a URL repo never had one worth asking.
    //
    // **Scoped, and never unscoped** (SKEIN-541). `git config --get` with no scope also reads the
    // *repository* config of whatever directory this process happens to be standing in, and
    // repository config outranks global — so a `skein-server` started inside any checkout adopted
    // that repo's committer as "the host's", and `identity_script` two functions down already says
    // `--global`, which made the two disagree about the same question. The cwd of a daemon is not
    // an answer to "who is this person".
    //
    // It surfaced as a test rather than as a wrong commit, and that is the mild end of it: setting
    // a per-repo identity right after cloning is ordinary practice — near-universal for anybody who
    // contributes to work and personal repositories from one machine — so a contributor's first
    // `cargo test --all` failed, in a test whose name is about box provisioning.
    //
    // `--system` after `--global` rather than instead of it: an identity in `/etc/gitconfig` is
    // unusual but is still this host saying who it is, and dropping it would take a fleet that
    // commits today and give it `Author identity unknown` at the end of the first turn.
    //
    // **Under test the host has no identity** unless the test names a config: a test runs on
    // somebody's machine, and the identity this would read is that person's name and email. So a
    // test process (a debug build carrying the test marker, as `util::test_disk` is gated) asks
    // with `/dev/null` for both configs, unless its environment or `git_env` names
    // `GIT_CONFIG_GLOBAL` itself. It can only blank a reading, never choose what runs.
    let not_the_runner: &[(&str, &str)] = if cfg!(debug_assertions)
        && crate::util::in_test()
        && std::env::var_os("GIT_CONFIG_GLOBAL").is_none()
    {
        &[
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_SYSTEM", "/dev/null"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ]
    } else {
        &[]
    };
    let from_host = |key: &str| -> String {
        ["--global", "--system"]
            .iter()
            .find_map(|scope| {
                std::process::Command::new("git")
                    .args(["config", scope, "--get", key])
                    .envs(not_the_runner.iter().copied())
                    .envs(git_env.iter().copied())
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .filter(|v| !v.is_empty())
            })
            .unwrap_or_default()
    };
    let pick = |own: Option<String>, identity: String, key: &str| -> String {
        own.filter(|v| !v.trim().is_empty())
            .or(Some(identity).filter(|v| !v.is_empty()))
            .unwrap_or_else(|| from_host(key))
    };
    let own = box_identity_override(name);
    // Who its repository's identity commits as cannot be read just now: only what is the box's own
    // is known, and an empty answer leaves the committer its last start gave it.
    if crate::gitgate::box_identity_unread(name) {
        return own.unwrap_or_default();
    }
    let (identity_name, identity_email) = crate::gitgate::identity_committer(name);
    (
        pick(own.clone().map(|(n, _)| n), identity_name, "user.name"),
        pick(own.map(|(_, e)| e), identity_email, "user.email"),
    )
}

/// A box's own committer, recorded at creation. `name\nemail`, beside its other durable state.
pub fn box_identity_override(name: &Name) -> Option<(String, String)> {
    let raw = declared_read(name, "identity")?;
    let mut lines = raw.lines();
    Some((
        lines.next().unwrap_or_default().trim().to_string(),
        lines.next().unwrap_or_default().trim().to_string(),
    ))
}

/// Record (or clear) that committer. `None` returns the box to the configured default.
pub fn set_box_identity(name: &Name, who: Option<(&str, &str)>) -> Result<(), String> {
    let Some((who_name, email)) = who else {
        return declared_clear(name, "identity");
    };
    let body = format!("{}\n{}\n", who_name.trim(), email.trim());
    declared_write(name, "identity", body.as_bytes())
}

/// Set that identity inside the box, so its first commit is not `Author identity unknown`.
///
/// `--global` (the box's own HOME), not the repo: the checkout is re-cloned by a rebuild, a resize
/// or a migration, and a repo-local setting goes with it every time.
///
/// **Written on every start, over whatever is there** (the owner, 2026-09-27: an edit reaches a box
/// at its next start). It used to write only what was missing — `--get … || git config …` — and a
/// box's HOME survives restarts, so the first start's identity stuck for the life of the box and
/// every later edit in Settings or the box panel was silently ignored while the panel showed it as
/// the one in effect. An identity set by hand inside the box now lasts until the next start; the
/// box panel's "commit as" is where one box keeps its own.
pub(super) fn identity_script(name: &str, email: &str) -> String {
    let mut steps = Vec::new();
    if !name.trim().is_empty() {
        steps.push(format!(
            "git config --global user.name {}",
            sh_quote(name.trim())
        ));
    }
    if !email.trim().is_empty() {
        steps.push(format!(
            "git config --global user.email {}",
            sh_quote(email.trim())
        ));
    }
    steps.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    /// Nothing skein DECIDES about a box lives where that box can write.
    ///
    /// This is the bug, stated as a property. All four of these used to sit in `box_state`, which is
    /// bound read-write into the box because the conversation and the git tokens live there. From
    /// inside any box: `echo 1 > .../privileged`, and at its next start every isolation bind is
    /// skipped and the fleet agent's token is readable — and that token runs scripts as root at
    /// fleet scope, reaching every other box's credentials and conversations. `git-scope` was the
    /// same shape for the account-wide GitHub token, `disk` for its own allowance on a shared disk,
    /// `identity` for who it commits as.
    ///
    /// Written as "not under the mounted root" rather than "under this exact path", because the
    /// property is what matters: a future flag put back beside the conversation fails this, and so
    /// does mounting the declared directory into the sandbox.
    #[test]
    fn what_skein_decides_about_a_box_is_not_where_the_box_can_write_it() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);

        let declared = box_declared(&crate::util::Name::new("web-main").unwrap());
        assert!(
            !declared.starts_with(crate::state::boxes::root(&crate::config::skein_home())),
            "declared state is back inside the directory boxes write: {}",
            declared.display()
        );
        // And not merely covered inside a namespace — not in the sandbox at all, so a launcher that
        // skipped a cover could not hand it over either.
        for mount in fleet_mounts().unwrap() {
            assert!(
                !declared.starts_with(&mount),
                "{} is mounted into the sandbox, so {} is reachable from a box",
                mount,
                declared.display()
            );
        }

        // Each of the three round-trips through the new home, and none of them writes the old one.
        set_box_privileged(&crate::util::Name::new("web-main").unwrap(), true).unwrap();
        set_box_disk_limit(&crate::util::Name::new("web-main").unwrap(), Some("4g")).unwrap();
        set_box_identity(
            &crate::util::Name::new("web-main").unwrap(),
            Some(("A Dev", "dev@example.com")),
        )
        .unwrap();
        assert!(box_is_privileged(
            &crate::util::Name::new("web-main").unwrap()
        ));
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(4096)
        );
        assert_eq!(
            box_identity_override(&crate::util::Name::new("web-main").unwrap()),
            Some(("A Dev".into(), "dev@example.com".into()))
        );

        let box_writable =
            crate::state::boxes::of_box(&crate::config::skein_home(), "web-main").to_path_buf();
        for flag in ["privileged", "disk", "identity"] {
            assert!(
                !box_writable.join(flag).exists(),
                "{flag} was written where the box can rewrite it"
            );
        }
    }

    /// **The refusal names the box settings' switch, after the repository** (SKEIN-863): the
    /// repository is the fix and the switch the escape. What makes this fail: the sentence naming
    /// either dropped from `refuse_if_uncovered`, or the two put the other way round.
    #[test]
    fn the_refusal_names_the_repository_and_then_the_settings_switch() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home);
        let refusal = refuse_if_uncovered(&crate::util::Name::new("adrift-main").unwrap())
            .expect_err("a box that matches no repository was not refused");
        let (repo, flag, switch) = (
            refusal.find("Add a repo").unwrap(),
            refusal.find("--uncovered").unwrap(),
            refusal.find("\"Start uncovered\"").unwrap(),
        );
        assert!(
            repo < flag && repo < switch,
            "the escape is offered before the repository: {refusal}"
        );

        allow_uncovered(&crate::util::Name::new("adrift-main").unwrap(), true).unwrap();
        assert_eq!(
            refuse_if_uncovered(&crate::util::Name::new("adrift-main").unwrap()),
            Ok(())
        );
    }

    /// A value left at the old path is ignored, not migrated.
    ///
    /// Migrating would carry the vulnerability across: any box could have written any of these at
    /// any point before the split, so a value found there proves nothing about who chose it. The
    /// cost of ignoring is that someone re-ticks a setting once.
    #[test]
    fn a_setting_left_where_a_box_could_have_written_it_is_not_believed() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);

        let stale = crate::state::boxes::of_box(&crate::config::skein_home(), "web-main");
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::write(stale.join("privileged"), "1").unwrap();

        assert!(
            !box_is_privileged(&crate::util::Name::new("web-main").unwrap()),
            "a box that promoted itself before the split stays promoted"
        );
    }

    /// A half-failed restart leaves a session tmux answers for and no crossing can enter: launched,
    /// stamp never rewritten. Seen live (lattice-feat-design-codex-claude, 2026-08-24): the sweep's
    /// socket fallback called it alive, `ensure_box_session` believed it, and every attach refused
    /// at the guard — forever, because nothing on any path re-stamped. Alive is not the question;
    /// addressable is.
    #[test]
    fn a_live_session_the_record_cannot_address_is_ended_and_relaunched_not_believed() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);
        // Pinned because this reaches a `Place`, and because the liveness sweep now READS this
        // root rather than asking a sandbox about it. Unpinned it is `/boxes` — the machine's live
        // fleet (SKEIN-530).
        let root = home.join("fleet");
        std::env::set_var("SKEIN_FLEET_ROOT", &root);
        // Docker is not what this asserts, and the stop/destroy script names it (SKEIN-1408).
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        pins.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        std::fs::write(
            crate::state::home::config(&home),
            serde_json::json!({ "fleet_sandbox": "skein-fleet" }).to_string(),
        )
        .unwrap();

        // Each box gets a directory and a socket something is listening on, because that is what
        // the sweep asks: a record stamped by another boot (or by none) is undecidable from its
        // anchor, and the fallback is whether the box's socket accepts. **All three read as alive**,
        // which is the setup — an orphan is precisely a session that answers.
        let mut listening = Vec::new();
        let place = |name: &str, pid: u32, generation: &str, ns_start: u64| {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let sock = dir.join("session.sock");
            let held = std::os::unix::net::UnixListener::bind(&sock).expect("a listener");
            crate::place::record_place(
                name,
                &PlaceRecord {
                    sandbox: "skein-fleet".into(),
                    ns_pid: pid,
                    home: format!("/fleet/{name}/home"),
                    tree: format!("/fleet/{name}/tree"),
                    sock: sock.to_string_lossy().into_owned(),
                    generation: generation.into(),
                    ns_start,
                    ..Default::default()
                },
            )
            .unwrap();
            // None of these three belongs to a repository — there is no `repos.json` in this
            // fixture at all — so every one of them is uncovered, and `ensure_box_session` refuses
            // an uncovered box unless it has been allowed (SKEIN-846). Said here because it is a
            // property of the fixture: what this test is about is the anchor stamp, not the cover.
            crate::fleet::allow_uncovered(&Name::new(name).unwrap(), true).unwrap();
            held
        };
        // The wedge: stamped by the previous boot, while every probe below answers from "boot-b".
        listening.push(place("wedged-box", 4242, "boot-a", 900));
        // A healthy neighbour: stamped by the current boot, and its pid still is that process.
        listening.push(place("sound-box", 4243, "boot-b", 900));
        // A record from before stamps existed: alive and unprovable, which must be left alone.
        listening.push(place("elder-box", 4244, "", 0));

        let log = home.join("argv.log");
        let stopped = home.join("stopped");
        // **The seam, not a fake `sbx` on `$PATH`.** The fake was this test's whole oracle — every
        // script skein sent crossed a process boundary it owned. There is no hop to own now
        // (SKEIN-576), so it would be bypassed and each of these scripts would run for real, on
        // this machine (SKEIN-592). The dispatch is the same, in Rust: the wedged anchor reads as
        // the previous boot, the relaunch reports a fresh anchor, and the fresh anchor stamps as
        // the current boot.
        // Who the launch record says stopped the box, once the stop has run and before the relaunch.
        let stopped_by = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (log_at, stop_at, by) = (log.clone(), stopped.clone(), stopped_by.clone());
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            use std::io::Write;
            let all = argv.join(" ");
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_at)
                .unwrap();
            writeln!(f, "{all}").unwrap();
            let answer = if all.contains("tree=0; sess=0") {
                // Before the stop: a tree and a session. After it: a tree and no session, which is
                // what sends the relaunch.
                if stop_at.exists() {
                    *by.lock().unwrap() = crate::signals::Reports::read("wedged-box").stopped_by();
                }
                format!(
                    "if [ -f {s} ]; then echo 10; else echo 11; fi",
                    s = stop_at.display()
                )
            } else if all.contains("cgroup.kill") {
                format!(": > {s}", s = stop_at.display())
            } else if all.contains("box-session") {
                // As the launcher does once it has found nothing running (`boxstart::run`).
                crate::fleet::forget_turn_state("wedged-box");
                "echo 'SKEIN_ANCHOR 5001'".to_string()
            } else if all.contains("/proc/4242/stat") || all.contains("/proc/4243/stat") {
                "echo 'boot-b 900'".to_string()
            } else if all.contains("/proc/5001/stat") {
                // The relaunch's anchor is the box's word, so the stamp asks first whether that
                // process is in the box (SKEIN-1492): the verdict, then the stamp itself.
                "echo 'SKEIN_BELONGS own 901'; echo 'boot-b 901'".to_string()
            } else {
                return crate::place::seam::nothing(
                    argv,
                    &[
                        crate::testutil::crossings::INSTALL,
                        crate::testutil::crossings::START,
                    ],
                );
            };
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("cat >/dev/null; {answer}"),
            ])
        }));

        std::fs::create_dir_all(crate::reports::box_reports_dir("wedged-box")).unwrap();
        ensure_box_session(&crate::util::Name::new("wedged-box").unwrap())
            .expect("the wedge heals rather than erroring");
        // And the box's row could say why it went while it was down (SKEIN-2008), and not after.
        assert_eq!(
            *stopped_by.lock().unwrap(),
            Some(crate::reports::StopReason::Orphan),
            "the orphan's stop did not say who stopped it"
        );
        assert_eq!(
            crate::signals::Reports::read("wedged-box").stopped_by(),
            None
        );
        let argv = std::fs::read_to_string(&log).unwrap_or_default();
        // `cgroup.kill` and not `kill-server`: the stop no longer runs a tmux client on a socket
        // under the box's own root (ISO-6), so the cgroup write IS the stop.
        let ended = argv
            .find("cgroup.kill")
            .expect("the unaddressable session was believed instead of ended");
        let relaunched = argv
            .find("SKEIN_FLEET_LIMITS")
            .expect("the session was ended but never relaunched");
        assert!(
            ended < relaunched,
            "the relaunch ran before the orphan was ended:\n{argv}"
        );
        let after = shared_record("wedged-box").expect("the record survives the heal");
        assert_eq!(
            (after.generation.as_str(), after.ns_pid, after.ns_start),
            ("boot-b", 5001, 901),
            "the record was not re-stamped, so the next crossing would refuse again"
        );

        // The healthy neighbour is believed: no session ended, nothing relaunched.
        std::fs::write(&log, "").unwrap();
        ensure_box_session(&crate::util::Name::new("sound-box").unwrap())
            .expect("a sound box is a no-op");
        let argv = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            !argv.contains("cgroup.kill") && !argv.contains("SKEIN_FLEET_LIMITS"),
            "a sound box was restarted for being checked:\n{argv}"
        );

        // Unprovable is not orphaned: ending a session on "cannot tell" could end a working box.
        std::fs::write(&log, "").unwrap();
        ensure_box_session(&crate::util::Name::new("elder-box").unwrap())
            .expect("an unprovable record is left to the guard");
        let argv = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            !argv.contains("cgroup.kill") && !argv.contains("SKEIN_FLEET_LIMITS"),
            "a box that predates anchor stamps was killed on a guess:\n{argv}"
        );

        drop(listening);
        std::env::remove_var("SKEIN_HOME");
        std::env::remove_var("SKEIN_FLEET_ROOT");
    }

    /// **A box another caller has just relaunched is not ended as an orphan** (SKEIN-2008).
    ///
    /// The race, as two of the cockpit's terminals onto one stopped box run it: this caller read
    /// the record while it still named the old, dead anchor; the other launched the box and
    /// recorded its new anchor; then this caller's probe found the session answering. Judged by
    /// the record it read first, the box was an orphan, and it was stopped seconds after it
    /// started. Here the other caller is the seam, which records the new anchor at the moment the
    /// session is first seen answering, as the other caller's launch would have.
    ///
    /// What would make it fail: judging the session by the record read at the top of
    /// `ensure_box_session_telling` rather than the record as it is when the session is judged
    /// (the stop's `cgroup.kill` then crosses, and the box is relaunched).
    #[test]
    fn a_box_relaunched_by_another_caller_meanwhile_is_not_ended_as_an_orphan() {
        let _g = env_lock();
        let home = tempdir();
        let root = home.join("fleet");
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", &home).set("SKEIN_FLEET_ROOT", &root);
        pins.set("SKEIN_TEST_DOCKER", "/dev/null/docker");
        pins.set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        std::fs::write(
            crate::state::home::config(&home),
            serde_json::json!({ "fleet_sandbox": "skein-fleet" }).to_string(),
        )
        .unwrap();
        let dir = root.join("raced-box");
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("session.sock").to_string_lossy().into_owned();
        let at = |ns_pid: u32, ns_start: u64| PlaceRecord {
            sandbox: "skein-fleet".into(),
            ns_pid,
            home: "/fleet/raced-box/home".into(),
            tree: "/fleet/raced-box/tree".into(),
            sock: sock.clone(),
            generation: "boot-b".into(),
            ns_start,
            ..Default::default()
        };
        // The box as it was when it stopped: its anchor is gone. Nothing listens on its socket, so
        // the sweep reads it as stopped and the progress probe below is asked.
        crate::place::record_place("raced-box", &at(4250, 900)).unwrap();
        crate::fleet::allow_uncovered(&Name::new("raced-box").unwrap(), true).unwrap();

        let log = home.join("argv.log");
        let (log_at, fresh) = (log.clone(), at(5002, 902));
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            use std::io::Write;
            let all = argv.join(" ");
            writeln!(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log_at)
                    .unwrap(),
                "{all}"
            )
            .unwrap();
            let answer = if all.contains("tree=0; sess=0") {
                // The other caller's box is up, and it has recorded its anchor.
                crate::place::record_place("raced-box", &fresh).unwrap();
                "echo 11"
            } else if all.contains("/proc/5002/stat") {
                "echo 'boot-b 902'"
            } else {
                // The old anchor answers nothing: it is gone.
                return crate::place::seam::nothing(argv, &[&["/proc/4250/stat"]]);
            };
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("cat >/dev/null; {answer}"),
            ])
        }));

        ensure_box_session(&Name::new("raced-box").unwrap()).expect("a box that is up is left up");
        let argv = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            argv.contains("tree=0; sess=0"),
            "the progress probe was never asked, so this is not the race it claims:\n{argv}"
        );
        assert!(
            !argv.contains("cgroup.kill") && !argv.contains("SKEIN_FLEET_LIMITS"),
            "a box another caller had just started was ended as an orphan:\n{argv}"
        );
    }

    /// A box has a private HOME and a freshly cloned tree, so it starts with no committer at all —
    /// and finds out at `git commit`, which is after the work, not before it.
    ///
    /// **The identity this reads is the fixture's, whatever the person running it has configured**
    /// (SKEIN-541). It used to be neither: `GIT_CONFIG_GLOBAL` was pinned here and looked like
    /// ownership, while `box_identity` asked `git config --get` with no scope — which reads the
    /// *repository* config of whatever directory the test process is standing in, and repository
    /// config outranks global. So the pin was decoration, this test asserted "nothing configured at
    /// repo level", and a contributor who ran `git config user.email …` in their clone — the first
    /// thing many people do — got a red suite pointing at box provisioning.
    ///
    /// `GIT_DIR` is how the repository scope is arranged here rather than by changing the process's
    /// directory: cwd is process-global and `env_lock` does not cover it, and the local config of
    /// this very checkout is shared between every worktree on the machine, so writing one would
    /// reach three other lanes. Pointing `GIT_DIR` at the fixture's own repo is the same question
    /// asked hermetically. It and the two config paths go on the `git` that `box_identity_with`
    /// runs, never into the process's environment: set there, they were read by every other test's
    /// `git` for as long as this one held them, and a test that took no `env_lock` ran against this
    /// fixture's repository instead of its own (SKEIN-1857).
    ///
    /// **What would make this fail**: dropping the scope from `from_host`. Proved — putting
    /// `["config", "--get", key]` back made the first assertion read `Repo Level`.
    #[test]
    fn a_box_is_told_who_it_commits_as_before_it_needs_to_know() {
        let _g = env_lock();
        let home = tempdir();
        // Deliberately NOT setting SKEIN_FLEET_ROOT: nothing here reads it, and a test that sets a
        // global other tests read is a test that breaks them from another thread.
        std::env::set_var("SKEIN_HOME", &home);
        let work = home.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&work)
                .env_remove("GIT_DIR")
                .output()
                .expect("git");
        };
        // The host's own identity, in a config this test owns. `box_identity` asks
        // `git config --global`, which used to be aimed at an adopted repo's checkout with `-C` —
        // so the fixture writes a global one rather than a repo-local one.
        let gitconfig = crate::state::home::gitconfig(&home);
        std::fs::write(
            &gitconfig,
            "[user]\n\tname = Host Default\n\temail = host@example.com\n",
        )
        .unwrap();
        git(&["init", "-q"]);
        // **And a repository-level identity that must lose**, which is the half that was missing.
        // Written into the fixture's own repo and pointed at with `GIT_DIR`, so the answer cannot
        // depend on which directory the suite happens to run in — the condition that made this test
        // fail on a contributor's machine and pass on everybody else's.
        std::fs::write(
            work.join(".git").join("config"),
            "[core]\n\trepositoryformatversion = 0\n\
             [user]\n\tname = Repo Level\n\temail = repo@example.invalid\n",
        )
        .unwrap();
        let repo_git_dir = work.join(".git");
        let mut git_env: Vec<(&str, &std::path::Path)> = vec![
            ("GIT_DIR", &repo_git_dir),
            ("GIT_CONFIG_GLOBAL", &gitconfig),
        ];
        let _repo = Repo {
            id: "web".into(),
            source: work.to_string_lossy().into_owned(),
            store: home.join("store").to_string_lossy().into_owned(),
            plane_project: String::new(),
            sync_connection: String::new(),
            ..Default::default()
        };

        save_config(&Config::default()).unwrap();
        assert_eq!(
            box_identity_with(&crate::util::Name::new("web-main").unwrap(), &git_env),
            ("Host Default".into(), "host@example.com".into()),
            "with nothing configured, this host's global git config already knows — asking the \
             user would be a question skein can answer itself. `Repo Level` here means the answer \
             came from a repository's config, which for a daemon is whichever directory it was \
             started in (SKEIN-541)"
        );

        set_box_identity(
            &crate::util::Name::new("web-main").unwrap(),
            Some(("Client A", "a@client.example")),
        )
        .unwrap();
        assert_eq!(
            box_identity_with(&crate::util::Name::new("web-main").unwrap(), &git_env),
            ("Client A".into(), "a@client.example".into()),
            "a box created on someone else's behalf commits as them"
        );
        assert_eq!(
            box_identity_with(&crate::util::Name::new("web-other").unwrap(), &git_env).0,
            "Host Default",
            "and only that box — its siblings keep the default"
        );

        set_box_identity(&crate::util::Name::new("web-main").unwrap(), None).unwrap();
        assert_eq!(
            box_identity_with(&crate::util::Name::new("web-main").unwrap(), &git_env).0,
            "Host Default"
        );

        // --global, because the checkout is re-cloned by every rebuild, resize and migration; and
        // over whatever the box already has, because its HOME survives restarts and an edit must
        // reach it at the next one (the owner, 2026-09-27). Fails if the `--get … ||` guard comes
        // back: the first start's identity would then stick for the life of the box.
        let script = identity_script("Fleet", "fleet@example.com");
        assert!(script.contains("git config --global user.name 'Fleet'"));
        assert!(
            !script.contains("--get"),
            "an identity already in the box must not outlast an edit: {script}"
        );
        assert!(
            identity_script("", "").is_empty(),
            "nothing configured and nothing on the host ⇒ nothing to run"
        );

        // **`/etc/gitconfig` is still this host saying who it is.** The scope fix could have been
        // `--global` alone, which is what `identity_script` writes; it is `--global` then
        // `--system` because a machine whose only identity is the system one commits today, and
        // would have got `Author identity unknown` at the end of its first turn instead. An arm
        // with no test is an arm somebody deletes as dead.
        //
        // Fails on: dropping `"--system"` from the scopes, which leaves this reading empty.
        let systemwide = home.join("systemconfig");
        std::fs::write(&systemwide, "[user]\n\tname = System Wide\n").unwrap();
        std::fs::write(&gitconfig, "").unwrap();
        git_env.push(("GIT_CONFIG_SYSTEM", &systemwide));
        save_config(&Config::default()).unwrap();
        assert_eq!(
            box_identity_with(&crate::util::Name::new("web-main").unwrap(), &git_env).0,
            "System Wide",
            "a host whose identity lives in /etc/gitconfig has one, and a box that came up without \
             it finds out at `git commit`"
        );
        std::env::remove_var("SKEIN_HOME");
    }

    /// **An identity edit reaches a box at its next start, over the one its HOME already holds**
    /// (the owner, 2026-09-27). Run against a real `git` and a HOME that already has the first
    /// start's identity in it, because the property is what `git` ends up saying, not the script's
    /// text.
    ///
    /// What would make it fail: the `--get … ||` guard coming back, which is why an edit in Settings
    /// or the box panel never reached a box that had started once — its HOME survives restarts.
    #[test]
    fn an_identity_edit_replaces_the_one_a_box_already_has() {
        let home = tempdir();
        std::fs::write(
            home.join(".gitconfig"),
            "[user]\n\tname = First Start\n\temail = first@example.com\n",
        )
        .unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", &home)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env_remove("GIT_CONFIG_GLOBAL")
                .env_remove("GIT_DIR")
                .output()
                .unwrap()
        };
        let next_start = std::process::Command::new("sh")
            .arg("-c")
            .arg(identity_script("Edited Name", "edited@example.com"))
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_DIR")
            .status()
            .unwrap();
        assert!(next_start.success());
        let said = |key: &str| {
            String::from_utf8_lossy(&git(&["config", "--global", "--get", key]).stdout)
                .trim()
                .to_string()
        };
        assert_eq!(
            (said("user.name"), said("user.email")),
            ("Edited Name".to_string(), "edited@example.com".to_string()),
            "the box kept the identity its first start wrote, so the edit never reached it"
        );
    }

    /// **A disk share of a box's own that cannot be read is not no limit** (SKEIN-2129): the fleet's
    /// share stands in, and it is said where the box starts, on the disk's row and in its settings.
    ///
    /// What would make it fail: the text parsed with nothing in its place, a file that does not read
    /// taken for no file, or either told to nobody.
    #[test]
    fn a_disk_share_of_a_boxs_own_that_cannot_be_read_is_the_fleets_and_is_said() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/nonexistent/cgroup");
        save_config(&Config::default()).unwrap();
        let name = Name::new("web-main").unwrap();
        let start_says = || {
            let mut said = Vec::new();
            crate::fleet::BoxSpec::for_box(&name, &mut |line| said.push(line.to_string())).unwrap();
            said.retain(|line| line.contains("own disk share"));
            said
        };
        for (size, limit) in [("40g", Some(40 * 1024)), ("none", None)] {
            set_box_disk_limit(&name, Some(size)).unwrap();
            assert_eq!(box_disk_limit(&name), limit);
            assert_eq!(box_disk_problem(&name), None, "{size}");
            assert_eq!(start_says(), Vec::<String>::new());
        }
        for (stored, why) in [
            (&b"plenty"[..], "is \"plenty\", which is not a size"),
            (&b"\xff\xfe"[..], "cannot be read"),
            (&b"0"[..], "is \"0\", which is not a size"),
        ] {
            std::fs::write(box_declared(&name).join("disk"), stored).unwrap();
            assert_eq!(box_disk_limit(&name), Some(10 * 1024), "{why}");
            let said = box_disk_problem(&name).unwrap_or_default();
            assert!(
                said.contains(why) && said.starts_with("web-main's"),
                "{said}"
            );
            assert_eq!(start_says(), [said]);
        }
        set_box_disk_limit(&name, None).unwrap();
        assert_eq!(box_disk_problem(&name), None);
    }

    /// **A disk share of 0 is refused, and one stored before is `none`** (SKEIN-2131), which is what
    /// the box's settings called it, while every box with a file in it read as over it.
    ///
    /// What would make it fail: 0 stored as a size, one left for the fleet's share to stand in for, or
    /// another box's share changed with it.
    #[test]
    fn a_disk_share_of_0_is_refused_and_one_stored_before_is_none() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        save_config(&Config::default()).unwrap();
        let web = Name::new("web-main").unwrap();
        let api = Name::new("api-main").unwrap();
        set_box_disk_limit(&api, Some("4g")).unwrap();
        for typed in ["0", "0g", " 0m ", "512k"] {
            let why = set_box_disk_limit(&web, Some(typed)).unwrap_err();
            assert!(why.contains("`none` for unlimited"), "{typed}: {why}");
            assert_eq!(declared_read(&web, "disk"), None, "{typed}");

            declared_write(&web, "disk", typed.as_bytes()).unwrap();
            let said = zero_disk_shares_are_none();
            assert_eq!(said.len(), 1, "{typed}: {said:?}");
            assert_eq!(box_disk_limit(&web), None, "{typed}");
            assert_eq!(box_disk_problem(&web), None, "{typed}");
            assert_eq!(zero_disk_shares_are_none(), Vec::<String>::new());
            set_box_disk_limit(&web, None).unwrap();
        }
        assert_eq!(box_disk_limit(&api), Some(4 * 1024));
    }

    /// Memory has a kernel ceiling per box; disk has one filesystem and no ceiling at all. So the
    /// allowance is a number skein measures against — which is exactly what lets it change under a
    /// running box, and why it must never be described as a quota.
    #[test]
    fn a_boxs_disk_allowance_is_its_own_and_changes_without_a_restart() {
        let _g = env_lock();
        let home = tempdir();
        std::env::set_var("SKEIN_HOME", &home);

        save_config(&Config::default()).unwrap();
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(10 * 1024),
            "10g by default — a fleet where every box may take the whole disk has no default at all"
        );

        set_box_disk_limit(&crate::util::Name::new("web-main").unwrap(), Some("40g")).unwrap();
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(40 * 1024)
        );
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-other").unwrap()),
            Some(10 * 1024),
            "one box's allowance is not a decision about the rest"
        );

        // `none` is a decision — this box may use the whole disk — and distinct from having no
        // opinion, which is what a cleared field means and inherits the default again.
        set_box_disk_limit(&crate::util::Name::new("web-main").unwrap(), Some("none")).unwrap();
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            None
        );
        set_box_disk_limit(
            &crate::util::Name::new("web-main").unwrap(),
            Some("unlimited"),
        )
        .unwrap();
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            None
        );
        set_box_disk_limit(&crate::util::Name::new("web-main").unwrap(), None).unwrap();
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(10 * 1024)
        );

        // A size that parses to nothing would read as "limited" and behave as "unlimited".
        assert!(
            set_box_disk_limit(&crate::util::Name::new("web-main").unwrap(), Some("plenty"))
                .is_err()
        );
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            Some(10 * 1024)
        );

        save_config(&Config {
            box_disk_max: String::new(),
            ..Config::default()
        })
        .unwrap();
        assert_eq!(
            box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
            None,
            "blank default ⇒ unlimited"
        );

        // A default that is not a size is not unlimited: skein's own stands in, and is said.
        for (typed, limit) in [
            ("10gb", Some(10 * 1024)),
            ("none", None),
            ("5g", Some(5120)),
        ] {
            save_config(&Config {
                box_disk_max: typed.into(),
                ..Config::default()
            })
            .unwrap();
            assert_eq!(
                box_disk_limit(&crate::util::Name::new("web-main").unwrap()),
                limit,
                "a fleet-wide share of {typed:?}"
            );
            let said = crate::fleet::default_box_disk_problem();
            assert_eq!(said.is_some(), typed == "10gb", "{typed:?}: {said:?}");
        }
        std::env::remove_var("SKEIN_HOME");
    }

    /// **A box is not started, nor called uncovered, while the repo list cannot be read**
    /// (SKEIN-2174), even one allowed to start uncovered.
    ///
    /// What would make it fail: the list read as no repos, so every box matches none.
    #[test]
    fn a_box_is_not_called_uncovered_over_a_list_that_cannot_be_read() {
        let _g = env_lock();
        let home = tempdir();
        let mut pins = env_pins();
        pins.set("SKEIN_HOME", &home);
        let name = crate::util::Name::new("web-main").unwrap();
        allow_uncovered(&name, true).unwrap();
        std::fs::write(crate::state::home::repos(&home), "[ {").unwrap();
        let why = refuse_if_uncovered(&name).expect_err("it was let through");
        assert!(why.contains("cannot read your repo list"), "{why}");
        assert!(!why.contains("UNCOVERED"), "{why}");
        assert!(crate::fleet::create_line("skein-fleet").is_err());
    }
}
