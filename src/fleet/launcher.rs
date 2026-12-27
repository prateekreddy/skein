//! The launcher installed into the sandbox: its revision stamp, the cover text, and reading
//! what it reported back about a start.

use super::*;

/// Whether a box is running under the cover this build of skein installs.
///
/// One file read, the same record the board already opens for every row, and no subprocess — which
/// is the constraint that shaped this. The obvious implementation asks the box, and the board's
/// cost is measured (`tests/board_cost.rs`); a per-row exec to answer a question whose answer
/// changes only when somebody upgrades skein would be the most expensive cheap thing on the tick.
///
/// [`crate::place::PlaceRecord::launcher`] says why an empty revision reads as *older* rather than
/// as *unknown*.
///
/// Here rather than beside the record it reads, and the module graph is the reason: `place` does
/// not depend on `fleet` — SKEIN-22 removed the one edge it had — and this comparison needs the
/// launcher, which is `fleet`'s. A method on `PlaceRecord` would put that edge back to save an
/// import, and `module-check` said so within a minute of it being written.
pub fn cover_is_current(name: &str, record: &crate::place::PlaceRecord) -> bool {
    why_cover_is_stale(name, record).is_empty()
}

/// **What a restart would change for this box**, as the reasons for one: empty when it is current,
/// which is all [`cover_is_current`] asks.
///
/// **One comparison** (SKEIN-1518): the spec the box was started with, which its placement record
/// keeps (`PlaceRecord::born`), against the one skein would start it with now ([`BoxSpec::now`]),
/// field by field in [`respecified`], and what skein's code makes of that spec then and now in
/// [`remade`]. Beside it are the three things a start does that are not the spec's: the launcher
/// and the shims it runs ([`launcher_revision`]), the kit that provisions the box
/// ([`kit_revision`]), and the route to GitHub it took, which the start left in the box's host
/// state (`ghbroker::awaits_restart`). And one that is the agent's session's and not the box's: the
/// plugin's processes it runs ([`runs_older_tools`]), which restarting the agent alone brings up to
/// date, so a caller that acts on the box as a whole leaves `plugin` out ([`only_a_whole_start`]).
///
/// A list and not a yes or no, because a person is told which it is before a whole box is
/// restarted (SKEIN-1326). Each entry is a key of [`RESTART_REASONS`].
pub fn why_cover_is_stale(name: &str, record: &crate::place::PlaceRecord) -> Vec<&'static str> {
    // Minted here because a record's name is read off disk; one `valid_name` refuses is no box
    // skein would start, so there is no spec to compare (SKEIN-1841).
    let checked = Name::new(name);
    let mut stale = Vec::new();
    // [`crate::place::PlaceRecord::launcher`] says why an empty revision is stale, not unknown.
    let mut updated = record.launcher.is_empty() || record.launcher != launcher_revision();
    let mut spec = Vec::new();
    match (&record.born, &checked) {
        (Some(born), _) => {
            updated |= remade(name, born, &|n| std::env::var_os(n).is_some());
            // One skein cannot make now, the repo list being unreadable, says nothing of the box.
            if let Some(Ok(now)) = checked.as_ref().map(BoxSpec::now) {
                spec = respecified(&born.spec, &now);
            }
        }
        (None, checked) => {
            updated |= remade_unrecorded(name, record);
            spec = respecified_unrecorded(checked.as_ref(), record);
        }
    }
    if updated {
        stale.push("launcher");
    }
    stale.extend(spec);
    // The kit that provisioned it (SKEIN-1327): run once at start and by nothing after, so a
    // release that changes only the kit leaves every running box on the old one. `None` is a box
    // no kit ran for, or a record from before the field.
    if record
        .kit
        .as_deref()
        .is_some_and(|born| born != kit_revision())
    {
        stale.push("kit");
    }
    // The GitHub broker switch turned since the launcher chose the box's route (SKEIN-2024): the
    // route is the namespace's, so only a whole start applies it, and until then the box is placed
    // its tokens, not placeholders (`ghbroker::places_placeholders`).
    if crate::ghbroker::awaits_restart(&crate::config::skein_home(), name) {
        stale.push("gh-broker");
    }
    if runs_older_tools(name) {
        stale.push(TOOLS);
    }
    stale
}

/// [`why_cover_is_stale`]'s reason that a restart of the agent alone settles.
const TOOLS: &str = "plugin";

/// The reasons that only a start of the whole box settles.
pub fn only_a_whole_start(stale: Vec<&'static str>) -> Vec<&'static str> {
    stale.into_iter().filter(|why| *why != TOOLS).collect()
}

/// Whether the Claude session `name` runs now was started with another build's tools or monitor
/// (`probes::session_parts_revision`), which it keeps until it ends (SKEIN-2165). By what that
/// session's start said in the box's launch record; one that did not say is not known to.
///
/// The box can write that record, and decides by it only what its own row says and offers.
fn runs_older_tools(name: &str) -> bool {
    let dir = crate::reports::box_reports_dir(name);
    let read = crate::boxfile::read_in(&dir, crate::reports::LAUNCH, crate::boxfile::SIGNAL_CAP);
    let Some(said) = read
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    else {
        return false;
    };
    said["event"] == "started"
        && said["agent"] == "claude"
        && (said["parts"].as_str()).is_some_and(|p| p != crate::probes::session_parts_revision())
        // The narrow plugin has neither.
        && crate::runtime::box_plugin_on()
}

/// Every reason [`why_cover_is_stale`] gives, and how it is said to a person: what the box started
/// before. The page has the same words for the same keys (`BOX_RESTART_REASONS`,
/// cockpit/src/boxview.mjs), which `every_reason_reads_the_same_on_the_page` holds.
pub const RESTART_REASONS: &[(&str, &str)] = &[
    ("launcher", "the last update"),
    (
        "home",
        "a security fix that keeps skein's own files out of reach",
    ),
    ("moved", "skein's own folder was moved"),
    ("workshop", "its skein developer box setting was changed"),
    ("exposure", "its repository was added or removed"),
    ("mounts", "a new folder was shared with the fleet"),
    ("store", "where its repository is kept was changed"),
    ("scope", "its GitHub access was changed"),
    ("telemetry", "the telemetry setting was changed"),
    ("agent-cli", "a new agent CLI version was rolled out"),
    ("rust-toolchain", "a new Rust toolchain was rolled out"),
    ("cgroup", "the way a box's memory is limited was changed"),
    ("broker-address", "skein's GitHub broker moved"),
    ("kit", "the box's setup scripts were updated"),
    (
        "gh-broker",
        "its \"GitHub through the broker\" setting was changed",
    ),
    (TOOLS, "skein's tools for its agent were updated"),
];

/// What a box stale for `keys` started before, as a person reads it: each reason once, "the last
/// update" for a key with no words and for none, as the page has it.
pub fn restart_reasons_said(keys: &[String]) -> String {
    let words = |key: &str| {
        RESTART_REASONS
            .iter()
            .find(|(k, _)| *k == key)
            .map_or("the last update", |(_, said)| said)
    };
    let mut said: Vec<&str> = Vec::new();
    for w in keys.iter().map(|k| words(k)) {
        if !said.contains(&w) {
            said.push(w);
        }
    }
    match said.is_empty() {
        true => words("launcher").to_string(),
        false => said.join(" and before "),
    }
}

/// Would skein's code now make something else of the spec this box was started with: its walls, the
/// environment skein sets in it, or the names it inherits? The inputs are the box's own, so what is
/// asked is whether the code moved, which is the last update's doing.
///
/// `set` says whether a name is in this process's environment, which is the one a start inherits
/// from: a name newly on the list that nothing here holds would reach no box. A name taken off the
/// list may be one the box holds, so that is always a change.
fn remade(name: &str, born: &crate::place::BornAs, set: &dyn Fn(&str) -> bool) -> bool {
    let spec = &born.spec;
    let inherits = inherits(spec.visiting, spec.brokered);
    render_walls(&spec.walls(name)) != born.walls
        || spec.environment(name) != born.environment
        || spec
            .inherits
            .iter()
            .any(|n| !inherits.contains(&n.as_str()))
        || inherits
            .iter()
            .any(|n| !spec.inherits.iter().any(|b| b == n) && set(n))
}

/// Which of skein's decisions about this box are not what they were when it started, one key for
/// each thing a person did or would recognise.
///
/// `now` is taken apart field by field so that a field added to [`BoxSpec`] does not compile until
/// somebody says here which reason it is, or why a change to it is none.
fn respecified(born: &BoxSpec, now: &BoxSpec) -> Vec<&'static str> {
    let BoxSpec {
        telemetry,
        repo,
        versions,
        fleet_root,
        root,
        state,
        boxes_cgroup,
        gh_broker,
        // The cover, by [`BoxSpec::exposure`] and [`mount_added`].
        privileged: _,
        mounts: _,
        // [`repo_moved`].
        store: _,
        master: _,
        // Decided when the box was made, and never after.
        visiting: _,
        // The repo's area, by the repo id in the store's path, or a visiting box's own: `store`.
        tools: _,
        // The switch: `gh-broker`, against the route the start took rather than this.
        brokered: _,
        // The code's list for the two above: [`remade`].
        inherits: _,
        // Read by the start alone and by nothing in the box after it.
        start_bin: _,
        pidfile: _,
        fleet_name: _,
        // Where the box's tools keep their caches, by what is in its checkout. An agent adding a
        // `package.json` is ordinary work, and a badge that comes up for that is one people learn to
        // ignore. The next start uses the new caches, and until it the tools work with their own.
        kinds: _,
        // The sandbox user's own, the same for every start in this sandbox. They are read from the
        // environment of whoever asks, so a doctor run as somebody else would call every box stale.
        home: _,
        runtime_dir: _,
        shell_env_file: _,
        model_scratch: _,
        // Applied to running boxes as they are (Settings' "Apply to running boxes", and each server
        // start for the fleet's own), so a restart is not what a change to them needs.
        limits: _,
        fleet_limits: _,
        guarantees: _,
        cgroup_root: _,
    } = now;
    let mut stale = Vec::new();
    stale.extend(born_with_the_home_open(born).then_some("home"));
    if !same_place(&born.fleet_root, fleet_root)
        || !same_place(&born.root, root)
        || !same_place(&born.state, state)
    {
        stale.push("moved");
    }
    let covers = cover_changed(born.exposure().spelled(), now.exposure());
    stale.extend(covers);
    // A repository added or removed moves all of these too, and is already said.
    if covers != Some("exposure") {
        stale.extend(mount_added(born, now).then_some("mounts"));
        stale.extend(repo_moved(born, now).then_some("store"));
        stale.extend((born.repo != *repo).then_some("scope"));
    }
    if born.telemetry != *telemetry {
        stale.push("telemetry");
    }
    stale.extend(super::versions::stale_keys(&born.versions, versions));
    // Only onto agent's user manager, where the boxes and their containers have one ceiling. The
    // other way is what a `skein` run from a login shell works out for itself (`fleet::boxes_tree`).
    if born.boxes_cgroup != *boxes_cgroup && *boxes_cgroup != boxes_cgroup_rel_for(&BoxesTree::Root)
    {
        stale.push("cgroup");
    }
    // Both on a broker, at two addresses: the box's own goes to a port nothing serves. On one of
    // them alone it is the switch's reason, or no broker is running and a restart would not help.
    if !born.gh_broker.is_empty() && !gh_broker.is_empty() && born.gh_broker != *gh_broker {
        stale.push("broker-address");
    }
    stale
}

/// Whether the cover a box was born under is not `now`'s, and which switch moved it: the workshop
/// setting, or a repository registered or removed under the box's name.
fn cover_changed(born: &str, now: Exposure) -> Option<&'static str> {
    let now = now.spelled();
    match (born == "workshop") != (now == "workshop") {
        true => Some("workshop"),
        false => (born != now).then_some("exposure"),
    }
}

/// Do these two paths name one place? The same words, or the same directory by another way to it,
/// as a home reached through a link is.
fn same_place(a: &str, b: &str) -> bool {
    a == b
        || matches!(
            (std::fs::canonicalize(a), std::fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Is there a mount a covered box would now be covered from and is not: one on the manifest now,
/// not on the one it was started with nor under a mount that was, and there to be covered? A mount
/// taken away is no reason: what covers it in the box goes on hiding it. Nor is any mount to a box
/// that is not covered.
///
/// Not skein's home, whose absence from the older list has a reason of its own (`home`).
fn mount_added(born: &BoxSpec, now: &BoxSpec) -> bool {
    let home = skeins_home();
    born.exposure() == Exposure::Covered
        && now.exposure() == Exposure::Covered
        && now
            .mounts
            .lines()
            .any(|m| m != home && !on_manifest(&born.mounts, m) && std::path::Path::new(m).is_dir())
}

/// Is what the box is given of its repository, its store or the master copy of one that lives only
/// on this machine, somewhere else now?
fn repo_moved(born: &BoxSpec, now: &BoxSpec) -> bool {
    !same_place(&born.store, &now.store) || !same_place(&born.master, &now.master)
}

/// [`remade`] for a box whose record keeps no spec, started before one was kept: its walls, when the
/// record has them, and whether what skein sets in every box is still what it set then
/// ([`SET_BEFORE_THE_SPEC_WAS_KEPT`]). Such a box had no more of its start recorded, so nothing else
/// is claimed of it.
fn remade_unrecorded(name: &str, record: &crate::place::PlaceRecord) -> bool {
    // An adopted session, whose empty launcher has already said so.
    if record.launcher.is_empty() {
        return false;
    }
    set_in_every_shape_of_box() != SET_BEFORE_THE_SPEC_WAS_KEPT
        || record
            .walls
            .as_ref()
            .is_some_and(|w| render_walls(&unrecorded_spec(w).walls(name)) != w.rendered)
}

/// [`respecified`] for a box whose record keeps no spec, from the fields it does keep. Each that is
/// missing is read as neither answer, so the box is left alone about it.
fn respecified_unrecorded(
    name: Option<&Name>,
    record: &crate::place::PlaceRecord,
) -> Vec<&'static str> {
    let mut stale = Vec::new();
    let born = record.walls.as_ref().map(unrecorded_spec);
    if born.as_ref().is_some_and(born_with_the_home_open) {
        stale.push("home");
    }
    // Every box is scoped to its own repository now (SKEIN-1643), so one born at fleet scope was
    // started before that.
    if record.scoped == Some(false) {
        stale.push("scope");
    }
    let Some(Ok(now)) = name.map(BoxSpec::now) else {
        return stale;
    };
    let covers = record
        .exposure
        .as_deref()
        .and_then(|was| cover_changed(was, now.exposure()));
    stale.extend(covers);
    // Kept since the cover was, so never without it.
    if let Some(born) = born.filter(|_| record.exposure.is_some() && covers != Some("exposure")) {
        stale.extend(mount_added(&born, &now).then_some("mounts"));
        stale.extend(repo_moved(&born, &now).then_some("store"));
    }
    if record.telemetry.is_some_and(|born| born != now.telemetry) {
        stale.push("telemetry");
    }
    if let Some(born) = &record.versions {
        stale.extend(super::versions::stale_keys(born, &now.versions));
    }
    stale
}

/// The part of a spec that [`crate::place::WallsBorn`] kept, for the box that has nothing else.
fn unrecorded_spec(w: &crate::place::WallsBorn) -> BoxSpec {
    BoxSpec {
        fleet_root: w.fleet_root.clone(),
        root: w.root.clone(),
        state: w.state.clone(),
        mounts: w.mounts.clone(),
        store: w.store.clone(),
        master: w.master.clone(),
        privileged: w.privileged,
        visiting: w.visiting,
        home: w.home.clone(),
        runtime_dir: w.runtime_dir.clone(),
        shell_env_file: w.shell_env_file.clone(),
        ..BoxSpec::default()
    }
}

/// [`set_in_every_shape_of_box`] as it was when the placement record began to keep the spec. A box
/// started before that whose launcher is this one had exactly these names and values, so while they
/// are unchanged it is left alone, and once one changes it is told to restart. It goes, with the rest
/// of what reads a record that keeps no spec, once no running box was started that long ago.
const SET_BEFORE_THE_SPEC_WAS_KEPT: &str = "6eeede5bbff5e164";

/// What skein sets in a box and lets it inherit, for each shape of box that differs, as one hash.
fn set_in_every_shape_of_box() -> String {
    static SET: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SET.get_or_init(|| {
        let shape = |tools: &str, version: &str| BoxSpec {
            home: "/h".into(),
            fleet_root: "/f".into(),
            root: "/f/b".into(),
            state: "/s".into(),
            model_scratch: "/h/scratch".into(),
            tools: tools.into(),
            versions: [(version.to_string(), "v".to_string())].into(),
            ..BoxSpec::default()
        };
        let mut said: Vec<String> = [
            ("r", ""),
            ("r", super::versions::RUST_REPO),
            ("", super::versions::RUST),
            ("", ""),
        ]
        .iter()
        .flat_map(|(tools, version)| shape(tools, version).environment("b"))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
        for (visiting, brokered) in [(false, false), (true, false), (false, true)] {
            // Less the one name only a test's start holds: it reached no box started then, as
            // [`remade`] asks of a box whose spec is kept.
            let mut names = inherits(visiting, brokered);
            names.retain(|n| *n != "SKEIN_BOX_DOCKER");
            said.push(names.join(" "));
        }
        revision_of_all(said.iter().map(String::as_str))
    })
    .clone()
}

/// Whether `name`'s "GitHub through the broker" switch is on while skein's broker is not running,
/// so it is on its own token (`ghbroker::switched_on_without_broker`, SKEIN-2024): the board row's
/// `gh_broker`, beside the stale reasons it is kept out of.
pub fn broker_switch_without_broker(name: &str) -> bool {
    crate::ghbroker::switched_on_without_broker(&crate::config::skein_home(), name)
}

/// Was a covered box born with skein's home left open to it (SKEIN-2012)? Its manifest names
/// neither the home nor anything holding it, so the launcher covered only the directories under it
/// and the box can read and write the rest: `identities.json`, `private/`, `declared/`. Until it
/// restarts, nothing else changes that.
///
/// Not the workshop box, which gets no cover by choice, nor one with no manifest, which is
/// uncovered and has a reason of its own (`exposure`).
fn born_with_the_home_open(born: &BoxSpec) -> bool {
    born.exposure() == Exposure::Covered && !on_manifest(&born.mounts, &skeins_home())
}

fn skeins_home() -> String {
    crate::config::skein_home().to_string_lossy().into_owned()
}

/// Is `path` one of these mounts, or under one?
fn on_manifest(mounts: &str, path: &str) -> bool {
    mounts
        .lines()
        .any(|m| !m.trim_end_matches('/').is_empty() && under(path, m))
}

/// Which kit a start provisions a box with — the hash, comments cut as in [`launcher_revision`],
/// of everything [`install_launcher`] puts in the sandbox that the provisioning run executes or
/// reads: the provisioning script, the browser linker beside it, and each helper the script names
/// under its `$skein_probe` directory (SKEIN-1327).
///
/// Those helpers are found by reading the script, not listed here, so a helper the kit starts
/// running is in the revision without anybody remembering to add it; `the_kit_revision_covers_every_file_the_kit_runs`
/// holds each name to a file the install actually writes.
///
/// Computed once, for the reason [`launcher_revision`] is.
pub fn kit_revision() -> String {
    static REVISION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    REVISION
        .get_or_init(|| {
            let files = kit_files();
            revision_of_all(files.iter().map(|(_, body)| body.as_str()))
        })
        .clone()
}

/// The files [`kit_revision`] hashes, as `(name, body)` in the order the kit meets them; a helper
/// the script names that the install does not write is present with an empty body, which the test
/// beside this refuses.
fn kit_files() -> Vec<(String, String)> {
    let mut files = vec![
        ("skein-startup.sh".to_string(), KIT_STARTUP_SH.to_string()),
        (
            "skein-link-browsers.sh".to_string(),
            KIT_LINK_BROWSERS_SH.to_string(),
        ),
    ];
    // Where the kit's `$skein_probe` is: beside the installed script, in the turn-state plugin's
    // `probe` directory (`skein-startup.sh`, the line that sets `skein_probe`).
    let provision = box_provision_path();
    let beside = provision.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let probe = format!("{beside}/{}/probe/", crate::runtime::TURN_STATE_PLUGIN);
    let installed = crate::probes::plugin_install();
    for helper in kit_helpers() {
        let body = installed
            .iter()
            .find(|(path, _)| path.strip_prefix(&probe) == Some(helper.as_str()))
            .map(|(_, body)| body.clone())
            .unwrap_or_default();
        files.push((helper, body));
    }
    files
}

/// Every `$skein_probe/<file>` the provisioning script names, once each, in order.
fn kit_helpers() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in cover_text(KIT_STARTUP_SH) {
        let mut rest = line;
        while let Some(at) = rest.find("$skein_probe/") {
            rest = &rest[at + "$skein_probe/".len()..];
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                .collect();
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The placement record of a box that runs or may, which says what it was started with — `None` for
/// a box known not to be running, whose next start decides everything again. One skein cannot tell
/// about keeps its record's answers (SKEIN-2095): it may be running on them.
///
/// For a decision that must hold until the box restarts rather than follow the configuration at
/// once: un-scoping a running box used to delete its tokens within a tick while it still had
/// `SKEIN_GIT_TOKENS` set, so it could not push at all until somebody restarted it (SKEIN-1331).
///
/// The record is read first, so a box skein never placed costs no liveness sweep.
pub fn unstopped_record(name: &str) -> Option<crate::place::PlaceRecord> {
    let record = crate::place::shared_record(name)?;
    (!known_stopped(name)).then_some(record)
}

/// The line in `box-session.sh` that [`install_launcher`] replaces with [`launcher_revision`].
const LAUNCHER_REVISION_MARK: &str = "@SKEIN_LAUNCHER_REVISION@";

/// What isolation this build of skein gives a box — content-derived from the launcher's own body.
///
/// A box keeps the mount namespace it was born with. `install_launcher` refreshes the script in the
/// sandbox on every start and every heal, and none of that reaches a box that is already up: it is
/// covered by whatever `box-session.sh` said on the day it started, until somebody restarts it. So
/// there has to be a value that travels with the box, and this is it.
///
/// **Comments are cut, and nothing else is.** The narrower version — hash only the lines carrying a
/// bwrap mount directive — was written first and is wrong, for a reason worth keeping: the cover is
/// not only the binds, it is the conditions around them. `/run/user` and `/run/secrets` are tmpfs'd
/// for *non-privileged* boxes only, so a change to which boxes get that cover moves no `--tmpfs`
/// line at all, and a revision over the bind lines would go silent on exactly the class of change
/// this exists to catch. Coarse in the safe direction: a reworded error message asks somebody to
/// restart a box that did not need it, which costs a restart; the other direction costs the cover.
///
/// Comments are cut because they are the one edit that can never change what a box can reach, and
/// they are most of this file — the same argument [`crate::probes`]'s `probe_revision` makes for
/// hashing generated hook wiring rather than the probe scripts' bodies.
///
/// **The shims' bodies are hashed with it** ([`launcher_parts`], SKEIN-1518, slice 7): each was a
/// heredoc in the launcher until it moved to a file beside it, and what a box's `sudo`, `rustup`,
/// `gh`, `git` and `docker` do is part of what the box was started with, so a change there asks for a restart as
/// it did before the move.
///
/// Computed once. It is a hash of compile-time constants, so it cannot change while the process
/// runs — and the caller is the board, which asks it once per box per tick.
pub fn launcher_revision() -> String {
    static REVISION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    REVISION
        .get_or_init(|| revision_of_all(launcher_parts()))
        .clone()
}

/// Everything [`launcher_revision`] hashes: the launcher, then the static bodies of
/// every box's shims, which `skein box-start` writes. A body left out of this is one a running box
/// can hold an older copy of with nothing asking for a restart.
fn launcher_parts() -> [&'static str; 6] {
    [
        BOX_SESSION_SH,
        SUDO_SHIM_SH,
        RUSTUP_SHIM_SH,
        GH_SHIM_SH,
        GIT_SHIM_SH,
        DOCKER_SHIM_SH,
    ]
}

/// Would this text behave differently from that one — the hash behind [`launcher_revision`], over
/// [`cover_text`].
///
/// Private to the module on purpose: the production answers are about the two embedded scripts,
/// and a public version taking any script would invite a caller to ask about the copy on disk —
/// which is the question this whole mechanism exists because nobody can answer. Only the tests ask
/// it of one script now; [`launcher_revision`] hashes all of [`launcher_parts`].
#[cfg(test)]
fn revision_of(script: &str) -> String {
    revision_of_all([script])
}

/// [`revision_of`] over several scripts, each ended by a NUL so that text moved from the end of
/// one into the start of the next is still a change.
fn revision_of_all<'a>(scripts: impl IntoIterator<Item = &'a str>) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    let mut eat = |byte: u8| {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    };
    let mut scripts = scripts.into_iter().peekable();
    while let Some(script) = scripts.next() {
        for line in cover_text(script) {
            line.bytes().for_each(&mut eat);
            eat(b'\n');
        }
        if scripts.peek().is_some() {
            eat(0);
        }
    }
    format!("{hash:016x}")
}

/// A script with its comments and blank lines cut — what [`revision_of`] hashes. `#` opens a
/// whole-line comment in shell and in Python both, which is what lets one cut serve the launcher
/// and the agent.
///
/// Whole-line comments only. A `#` mid-line is a comment in shell and is also a character inside
/// quite ordinary strings here (`#{pid}` is tmux's format language, in the line that reports the
/// anchor), and a cut that took it would drop the anchor report from the revision.
fn cover_text(script: &str) -> impl Iterator<Item = &str> {
    script
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim_start().is_empty() && !line.trim_start().starts_with('#'))
}

/// The launcher's bytes with the revision of those bytes stamped into them.
///
/// Stamped rather than passed at launch, and the difference is the whole mechanism. A revision
/// skein handed the script on its command line would report what *skein* was running; the question
/// is what the *script* does, and the two disagree in precisely the case that matters — a sandbox
/// carrying a launcher older than the binary talking to it.
fn stamped_launcher() -> String {
    BOX_SESSION_SH.replace(LAUNCHER_REVISION_MARK, &launcher_revision())
}

/// What the launcher left at `path` in a box's host state directory at its last start, trimmed,
/// or empty when there is nothing there to read.
///
/// A start-time result the launcher could not know before it ran, kept where a box cannot rewrite
/// it (SKEIN-1518, slice 5): every box writes its root, so a file there is one a box could
/// make say anything, while a covered box has [`crate::state::boxes::of_box`] read-only. The path is the same on
/// the host and in the sandbox, so this is a read, not a crossing. Looked for twice, 10 ms apart,
/// because the launcher renames the file into place on the virtiofs share, where a file being
/// replaced can briefly fail to open (SKEIN-1553).
pub(super) fn launcher_left(path: &std::path::Path) -> String {
    std::fs::read_to_string(path)
        .or_else(|_| {
            std::thread::sleep(Duration::from_millis(10));
            std::fs::read_to_string(path)
        })
        .map(|said| said.trim().to_string())
        .unwrap_or_default()
}

/// Whether `name`'s session was put behind the signal wall at its last start (SKEIN-1901):
/// `scoped`, `unscoped <why>` or `workshop`, from the `signals.state` the launcher leaves in the
/// box's host state ([`launcher_left`]), or `None` when it said nothing — a helper too old to
/// answer, or no file. It used to be printed as a `SKEIN_SIGNALS` line and parsed back out of the
/// start's output (SKEIN-1518, slice 5).
pub fn signals_said(name: &Name) -> Option<String> {
    let path = crate::state::boxes::signals_state(&skein_home(), name.as_str());
    Some(launcher_left(&path)).filter(|said| !said.is_empty())
}

/// What a running box's row says of the signal wall when its record holds no `SKEIN_SIGNALS`
/// (SKEIN-1915): a launcher from before the fact, so nothing says which side of the wall the box is
/// on. Never a word the launcher prints, so it cannot be mistaken for one of its answers.
pub const SIGNALS_UNRECORDED: &str = "unrecorded";

/// The signal-wall word for a running box's row, from its placement record (SKEIN-1915).
///
/// The record's own answer when it has one. When it has none, the box started on a launcher from
/// before `SKEIN_SIGNALS`, and an empty answer once read as a box behind the wall: `skein doctor`
/// said every box was, over boxes that had never been asked. So a silent record is
/// [`SIGNALS_UNRECORDED`] — except for the workshop box, whose record already says `workshop` as its
/// exposure: the spec and the launcher decide both from the one `SKEIN_BOX_PRIVILEGED`, so a box
/// whose exposure is `workshop` was outside the wall by design.
pub fn signals_on_row(rec: &crate::place::PlaceRecord) -> String {
    match (&rec.signals, rec.exposure.as_deref()) {
        (Some(said), _) => said.clone(),
        (None, Some("workshop")) => "workshop".to_string(),
        (None, _) => SIGNALS_UNRECORDED.to_string(),
    }
}

/// Why a box's signals are not walled in, when they are not and nobody chose that: the reason
/// after `unscoped`, or `None` for `scoped`, `workshop`, and a launcher that did not say.
pub fn signals_unscoped(signals: &str) -> Option<&str> {
    signals
        .strip_prefix("unscoped")
        .map(str::trim)
        .map(|why| match why.is_empty() {
            true => "reason not recorded",
            false => why,
        })
}

/// [`signals_unscoped`]'s reason, as a person reads it. `no-skein` is the launcher's own word for a
/// fleet with no skein where every box looks for it; anything else is the helper's sentence about
/// this kernel.
pub fn unscoped_reason(why: &str) -> String {
    match why {
        "no-skein" => "there was no skein in the fleet's .skein folder when it started".to_string(),
        kernel => kernel.to_string(),
    }
}

/// Whether a reported ceiling state is one that actually bounds the box.
///
/// The first word is the answer and the rest is the reason, so this is a prefix test rather than a
/// list of the ways to be uncapped — another reason added in the launcher tomorrow is
/// reported correctly by a host that has never heard of it.
pub fn is_capped(state: &str) -> bool {
    state.split_whitespace().next() == Some("capped")
}

/// The revision the launcher reported on stdout, or empty if it reported none.
///
/// Empty is a real answer and not a failure: a launcher old enough to predate this line cannot say
/// anything, and neither can the adoption path, where no launcher runs at all. Both mean the same
/// thing — this box's cover is not known to be the current one — and [`crate::place::PlaceRecord`]
/// stores it as such rather than guessing.
///
/// **The first line, not the last** (SKEIN-1326). The launcher prints its own line before any box
/// namespace exists, and then hands the box's start to a `bash -lc` inside the namespace — a login
/// shell, which reads `~/.bash_profile` from the box's own home, a file the box writes. Whatever
/// that profile prints lands on this same stdout, after the launcher's line. Read last-wins, a box
/// could print the current revision there and be reported as started under the current launcher by
/// one that was older, which is the one thing this value exists to say — and the cockpit's Restart
/// reads it to decide whether to restart the whole box or only its agent.
pub fn launcher_from_launch(out: &str) -> String {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("SKEIN_LAUNCHER "))
        .next()
        .map(|rev| rev.trim().to_string())
        .filter(|rev| !rev.is_empty() && rev != LAUNCHER_REVISION_MARK)
        .unwrap_or_default()
}

/// Write `box-session.sh` and the provisioning script into the sandbox, over stdin rather than as
/// arguments — both are large and `sbx exec`'s argv is visible in every process listing on the host.
pub fn install_launcher(sandbox: &str) -> Result<(), String> {
    let launcher = stamped_launcher();
    for (path, body) in [
        (box_session_path(), launcher.as_str()),
        (box_provision_path(), KIT_STARTUP_SH),
        (box_link_browsers_path(), KIT_LINK_BROWSERS_SH),
        (git_credential_helper_path(), GIT_CREDENTIAL_SH),
    ] {
        install_file(sandbox, &path, body)?;
    }
    // skein's box plugin, beside the launcher and under the same read-only `.skein`, so the plugin
    // every box loads is always this build's (box-plugin.md §2.1, SKEIN-1056). Both of its variants,
    // the full one and the turn-state one a fleet with the switch off loads (SKEIN-1062).
    for (path, body) in crate::probes::plugin_install() {
        install_file(sandbox, &path, &body)?;
    }
    remove_old_shims(sandbox);
    Ok(())
}

/// The shim bodies an older skein installed beside the launcher, removed (SKEIN-1518): the launcher
/// read them there, and `skein box-start` carries its own.
///
/// No running box needs them. The launcher copied each body into the box's own `bin` as the box
/// started and bound that copy, so a box started before this keeps what it has. Only a regular file
/// whose first line is a shim body's is removed, and after the new launcher is in place, so no start
/// after this looks for one. One that could not be removed is only a file nothing reads.
fn remove_old_shims(sandbox: &str) {
    const SHIMS: [&str; 5] = ["docker", "gh", "git", "sudo", "rustup"];
    let dir = format!("{}/.skein", fleet_root());
    let at = |name: &str| format!("{dir}/{name}-shim.sh");
    // Asked first where this process can see them, because a script is a shell of its own.
    let none = || {
        SHIMS
            .iter()
            .all(|n| std::fs::symlink_metadata(at(n)).is_err())
    };
    if crate::place::standing_in(sandbox).is_ok() && none() {
        return;
    }
    let files: Vec<String> = SHIMS.iter().map(|n| sh_quote(&at(n))).collect();
    let script = format!(
        "for f in {}; do [ -f \"$f\" ] && [ ! -L \"$f\" ] && \
         IFS= read -r first <\"$f\" && case \"$first\" in '# The body of the '*' shim every box is given '*) \
         rm -f -- \"$f\" ;; esac; done; true",
        files.join(" ")
    );
    if let Err(why) = sandbox_itself(sandbox).write(&script, b"", Duration::from_secs(30)) {
        eprintln!("skein: the old shim files in {dir} were not removed ({why})");
    }
}

/// Put one of [`install_launcher`]'s files in place, unless the sandbox already has exactly it.
///
/// **A file already holding these bytes at mode 755 is left alone** (SKEIN-1322). Each write is a
/// shell of its own, and the install is 69 files today (four scripts and both plugin variants), run
/// at server start and again at every box start, heal and relaunch. Timed in
/// `tests/ui/onboarding.mjs`'s first box start on a dev box, that was 3.5 s of a 4.8 s start, about
/// 57 ms a file, spent rewriting bytes the server's own start had just written. It is
/// also safer than rewriting: `cat >` truncates `box-session.sh` while another box's launcher may
/// be reading it, and bash reads a script as it runs it. The copy stays this build's, which is
/// what the rewrite was for — a file that differs in a byte or in its mode is written as before.
///
/// Read from this process only when it is standing in that sandbox
/// ([`crate::place::standing_in`]), where the sandbox's files are its own; any other address takes
/// the write, which refuses it in-band.
fn install_file(sandbox: &str, path: &str, body: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let already = crate::place::standing_in(sandbox).is_ok()
        && std::fs::metadata(path)
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o7777 == 0o755)
        && std::fs::read(path).is_ok_and(|on_disk| on_disk == body.as_bytes());
    if already {
        return Ok(());
    }
    let dir = path
        .rsplit_once('/')
        .map(|(d, _)| d)
        .unwrap_or(crate::util::DEFAULT_FLEET_ROOT);
    let script = format!(
        "mkdir -p {} && cat > {} && chmod 755 {}",
        sh_quote(dir),
        sh_quote(path),
        sh_quote(path)
    );
    // The fleet sandbox itself, not a box inside it — no namespace to enter.
    sandbox_itself(sandbox)
        .write(&script, body.as_bytes(), Duration::from_secs(30))
        .map_err(|why| install_failed(sandbox, path, dir, &why))
}

/// What [`install_file`] says when the write failed: the file, what it should be, and what is in
/// its way when this process can see that (SKEIN-1905).
///
/// **The shell's words alone name nothing.** On a sandbox whose coreutils are uutils (Ubuntu
/// 26.04), `mkdir -p <dir>` where `<dir>` is a plain file says `mkdir: Already exists` — no path —
/// and that reached the `repairs` check and `server-started.json` as the whole reason. So the path
/// and what was expected there lead, and the shell's words follow in brackets. Where this process
/// stands in the sandbox, it looks for the component of the path that is not a directory, which is
/// the cause in every case seen, rather than leaving the person to find it.
fn install_failed(sandbox: &str, path: &str, dir: &str, why: &str) -> String {
    let why = why.trim();
    let blocker = crate::place::standing_in(sandbox)
        .is_ok()
        .then(|| not_a_directory_on(path))
        .flatten();
    match blocker {
        Some(b) if b == path => format!(
            "{path} should be a file of mode 755 that skein installs, but a directory is there \
             ({why})"
        ),
        Some(b) => format!(
            "{path} should be a file of mode 755 that skein installs in the directory {dir}, but \
             {b} is not a directory ({why})"
        ),
        None => format!(
            "{path} should be a file of mode 755 that skein installs in the directory {dir}, and \
             writing it failed: {why}"
        ),
    }
}

/// The first thing on the way to `path` that is there and is not a directory — or `path` itself
/// when it is a directory, where a file belongs. `None` when nothing in the way can be seen.
fn not_a_directory_on(path: &str) -> Option<String> {
    let target = std::path::Path::new(path);
    if target.is_dir() {
        return Some(path.to_string());
    }
    let mut ancestors: Vec<&std::path::Path> = target.ancestors().skip(1).collect();
    ancestors.reverse();
    ancestors
        .into_iter()
        .find(|a| a.exists() && !a.is_dir())
        .map(|a| a.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The revision has to answer "would restarting this box change what it can reach", and the
    /// cheap way to get that wrong is to hash the file. Most of `box-session.sh` is prose — it is
    /// the file where the reasoning lives — so a hash over its bytes would ask every box in the
    /// fleet to restart because somebody fixed a typo, and the ask would stop being read.
    #[test]
    fn a_comment_is_not_a_reason_to_restart_a_box() {
        let commented = BOX_SESSION_SH.replace(
            "set -uo pipefail",
            "# a sentence somebody added while explaining this\nset -uo pipefail",
        );
        assert_ne!(commented, BOX_SESSION_SH, "the edit did not apply");
        assert_eq!(
            revision_of(&commented),
            revision_of(BOX_SESSION_SH),
            "a comment moved the revision, so a docs edit asks for a fleet restart"
        );
    }

    /// The other direction, and the one that costs a cover rather than a restart: anything the
    /// launcher *runs* has to move it, including what it hands on and not only what it does: the
    /// box's ceiling can change with no ceiling's own line changing. Which boxes get one is
    /// `fleet::boxcgroup`'s since SKEIN-1518; what the launcher still decides is what it hands that
    /// verb, so the edit here is a box handed no limits.
    #[test]
    fn a_change_to_who_gets_a_ceiling_moves_the_revision() {
        let before = revision_of(BOX_SESSION_SH);
        let widened = BOX_SESSION_SH.replace(
            "box-cgroup \"$box\" \"$$\" \"$limits\")",
            "box-cgroup \"$box\" \"$$\" \"\")",
        );
        assert_ne!(widened, BOX_SESSION_SH, "the edit did not apply");
        assert_ne!(
            revision_of(&widened),
            before,
            "the ceiling changed for a whole class of boxes and the revision did not notice"
        );
    }

    /// **A change to what a box's `sudo`, `rustup`, `gh`, `git` or `docker` runs asks for a
    /// restart, as it did when their bodies were heredocs in the launcher** (SKEIN-1518, slice 7).
    /// Each body is a file of its own now, so the revision has to hash it as well as
    /// `box-session.sh`; a body left out would let a box run one copy of its shim while the board
    /// called it current.
    ///
    /// Each body is found in what [`launcher_revision`] hashes, given one more line that runs, and
    /// the hash compared. What would make it fail: a body dropped from [`launcher_parts`] (the
    /// lookup panics, naming it), or a body that no longer moves the revision.
    #[test]
    fn a_change_to_a_shim_body_moves_the_launcher_revision() {
        let now = launcher_revision();
        assert_eq!(
            now,
            revision_of_all(launcher_parts()),
            "the revision is not the hash of the parts this test edits"
        );
        for (shim, body) in [
            ("sudo", SUDO_SHIM_SH),
            ("rustup", RUSTUP_SHIM_SH),
            ("gh", GH_SHIM_SH),
            ("git", GIT_SHIM_SH),
            ("docker", DOCKER_SHIM_SH),
        ] {
            let mut parts = launcher_parts().map(str::to_string);
            let at = parts.iter().position(|p| p == body).unwrap_or_else(|| {
                panic!("launcher_revision does not hash the {shim} shim's body")
            });
            parts[at].push_str("\nexit 3\n");
            assert_ne!(
                revision_of_all(parts.iter().map(String::as_str)),
                now,
                "the {shim} shim's body changed and the launcher revision did not notice"
            );
        }
    }

    /// What goes into the sandbox carries the revision of what went into the sandbox.
    ///
    /// Driven through `install_launcher` against a fake `sbx` that keeps what it is fed, rather
    /// than against `stamped_launcher` directly — which is the version this test was first written
    /// as, and it passed with `install_launcher` sending the unstamped constant. A test of the
    /// stamping function says nothing about whether the installer uses it, and that wiring is the
    /// entire mechanism: an unstamped launcher in the sandbox reports nothing, and every box it
    /// starts reads as uncovered forever.
    ///
    /// The marker is left in the repo's own copy on purpose — a made-up revision there would be a
    /// claim — so what is checked is that the installed bytes never carry it.
    ///
    /// **Kept through the execution seam, not a fake `sbx` on `$PATH`.** The fake was the thing
    /// that caught the bytes; with no hop to intercept it would be bypassed and `install_launcher`
    /// would write into the real fleet root (SKEIN-592). The seam substitutes the argv while
    /// leaving the pipe, the timeout and the exit handling production's — which is what makes
    /// "what was sent" the same bytes a sandbox would have received.
    #[test]
    fn the_installed_launcher_knows_which_launcher_it_is() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        std::env::set_var("SKEIN_HOME", home.as_ref() as &std::path::Path);
        // A fixture fleet root, and here it is not only about the guard: `install_launcher`
        // WRITES the launcher out to whatever root it resolves, and the seam is what keeps that
        // out of a real one. Left unset the root was `/boxes` — SKEIN-530's class, and the reason
        // `util::fleet_root` now refuses an unpinned test (SKEIN-690).
        std::env::set_var("SKEIN_FLEET_ROOT", home.join("fleet"));
        let kept = home.join("kept");
        std::fs::create_dir_all(&kept).unwrap();

        // Each write lands in the next numbered file, so "the FIRST thing installed" below is a
        // claim about ordering rather than about whichever write happened to be last.
        let into = kept.clone();
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            if !crate::place::seam::asks(argv, &[crate::testutil::crossings::INSTALL]) {
                return None;
            }
            let n = std::fs::read_dir(&into).map(|d| d.count()).unwrap_or(0);
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("cat > {}/{n}", into.display()),
            ])
        }));

        install_launcher("skein-fleet").expect("install the launcher into the stood-in sandbox");

        let installed = std::fs::read_to_string(kept.join("0")).expect("the launcher was sent");
        assert!(
            installed.starts_with("#!/usr/bin/env bash"),
            "the first thing installed was not the launcher"
        );
        assert!(
            !installed.contains(LAUNCHER_REVISION_MARK),
            "the launcher went into the sandbox unstamped, so every box it starts reports nothing"
        );
        assert!(
            installed.contains(&format!("launcher_revision=\"{}\"", launcher_revision())),
            "the stamp did not land on the line the script reads"
        );
        std::env::remove_var("SKEIN_FLEET_ROOT");
        std::env::remove_var("SKEIN_HOME");
    }

    /// **skein's box plugin is installed where every box's argv looks for it**, byte for byte
    /// (SKEIN-1056) — both variants, the full one and the turn-state one (SKEIN-1062).
    ///
    /// Driven through the same seam as the launcher test above, keeping each write's argv beside
    /// its bytes. What would make it fail: the plugin loop dropped from `install_launcher` (boxes
    /// would be started with a `--plugin-dir` naming an empty directory), or its path computed
    /// from anything but `runtime::plugin_dir`, which is the path the adapter strings resolve to.
    #[test]
    fn the_box_plugin_is_installed_where_the_agent_is_told_to_load_it() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let kept = home.join("kept");
        std::fs::create_dir_all(&kept).unwrap();
        let into = kept.clone();
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            if !crate::place::seam::asks(argv, &[crate::testutil::crossings::INSTALL]) {
                return None;
            }
            let n = std::fs::read_dir(&into).map(|d| d.count()).unwrap_or(0) / 2;
            std::fs::write(into.join(format!("{n}.argv")), argv.join("\n")).unwrap();
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("cat > {}/{n}.body", into.display()),
            ])
        }));

        install_launcher("skein-fleet").expect("install into the stood-in sandbox");

        let writes: Vec<(String, String)> = (0..)
            .map_while(|n| {
                Some((
                    std::fs::read_to_string(kept.join(format!("{n}.argv"))).ok()?,
                    std::fs::read_to_string(kept.join(format!("{n}.body"))).ok()?,
                ))
            })
            .collect();
        for (path, body) in crate::probes::plugin_install() {
            let landed = writes
                .iter()
                .find(|(argv, _)| argv.contains(&format!("cat > {}", sh_quote(&path))))
                .unwrap_or_else(|| panic!("nothing was installed at {path}"));
            assert_eq!(landed.1, body, "{path} was installed with other bytes");
        }
    }

    /// **The shim bodies an older skein installed go when skein updates, and nothing else does**
    /// (SKEIN-1518). Three are what it installed; a fourth is a person's file at one of the names, a
    /// fifth a link there, and beside them a body under a name that was never one.
    ///
    /// What makes it fail: the install leaving them; a file removed for its name alone, or the
    /// link's far end judged and the link taken.
    #[test]
    fn an_older_skeins_shim_files_are_removed_and_nothing_else_is() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let _stood_in = crate::place::seam::install(Box::new(|argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            Some(vec!["sh".to_string(), "-c".into(), script])
        }));
        let at = |name: &str| home.join("fleet/.skein").join(name);
        std::fs::create_dir_all(at("")).unwrap();
        for (name, body) in [
            ("docker-shim.sh", DOCKER_SHIM_SH),
            ("gh-shim.sh", GH_SHIM_SH),
            ("rustup-shim.sh", RUSTUP_SHIM_SH),
            ("git-shim.sh", "#!/bin/sh\n# mine\n"),
            ("other-shim.sh", GIT_SHIM_SH),
        ] {
            std::fs::write(at(name), body).unwrap();
        }
        std::os::unix::fs::symlink("other-shim.sh", at("sudo-shim.sh")).unwrap();
        install_launcher("skein-fleet").expect("the install");
        let left: Vec<&str> = ["docker", "gh", "rustup", "git", "sudo", "other"]
            .into_iter()
            .filter(|n| std::fs::symlink_metadata(at(&format!("{n}-shim.sh"))).is_ok())
            .collect();
        assert_eq!(left, ["git", "sudo", "other"]);
    }

    /// **A second install writes only what changed** (SKEIN-1322): a file whose bytes and mode
    /// already match is not rewritten, and one that differs in either is.
    ///
    /// Driven through the seam with the production script itself, prefixed by a line that counts
    /// it, so the files really land in the fixture fleet and the second install meets what the
    /// first one left. What would make it fail: the comparison dropped from `install_file` (the
    /// second install rewrites every file again, 3.5 s of every box start), or the mode left out of
    /// it (a launcher a person made unexecutable stays that way and no box starts).
    #[test]
    fn a_second_install_rewrites_only_the_files_that_changed() {
        use std::os::unix::fs::PermissionsExt;
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        env.set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let count = home.join("writes");
        let counted = count.clone();
        let _stood_in = crate::place::seam::install(Box::new(move |argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            Some(vec![
                "sh".to_string(),
                "-c".into(),
                format!("echo w >> {}; {script}", counted.display()),
            ])
        }));
        let writes = || {
            std::fs::read_to_string(&count)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        };

        install_launcher("skein-fleet").expect("the first install");
        let all = writes();
        let files = 4 + crate::probes::plugin_install().len();
        assert_eq!(
            all, files,
            "the first install did not write every file once"
        );

        install_launcher("skein-fleet").expect("the second install");
        assert_eq!(
            writes() - all,
            0,
            "a second install rewrote files that already held exactly these bytes"
        );

        let launcher = box_session_path();
        let hooks = crate::probes::plugin_install()[1].0.clone();
        let mut bytes = std::fs::read(&launcher).unwrap();
        bytes.push(b'\n');
        std::fs::write(&launcher, bytes).unwrap();
        std::fs::set_permissions(&hooks, std::fs::Permissions::from_mode(0o644)).unwrap();
        install_launcher("skein-fleet").expect("the third install");
        assert_eq!(
            writes() - all,
            2,
            "a file that differed in its bytes or its mode was not written again, or more than those two were"
        );
        assert_eq!(
            std::fs::read_to_string(&launcher).unwrap(),
            stamped_launcher(),
            "the changed launcher was not put back"
        );
        assert_eq!(
            std::fs::metadata(&hooks).unwrap().permissions().mode() & 0o777,
            0o755,
            "the file made 644 was not made executable again"
        );
    }

    /// **A launcher that could not be installed says which file, what it should be, and what is in
    /// its way** (SKEIN-1905). The fleet's `.skein` is a plain file here, so the `mkdir -p` the
    /// install runs fails; on uutils its words are `mkdir: Already exists` and nothing else, which
    /// is what the `repairs` check and `server-started.json` used to carry. Driven through the seam
    /// with the production script, so the shell really fails on the real path.
    ///
    /// What would make this fail: the error going back to the shell's words alone, or the search
    /// for what is in the way naming the wrong component (or none).
    #[test]
    fn an_install_that_failed_names_the_file_and_what_is_in_its_way() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &std::path::Path);
        let root = home.join("fleet");
        env.set("SKEIN_FLEET_ROOT", &root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".skein"), "not a directory").unwrap();
        let _stood_in = crate::place::seam::install(Box::new(|argv: &[String]| {
            let script = argv.last().cloned().unwrap_or_default();
            Some(vec!["sh".to_string(), "-c".into(), script])
        }));

        let said = install_launcher("skein-fleet").expect_err("an install over a file succeeded");
        let dot = root.join(".skein");
        assert!(
            said.starts_with(&format!(
                "{} should be a file of mode 755 that skein installs in the directory {}, but {} \
                 is not a directory (",
                box_session_path(),
                dot.display(),
                dot.display()
            )),
            "{said}"
        );
    }

    /// The marker line and the report have to agree, because nothing later can catch it if they do
    /// not: a launcher that prints an empty revision is indistinguishable from one too old to print
    /// anything, and both are reported as an older cover forever. So the installed launcher's
    /// stamp line and its report are run, and what they print is read back as the host reads it.
    ///
    /// What would make it fail: the report printing a variable other than the stamped one, a
    /// second stamp line after the first, or the report reading as anything but `SKEIN_LAUNCHER`.
    #[test]
    fn the_launcher_reports_the_stamp_it_was_given() {
        let installed = stamped_launcher();
        let run: Vec<&str> = installed
            .lines()
            .filter(|l| {
                l.trim_start().starts_with("launcher_revision=")
                    || (l.trim_start().starts_with("printf") && l.contains("SKEIN_LAUNCHER"))
            })
            .collect();
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(format!("set -u\n{}", run.join("\n")))
            .output()
            .expect("bash");
        assert!(
            out.status.success(),
            "the stamp and the report did not run: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            launcher_from_launch(&String::from_utf8_lossy(&out.stdout)),
            launcher_revision(),
            "the launcher does not report the revision it was stamped with: {run:?}"
        );
    }

    #[test]
    fn a_launcher_too_old_to_answer_says_nothing_rather_than_something() {
        assert_eq!(launcher_from_launch("SKEIN_LAUNCHER abc123\n"), "abc123");
        assert_eq!(
            launcher_from_launch("welcome to your box\nSKEIN_LAUNCHER abc123\nSKEIN_ANCHOR 42\n"),
            "abc123",
            "the marker was not found past a chatty profile"
        );
        assert_eq!(
            launcher_from_launch("SKEIN_ANCHOR 42\n"),
            "",
            "a launcher that predates the report was read as having answered"
        );
        // A box's own `~/.bash_profile` runs inside the namespace after the launcher has printed
        // its line, and prints to the same stdout. What would make this fail: `next_back()`, which
        // records the box's claim and calls an older box current (SKEIN-1326).
        assert_eq!(
            launcher_from_launch(&format!(
                "SKEIN_LAUNCHER 0000000000000000\nSKEIN_LAUNCHER {}\nSKEIN_ANCHOR 42\n",
                launcher_revision()
            )),
            "0000000000000000",
            "a revision printed after the launcher's own, where the box's login profile prints, \
             was recorded as the launcher that built the box"
        );
        assert_eq!(
            launcher_from_launch(&format!("SKEIN_LAUNCHER {LAUNCHER_REVISION_MARK}\n")),
            "",
            "an unstamped launcher's placeholder was taken for a revision, so every box it starts \
             would compare equal to every other and none of them to the current cover"
        );
    }

    /// Three answers and only one of them is "current", because the two ways of not knowing are
    /// both ways of not knowing. A record from before this field and a record from the adoption
    /// path are equally silent about what covers the box, and reading silence as agreement is how
    /// the fleet ends up with boxes nobody knows are uncovered — the state SKEIN-88 was filed from.
    #[test]
    fn a_box_that_cannot_say_which_cover_it_has_is_not_taken_to_have_the_current_one() {
        // Pinned: the GitHub broker comparison reads the box's switch and route under the home
        // (SKEIN-2024), and an unpinned `$SKEIN_HOME` is refused.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home).set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let current = launcher_revision();
        // A name no registered repo claims. What varies is the launcher revision, which is what
        // this test is about.
        assert!(
            cover_is_current(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: current.clone(),
                    ..Default::default()
                }
            ),
            "a box started by this launcher was asked to restart for the cover it already has"
        );
        assert!(
            !cover_is_current(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: String::new(),
                    ..Default::default()
                }
            ),
            "a record that says nothing was read as saying the cover is current"
        );
        assert!(
            !cover_is_current(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: "0000000000000000".into(),
                    ..Default::default()
                }
            ),
            "a box born under a different launcher was called current"
        );
        // And the empty case is not empty-equals-empty: a build whose own revision was somehow
        // blank must not make every silent record agree with it.
        assert!(
            !current.is_empty(),
            "this build has no launcher revision to compare against"
        );
    }

    /// **A box started behind other walls than a start would build now reads as needing a
    /// restart** (SKEIN-1518, slice 8). The walls left the launcher's text, so its revision no
    /// longer moves with them; the record keeps the cover's inputs and what it rendered, and the
    /// check renders today's cover from the same inputs. A box started before a wall was added
    /// (here, the `/run/secrets` cover) reads `launcher`; one started behind today's reads current;
    /// a record from before the field is left alone.
    ///
    /// What would make this fail: dropping the walls comparison from `why_cover_is_stale` (the
    /// first row reads empty), or comparing against the record's own text (it always matches).
    #[test]
    fn a_box_started_behind_other_walls_reads_as_needing_a_restart() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let inputs = crate::place::WallsBorn {
            fleet_root: "/boxes".into(),
            root: "/boxes/web-main".into(),
            state: "/host/.skein/boxes/web-main".into(),
            mounts: format!("{}\n/host/code\n", home.display()),
            store: "/host/.skein/repos/web/store/data".into(),
            master: String::new(),
            privileged: false,
            visiting: false,
            home: "/home/agent".into(),
            runtime_dir: "/run/user/1000".into(),
            shell_env_file: SHELL_ENV_FILE.into(),
            rendered: String::new(),
        };
        let today = render_walls(&cover(&CoverOf {
            name: "web-main",
            fleet_root: &inputs.fleet_root,
            root: &inputs.root,
            state: &inputs.state,
            mounts: &inputs.mounts,
            store: &inputs.store,
            master: &inputs.master,
            privileged: false,
            visiting: false,
            home: &inputs.home,
            runtime_dir: &inputs.runtime_dir,
            shell_env_file: &inputs.shell_env_file,
        }));
        // The release before the `/run/secrets` cover: the same inputs, one wall fewer.
        let before: String = today
            .lines()
            .filter(|l| !l.starts_with("tmpfs\t/run/secrets\t"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_ne!(before, today, "the plant took no wall away");
        let stale = |rendered: Option<&str>| {
            why_cover_is_stale(
                "web-main",
                &crate::place::PlaceRecord {
                    launcher: launcher_revision(),
                    walls: rendered.map(|r| crate::place::WallsBorn {
                        rendered: r.to_string(),
                        ..inputs.clone()
                    }),
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            stale(Some(&before)),
            vec!["launcher"],
            "a box started behind older walls reads as current, though a restart would cover more"
        );
        assert_eq!(stale(Some(&today)), Vec::<&str>::new(), "nothing changed");
        assert_eq!(
            stale(None),
            Vec::<&str>::new(),
            "a record from before the field took a side"
        );
    }

    /// A fleet with one repository and a running box of it, `web-main`, as skein would start it now.
    fn started_now(home: &std::path::Path) -> (Name, crate::place::PlaceRecord) {
        let store = crate::state::home::repos_dir(home).join("web/store/data");
        std::fs::create_dir_all(&store).unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://github.com/acme/web.git".into(),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        }])
        .unwrap();
        let name = Name::new("web-main").unwrap();
        std::fs::create_dir_all(std::path::Path::new(&box_root(&name)).join("tree")).unwrap();
        let record = record_of(&BoxSpec::for_box(&name, &mut |_| {}).unwrap());
        (name, record)
    }

    fn record_of(spec: &BoxSpec) -> crate::place::PlaceRecord {
        crate::place::PlaceRecord {
            launcher: launcher_revision(),
            born: Some(spec.born("web-main")),
            ..Default::default()
        }
    }

    /// `$SKEIN_HOME`, the fleet root and the cgroup root, pinned at `home`.
    fn pin(env: &mut crate::testutil::EnvPins, home: &std::path::Path) {
        env.set("SKEIN_HOME", home)
            .set("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(home))
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
    }

    /// **A box skein would start the same way now has nothing to restart for, and each thing that
    /// changed since is named by its own reason and by no other** (SKEIN-1518). The changes are made
    /// where a person makes them, in skein's own records and in the checkout, and the box's record is
    /// the one a start writes.
    ///
    /// What would make it fail: a comparison dropped from `respecified` (its row reads empty); one
    /// field read under two reasons (two keys); or one that reads a change in a thing a restart does
    /// not bring, which the last rows are: the memory limits, applied to running boxes, and a mount
    /// that was taken away.
    #[test]
    fn a_box_is_told_to_restart_for_what_changed_and_for_nothing_else() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        pin(&mut env, &home);
        let (name, record) = started_now(&home);
        let none = Vec::<&str>::new();
        let stale = || why_cover_is_stale("web-main", &record);
        assert_eq!(stale(), none, "nothing changed");

        let set = |change: &dyn Fn(&mut crate::repos::Repo)| {
            let mut repos = load_repos().unwrap();
            change(&mut repos[0]);
            crate::repos::save_repos(&repos).unwrap();
        };
        let before = load_repos().unwrap();
        set(&|r| r.source = "https://github.com/acme/renamed.git".into());
        assert_eq!(stale(), vec!["scope"]);
        set(&|r| {
            r.source = before[0].source.clone();
            r.store = "/elsewhere/repos/web/store/data".into();
        });
        assert_eq!(stale(), vec!["store"]);
        crate::repos::save_repos(&[]).unwrap();
        assert_eq!(stale(), vec!["exposure"], "the repository was removed");
        crate::repos::save_repos(&before).unwrap();
        assert_eq!(stale(), none, "put back as it was");

        // What a person changes elsewhere, on the spec itself.
        let born = record.born.clone().unwrap().spec;
        let now = BoxSpec::now(&name).unwrap();
        let against = |change: &dyn Fn(&mut BoxSpec)| {
            let mut now = now.clone();
            change(&mut now);
            respecified(&born, &now)
        };
        let shared = home.join("beside");
        std::fs::create_dir_all(&shared).unwrap();
        let shared = shared.to_string_lossy().into_owned();
        // Outside skein's home, so not already covered through it.
        let outside = crate::testutil::tempdir();
        let outside = outside.to_string_lossy().into_owned();
        assert_eq!(against(&|_| {}), none);
        assert_eq!(against(&|n| n.privileged = true), vec!["workshop"]);
        assert_eq!(against(&|n| n.telemetry = !n.telemetry), vec!["telemetry"]);
        assert_eq!(
            against(&|n| n.mounts += &format!("{outside}\n")),
            vec!["mounts"]
        );
        assert_eq!(against(&|n| n.master = "/m".into()), vec!["store"]);
        assert_eq!(against(&|n| n.state = "/moved".into()), vec!["moved"]);
        assert_eq!(
            against(&|n| n.boxes_cgroup = "user.slice/boxes".into()),
            vec!["cgroup"]
        );
        assert_eq!(
            against(&|n| {
                n.versions.insert("claude".into(), "claude@9.9.9".into());
            }),
            vec!["agent-cli"]
        );
        assert_eq!(
            against(&|n| {
                n.versions.insert("rust".into(), "1.99.0-x".into());
            }),
            vec!["rust-toolchain"]
        );
        let on = |at: &str| BoxSpec {
            gh_broker: at.into(),
            ..born.clone()
        };
        assert_eq!(
            respecified(&on("1 /d"), &on("2 /d")),
            vec!["broker-address"]
        );

        // Nothing a restart would bring.
        assert_eq!(
            against(&|n| {
                n.limits = "max=1g".into();
                n.fleet_limits = "skein=1g/1g".into();
            }),
            none,
            "a memory limit is applied to a running box"
        );
        assert_eq!(against(&|n| n.mounts += &format!("{shared}\n")), none);
        assert_eq!(against(&|n| n.mounts += "/nonexistent/skein-test\n"), none);
        let wider = BoxSpec {
            mounts: format!("{}{outside}\n", born.mounts),
            ..born.clone()
        };
        assert_eq!(respecified(&wider, &now), none, "a mount was taken away");
        assert_eq!(respecified(&on("1 /d"), &on("")), none, "no broker runs");
        assert_eq!(
            against(&|n| n.home = "/root".into()),
            none,
            "another user asks"
        );
        assert_eq!(
            against(&|n| n.brokered = true),
            none,
            "the switch is `gh-broker`'s, against the route the start took"
        );
        // One directory by two ways to it.
        let link = home.join("way");
        std::os::unix::fs::symlink(&born.store, &link).unwrap();
        assert_eq!(
            against(&|n| n.store = link.to_string_lossy().into_owned()),
            none
        );
    }

    /// **A box whose project gains a kind is not asked to restart, and its next start gives it that
    /// kind's caches** (SKEIN-1518): an agent adding a `package.json` is ordinary work.
    ///
    /// What would make it fail: `kinds` given a reason in `respecified` (the box reads stale), or
    /// left out of what a start is given (the next start has no npm cache).
    #[test]
    fn a_box_whose_project_gains_a_kind_is_current_and_its_next_start_has_the_caches() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        pin(&mut env, &home);
        let (name, record) = started_now(&home);
        let sets_npm_cache = |record: &crate::place::PlaceRecord| {
            let born = record.born.as_ref().unwrap();
            born.environment.contains_key("npm_config_cache")
        };
        assert!(!sets_npm_cache(&record), "it had the kind already");
        let tree = std::path::Path::new(&box_root(&name)).join("tree");
        std::fs::write(tree.join("package.json"), "{}").unwrap();
        assert_eq!(why_cover_is_stale("web-main", &record), Vec::<&str>::new());

        let next = BoxSpec::for_box(&name, &mut |_| {}).unwrap();
        let start = next.render(&name, "skein-shell", "exec bash -l");
        assert!(start.contains(" SKEIN_BOX_KINDS='node' "), "{start}");
        let restarted = record_of(&next);
        assert!(sets_npm_cache(&restarted));
        assert_eq!(
            why_cover_is_stale("web-main", &restarted),
            Vec::<&str>::new()
        );
    }

    /// **What skein's own code makes of a box's start is compared too, and reads as the last
    /// update** (SKEIN-1518): the walls, each name the session sets with its value, and the names a
    /// box inherits. A session name was once in the launcher's text and so in its revision; since it
    /// is Rust's, nothing noticed one changing.
    ///
    /// Each plant is a record of a skein that set something else. What would make it fail:
    /// `remade` not comparing that part, or comparing it against the record's own (it always
    /// matches).
    #[test]
    fn a_box_started_by_code_that_set_other_things_reads_as_needing_a_restart() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        pin(&mut env, &home);
        let (_, record) = started_now(&home);
        let by = |change: &dyn Fn(&mut crate::place::BornAs)| {
            let mut record = record.clone();
            change(record.born.as_mut().unwrap());
            why_cover_is_stale("web-main", &record)
        };
        let none = Vec::<&str>::new();
        assert_eq!(by(&|_| {}), none);
        let born = record.born.as_ref().unwrap();
        for name in ["DISABLE_UPDATES", "NPM_CONFIG_PREFIX", "SKEIN_STATE"] {
            assert!(born.environment.contains_key(name), "{name} is not set");
            assert_eq!(
                by(&|b| {
                    b.environment.remove(name);
                }),
                vec!["launcher"],
                "a start now sets {name}, which this box has not"
            );
        }
        assert_eq!(
            by(&|b| {
                b.environment
                    .insert("PLAYWRIGHT_BROWSERS_PATH".into(), "/other".into());
            }),
            vec!["launcher"]
        );
        assert_eq!(
            by(&|b| {
                b.environment.insert("GONE_NOW".into(), "1".into());
            }),
            vec!["launcher"]
        );
        assert_eq!(
            by(&|b| b.walls = b.walls.lines().skip(1).map(|l| format!("{l}\n")).collect()),
            vec!["launcher"]
        );
        assert_eq!(
            by(&|b| b.spec.inherits.push("GONE_NOW".into())),
            vec!["launcher"]
        );
        // A name the box was not let inherit: news to it only where a start has a value for it.
        let mut without = born.clone();
        without.spec.inherits.retain(|n| n != "HTTPS_PROXY");
        assert!(remade("web-main", &without, &|n| n == "HTTPS_PROXY"));
        assert!(!remade("web-main", &without, &|_| false));
    }

    /// **A box started before the spec was kept is neither asked to restart for that, nor called
    /// current when what its record does keep has changed** (SKEIN-1518).
    ///
    /// What would make it fail: a record with no spec read as stale (every box running at the
    /// upgrade would ask at once), or as current whatever changed (the `store` and `launcher` rows).
    ///
    /// **When a name or value in `place::SESSION_NAMES`, `place::INHERITED_ENV` or the identity
    /// changes, the first assertion fails, and should**: such a box was started without the change,
    /// so it now reads `launcher`. Say so here in place of the empty answer; do not move the
    /// constant.
    #[test]
    fn a_box_started_before_the_spec_was_kept_is_held_to_what_its_record_says() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        pin(&mut env, &home);
        let (_, record) = started_now(&home);
        let born = record.born.clone().unwrap();
        let spec = &born.spec;
        // As the skein before this one wrote it.
        let old = crate::place::PlaceRecord {
            born: None,
            scoped: Some(true),
            exposure: Some("covered".into()),
            telemetry: Some(spec.telemetry),
            versions: Some(spec.versions.clone()),
            walls: Some(crate::place::WallsBorn {
                fleet_root: spec.fleet_root.clone(),
                root: spec.root.clone(),
                state: spec.state.clone(),
                mounts: spec.mounts.clone(),
                store: spec.store.clone(),
                master: spec.master.clone(),
                privileged: false,
                visiting: false,
                home: spec.home.clone(),
                runtime_dir: spec.runtime_dir.clone(),
                shell_env_file: spec.shell_env_file.clone(),
                rendered: born.walls.clone(),
            }),
            ..record.clone()
        };
        let stale = |record: &crate::place::PlaceRecord| why_cover_is_stale("web-main", record);
        assert_eq!(set_in_every_shape_of_box(), SET_BEFORE_THE_SPEC_WAS_KEPT);
        assert_eq!(stale(&old), Vec::<&str>::new());

        let mut elsewhere = old.clone();
        elsewhere.walls.as_mut().unwrap().store = "/elsewhere".into();
        assert_eq!(stale(&elsewhere)[..], ["launcher", "store"]);
        let mut moved = old.clone();
        moved.walls.as_mut().unwrap().rendered = "tmpfs\t/boxes\t/boxes\n".into();
        assert_eq!(stale(&moved), vec!["launcher"]);
        // An adopted session: no start made it, so nothing about it is known.
        let adopted = crate::place::PlaceRecord::default();
        assert_eq!(stale(&adopted), vec!["launcher"]);

        // And it is read off disk as it was written, by a skein that had no such field.
        let mut json = serde_json::to_value(&old).unwrap();
        json.as_object_mut().unwrap().remove("born");
        let read: crate::place::PlaceRecord = serde_json::from_value(json).unwrap();
        assert!(read.born.is_none());
        assert_eq!(stale(&read), Vec::<&str>::new());
    }

    /// **A box is behind on its agent's tools when the session it runs now was started with others**
    /// (SKEIN-2165), by the launch record that the plugin's own `box-launch.sh` writes at each start of
    /// one, from the file the install lays beside it.
    ///
    /// What would make it fail: the record without what was installed, or read for a session that has
    /// ended or that said nothing of it, as one from before does; or the tools counted among what only
    /// the whole box's start settles.
    #[test]
    fn a_session_started_with_older_tools_is_said_until_it_is_started_again() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let fleet = dir.join(".box-script/fleet");
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", dir.join("home"))
            .set("SKEIN_FLEET_ROOT", &fleet)
            .unset("SKEIN_BOX_PLUGIN");
        for (at, body) in crate::probes::plugin_install_under(&fleet.to_string_lossy()) {
            std::fs::create_dir_all(std::path::Path::new(&at).parent().unwrap()).unwrap();
            std::fs::write(at, body).unwrap();
        }
        std::fs::create_dir_all(crate::reports::box_reports_dir("thing-x")).unwrap();
        let store = dir.join("store");
        std::fs::create_dir_all(store.join("skein")).unwrap();
        let claude = dir.join(".box-script/project/.claude");
        std::fs::create_dir_all(&claude).unwrap();
        std::os::unix::fs::symlink(store.join("skein"), claude.join("skein")).unwrap();
        let probe = fleet.join(".skein/plugin-turn-state/probe");
        let says = |args: &[&str]| {
            let ran = crate::testutil::box_shell(&dir)
                .arg(probe.join("box-launch.sh"))
                .args(args)
                .env("SKEIN_BOX", "thing-x")
                .status();
            assert!(ran.unwrap().success());
            let stale = why_cover_is_stale("thing-x", &crate::place::PlaceRecord::default());
            assert!(!only_a_whole_start(stale.clone()).contains(&"plugin"));
            stale.contains(&"plugin")
        };
        let record = crate::reports::report("thing-x", crate::reports::LAUNCH);
        assert!(!says(&["started", "claude"]), "this build's own");
        let said = std::fs::read_to_string(&record).unwrap();
        assert!(
            said.contains(&crate::probes::session_parts_revision()),
            "{said}"
        );

        let parts = probe.join(crate::probes::SESSION_PARTS);
        std::fs::write(&parts, "0123456789abcdef\n").unwrap();
        assert!(says(&["started", "claude"]), "another build's");
        assert!(!says(&["exited", "claude", "0"]), "it has ended");
        std::fs::remove_file(&parts).unwrap();
        assert!(!says(&["started", "claude"]), "it did not say");
    }

    /// **No credential is in a box's placement record** (SKEIN-1518): the names a box
    /// inherits that carry a credential have planted values, the repository's address holds one, the box has a broker key, and skein's
    /// home holds an API token; the record on disk names the variables and holds none of the values.
    ///
    /// What would make it fail: a spec that keeps an inherited value, the broker's key rather than
    /// the directory it is in, or a repository's address as it was registered.
    #[test]
    fn a_boxs_placement_record_names_credentials_and_holds_none() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        pin(&mut env, &home);
        const CANARY: &str = "skein-test-canary";
        env.set("GH_TOKEN", CANARY)
            .set("ANTHROPIC_API_KEY", CANARY)
            .set("OPENAI_API_KEY", CANARY)
            .set("MCP_SENTINEL_TOKEN_NAME", CANARY)
            .set("MCP_GATEWAY_URL", format!("http://{CANARY}@127.0.0.1:1"))
            .set("HTTPS_PROXY", format!("http://me:{CANARY}@127.0.0.1:2"))
            .set("PROXY_CA_CERT_B64", CANARY)
            .set("SSH_AUTH_SOCK_GATEWAY", CANARY);
        let (name, _) = started_now(&home);
        let mut repos = load_repos().unwrap();
        repos[0].source = format!("https://me:{CANARY}@github.com/acme/web.git");
        crate::repos::save_repos(&repos).unwrap();
        let private = crate::state::home::private(&home);
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(private.join("api-token"), CANARY).unwrap();
        let written = |spec: &BoxSpec| {
            record_place(&name, &record_of(spec)).unwrap();
            let at = crate::state::places::record(&home, &name);
            std::fs::read_to_string(at).unwrap()
        };
        let direct = written(&BoxSpec::for_box(&name, &mut |_| {}).unwrap());
        assert!(direct.contains("\"GH_TOKEN\""), "{direct}");
        assert!(!direct.contains(CANARY), "{direct}");

        crate::ghbroker::set_for(&home, &name, true).unwrap();
        let listen = crate::ghbroker::listen_path(&home);
        std::fs::create_dir_all(listen.parent().unwrap()).unwrap();
        std::fs::write(&listen, format!("4321 {}\n", std::process::id())).unwrap();
        let spec = BoxSpec::for_box(&name, &mut |_| {}).unwrap();
        assert!(spec.gh_broker.starts_with("4321 "), "{:?}", spec.gh_broker);
        let key = crate::ghbroker::book::box_key(&home, &name).unwrap();
        let brokered = written(&spec);
        assert!(!brokered.contains(CANARY), "{brokered}");
        assert!(!key.is_empty() && !brokered.contains(key.expose()));
    }

    /// **Asking whether a box needs a restart makes nothing**, though the board asks it of every
    /// running box on every tick. What would make it fail: the comparison going through
    /// [`gh_broker`], which makes the box's key.
    #[test]
    fn asking_whether_a_box_needs_a_restart_makes_no_broker_key() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        pin(&mut env, &home);
        let (name, record) = started_now(&home);
        crate::ghbroker::set_for(&home, &name, true).unwrap();
        let listen = crate::ghbroker::listen_path(&home);
        std::fs::create_dir_all(listen.parent().unwrap()).unwrap();
        std::fs::write(&listen, format!("4321 {}\n", std::process::id())).unwrap();
        fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
            let mut all: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .flatten()
                .flat_map(|e| match e.file_type().unwrap().is_dir() {
                    true => files(&e.path()),
                    false => vec![e.path()],
                })
                .collect();
            all.sort();
            all
        }
        let before = files(&home);
        assert_eq!(why_cover_is_stale("web-main", &record), vec!["gh-broker"]);
        assert_eq!(files(&home), before, "asking wrote in skein's home");
        assert!(!gh_broker(&name).is_empty());
        assert_ne!(
            files(&home),
            before,
            "a start makes the key, so the check above can fail"
        );
    }

    /// **Every reason has the same words on the page and in `skein doctor`.** The page's table is
    /// read out of its own source, the one place it is. What would make it fail: a key added on one
    /// side, or reworded on one.
    #[test]
    fn every_reason_reads_the_same_on_the_page() {
        let page = include_str!("../../cockpit/src/boxview.mjs");
        let table = page
            .split_once("export const BOX_RESTART_REASONS = {")
            .and_then(|(_, rest)| rest.split_once("\n};"))
            .expect("the page's table")
            .0;
        let mut on_page: Vec<(String, String)> = table
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("//") && !l.is_empty())
            .map(|l| {
                let (key, words) = l.split_once(": ").expect(l);
                (
                    key.trim_matches('"').to_string(),
                    serde_json::from_str(words.trim_end_matches(',')).expect(l),
                )
            })
            // A box at Claude's sign-in screen, and one restarted from its repo's page after its
            // caches changed: both are what the page knows, and no box's `stale`.
            .filter(|(k, _)| k != "login" && k != "caches")
            .collect();
        let mut here: Vec<(String, String)> = RESTART_REASONS
            .iter()
            .map(|(k, w)| (k.to_string(), w.to_string()))
            .collect();
        on_page.sort();
        here.sort();
        assert_eq!(on_page, here);
        let said = |keys: &[&str]| {
            restart_reasons_said(&keys.iter().map(|k| k.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(
            said(&["scope", "telemetry"]),
            "its GitHub access was changed and before the telemetry setting was changed"
        );
        assert_eq!(said(&[]), "the last update");
        assert_eq!(said(&["launcher", "new-thing"]), "the last update");
    }

    /// **A covered box born with skein's home open to it reads stale for `home`, and only that box
    /// does** (SKEIN-2012). Each record's walls are rendered from its own inputs, so the walls
    /// comparison has nothing to say and `home` is the only reason left to read.
    ///
    /// What would make this fail: dropping the `home` comparison (the old manifest reads current),
    /// comparing against the wrong home or by string equality alone (today's manifest, or one
    /// naming a mount that holds the home, reads `home`), or asking it of the workshop box or of a
    /// box with no manifest (each reads `home`).
    #[test]
    fn a_box_born_with_skeins_home_open_reads_stale_for_a_security_fix() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let home = dir.join("home");
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set("SKEIN_FLEET_ROOT", crate::testutil::fleet_root_beside(&dir));
        let h = home.display().to_string();
        let record = |mounts: String, privileged: bool| {
            let mut walls = crate::place::WallsBorn {
                fleet_root: "/boxes".into(),
                root: "/boxes/web-main".into(),
                state: format!("{h}/boxes/web-main"),
                mounts,
                store: format!("{h}/repos/web/store/data"),
                privileged,
                ..Default::default()
            };
            walls.rendered = render_walls(&cover(&CoverOf {
                name: "web-main",
                fleet_root: &walls.fleet_root,
                root: &walls.root,
                state: &walls.state,
                mounts: &walls.mounts,
                store: &walls.store,
                master: &walls.master,
                privileged: walls.privileged,
                visiting: walls.visiting,
                home: &walls.home,
                runtime_dir: &walls.runtime_dir,
                shell_env_file: &walls.shell_env_file,
            }));
            why_cover_is_stale(
                "web-main",
                &crate::place::PlaceRecord {
                    launcher: launcher_revision(),
                    walls: Some(walls),
                    ..Default::default()
                },
            )
        };
        let old = format!("{h}/repos\n{h}/boxes\n/elsewhere/store\n");
        assert_eq!(
            record(old.clone(), false),
            vec!["home"],
            "a box born with the home open reads current"
        );
        assert_eq!(
            record(format!("{h}\n/elsewhere/store\n"), false),
            Vec::<&str>::new(),
            "a box born with today's manifest reads stale"
        );
        assert_eq!(
            record(format!("{}\n", dir.display()), false),
            Vec::<&str>::new(),
            "a manifest naming a mount that holds the home reads stale"
        );
        assert_eq!(
            record(old, true),
            Vec::<&str>::new(),
            "the workshop box, uncovered by choice, reads stale for a cover it never gets"
        );
        assert_eq!(
            record(String::new(), false),
            Vec::<&str>::new(),
            "a box with no manifest reads `home`, though `exposure` is its reason"
        );
    }

    /// **A kit-only change asks a running box to restart, and nothing else does** (SKEIN-1327).
    /// Kit A is this build's kit with one working line changed; kit B is this build's. A box
    /// provisioned under A, its launcher current, reads stale for `kit` alone; one provisioned
    /// under B reads current; a record from before the field is left alone.
    ///
    /// What would make this fail: dropping the kit comparison from `why_cover_is_stale` (the A row
    /// reads empty), or reading `None` as an answer (the last row reads `kit`).
    #[test]
    fn a_box_provisioned_under_an_older_kit_reads_stale_for_the_kit() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let files = kit_files();
        assert_eq!(files[0].0, "skein-startup.sh");
        let older: Vec<String> = files
            .iter()
            .map(|(name, body)| match name.as_str() {
                "skein-startup.sh" => body.replacen("set -uo pipefail", "set -euo pipefail", 1),
                _ => body.clone(),
            })
            .collect();
        assert_ne!(older[0], files[0].1, "the plant did not change the kit");
        let kit_a = revision_of_all(older.iter().map(String::as_str));
        let kit_b = kit_revision();
        assert_ne!(kit_a, kit_b);
        let born = |kit: Option<&str>| {
            why_cover_is_stale(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: launcher_revision(),
                    kit: kit.map(str::to_string),
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            born(Some(&kit_a)),
            vec!["kit"],
            "a kit-only change went unnoticed"
        );
        assert_eq!(born(Some(&kit_b)), Vec::<&str>::new(), "nothing changed");
        assert_eq!(
            born(None),
            Vec::<&str>::new(),
            "a record from before the field took a side"
        );
    }

    /// **The kit revision covers what the kit runs, not only the script that runs it**: every
    /// helper `skein-startup.sh` names under `$skein_probe` is one the install writes, and a change
    /// to one of them (shared-home.sh, which makes the `~/shared` link) moves the revision, while a
    /// comment added to it does not.
    ///
    /// What would make this fail: hashing the startup script alone (the helper change leaves the
    /// hash alone), or a helper the kit runs that the install no longer writes (its body is empty).
    #[test]
    fn the_kit_revision_covers_every_file_the_kit_runs() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let files = kit_files();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        for expected in [
            "box-self.sh",
            "shared-home.sh",
            "agent-guide.sh",
            "sync-install.sh",
        ] {
            assert!(
                names.contains(&expected),
                "{expected} is not in the kit revision: {names:?}"
            );
        }
        for (name, body) in &files {
            assert!(
                !body.is_empty(),
                "the kit runs {name}, and the install writes no such file"
            );
        }
        let with = |edit: &dyn Fn(&str) -> String| {
            revision_of_all(
                files
                    .iter()
                    .map(|(n, b)| {
                        if n == "shared-home.sh" {
                            edit(b)
                        } else {
                            b.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .iter()
                    .map(String::as_str),
            )
        };
        assert_eq!(with(&|b| b.to_string()), kit_revision());
        assert_ne!(with(&|b| format!("{b}\nexit 0\n")), kit_revision());
        assert_eq!(with(&|b| format!("{b}\n# a note\n")), kit_revision());
    }

    /// **Each stale decision is named by its own reason** (SKEIN-1326), because the cockpit says
    /// which before it restarts a whole box. Same name as the test above uses.
    ///
    /// What would make this fail: collapsing the reasons back to one (a box stale only for its
    /// scope would then read "launcher", or nothing), or dropping a comparison.
    #[test]
    fn every_stale_decision_is_named_by_its_own_reason() {
        // Pinned: the comparisons read `repos.json` and the box's checkout.
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home).set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let record = |launcher: &str| crate::place::PlaceRecord {
            launcher: launcher.to_string(),
            ..Default::default()
        };
        let current = launcher_revision();
        let named = |launcher: &str| why_cover_is_stale("no-such-repo-box", &record(launcher));
        assert_eq!(
            named(&current),
            Vec::<&str>::new(),
            "a current box has a reason to restart"
        );
        assert_eq!(named("0000000000000000"), vec!["launcher"]);
        assert_eq!(
            named(""),
            vec!["launcher"],
            "a silent record was read as current"
        );

        // SKEIN-1331: scope, exposure and telemetry, each against what this fixture's
        // configuration says now — scoped (every box is, SKEIN-1643), uncovered (no repository
        // matches the name), and no telemetry plugin. What would make these fail:
        // dropping a comparison (its row reads empty), comparing with the wrong decision (its row
        // reads another key), or reading `None` as an answer (the first row is not empty).
        let decided = |scoped, exposure: Option<&str>, telemetry| {
            why_cover_is_stale(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: current.clone(),
                    scoped,
                    exposure: exposure.map(str::to_string),
                    telemetry,
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            decided(None, None, None),
            Vec::<&str>::new(),
            "a launcher too old to say what it decided took a side"
        );
        assert_eq!(
            decided(Some(true), Some("uncovered"), Some(false)),
            Vec::<&str>::new(),
            "a box started with what skein would decide now has a reason to restart"
        );
        // Born at fleet scope, before it was removed: restarting is what scopes it.
        assert_eq!(decided(Some(false), None, None), vec!["scope"]);
        assert_eq!(decided(None, Some("covered"), None), vec!["exposure"]);
        assert_eq!(decided(None, Some("workshop"), None), vec!["workshop"]);
        assert_eq!(decided(None, None, Some(true)), vec!["telemetry"]);
        assert_eq!(
            decided(Some(false), Some("workshop"), Some(true)),
            vec!["scope", "workshop", "telemetry"]
        );

        // SKEIN-2024: the GitHub broker switch turned on after the box's launcher took the direct
        // route, the case of SKEIN-2024, and then the launcher's route matching it. What would make
        // these fail: dropping the comparison (the first reads empty), or comparing the switch with
        // anything but the route the launcher left (the second reads `gh-broker`).
        let box_name = crate::util::Name::new("no-such-repo-box").unwrap();
        crate::ghbroker::set_for(&home, &box_name, true).unwrap();
        let route = crate::state::boxes::gh_broker_route(&home, "no-such-repo-box");
        std::fs::create_dir_all(route.parent().unwrap()).unwrap();
        std::fs::write(&route, "direct\n").unwrap();
        // With no broker running, a restart would take the direct route again, so it is not a
        // reason to restart (the board says why as `gh_broker` instead); with one, it is.
        assert_eq!(decided(None, None, None), Vec::<&str>::new());
        let listen = crate::ghbroker::listen_path(&home);
        std::fs::create_dir_all(listen.parent().unwrap()).unwrap();
        std::fs::write(&listen, format!("4321 {}\n", std::process::id())).unwrap();
        assert_eq!(decided(None, None, None), vec!["gh-broker"]);
        std::fs::write(&route, "broker\n").unwrap();
        assert_eq!(decided(None, None, None), Vec::<&str>::new());
        crate::ghbroker::set_for(&home, &box_name, false).unwrap();
        std::fs::remove_file(&route).unwrap();
        std::fs::remove_file(&listen).unwrap();

        // SKEIN-1372: the versions it was born with, against a fleet with nothing rolled out. What
        // would make these fail: dropping the versions comparison (the second row reads empty), or
        // reading `None` as an answer (the first row is not empty).
        let born = |versions: Option<&[(&str, &str)]>| {
            why_cover_is_stale(
                "no-such-repo-box",
                &crate::place::PlaceRecord {
                    launcher: current.clone(),
                    versions: versions.map(|v| {
                        v.iter()
                            .map(|(k, e)| (k.to_string(), e.to_string()))
                            .collect()
                    }),
                    ..Default::default()
                },
            )
        };
        assert_eq!(born(None), Vec::<&str>::new());
        assert_eq!(born(Some(&[])), Vec::<&str>::new());
        assert_eq!(born(Some(&[("claude", "claude@1.0.0")])), vec!["agent-cli"]);
        assert_eq!(
            born(Some(&[("rust", "1.97.0-x86_64-unknown-linux-gnu")])),
            vec!["rust-toolchain"]
        );
    }

    /// **A box that came up uncovered is marked for a restart by the board's own read once its
    /// repository is registered again** (SKEIN-1827). `uncovered_box` tells a person to register the
    /// repository and restart; this is skein noticing the first half without being asked. The board
    /// asks [`why_cover_is_stale`] of every running box on every refresh (`src/board.rs`, its
    /// `cover`), so the registration turns the box's row to `older` with `exposure`, which the
    /// cockpit words as "its repository was added or removed" beside its Restart.
    ///
    /// What would make this fail: `why_cover_is_stale` not comparing the exposure a box was born
    /// with against [`box_exposure`] now (the second assertion reads empty), or reading the
    /// registration from anything but `repos.json` as it stands (the same).
    #[test]
    fn an_uncovered_box_is_marked_for_restart_once_its_repository_is_registered_again() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        let born_uncovered = crate::place::PlaceRecord {
            launcher: launcher_revision(),
            exposure: Some("uncovered".into()),
            ..Default::default()
        };
        assert_eq!(
            why_cover_is_stale("web-main", &born_uncovered),
            Vec::<&str>::new(),
            "a box still matching no repository was asked to restart, so the mark below means nothing"
        );
        let store = home.join("store");
        std::fs::create_dir_all(&store).unwrap();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://example.invalid/web.git".into(),
            store: store.to_string_lossy().into_owned(),
            ..Default::default()
        }])
        .unwrap();
        assert_eq!(
            why_cover_is_stale("web-main", &born_uncovered),
            vec!["exposure"],
            "the repository was registered again and the board's read did not notice"
        );
    }

    /// **Whether a box is behind the signal wall is what the launcher left in its host state, or
    /// nothing** (SKEIN-1901; SKEIN-1518, slice 5): the `SKEIN_SIGNALS` line and its parser are
    /// gone, and `signals.state` in [`crate::state::boxes::of_box`] is the one answer.
    ///
    /// What would make this fail: [`signals_said`] reading the box's root, which the box writes
    /// (the planted `scoped` there is then what it says), an empty file read as an answer, or the
    /// reason after `unscoped` lost.
    #[test]
    fn whether_a_box_is_behind_the_signal_wall_is_what_the_launcher_left_in_host_state() {
        let _g = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let fleet = crate::testutil::tempdir();
        let mut pins = crate::testutil::env_pins();
        pins.set("SKEIN_HOME", home.as_ref() as &std::path::Path)
            .set("SKEIN_FLEET_ROOT", fleet.as_ref() as &std::path::Path);
        let name = Name::new("web-main").unwrap();
        let root = std::path::PathBuf::from(box_root(&name));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("signals.state"), "scoped\n").unwrap();
        assert_eq!(
            signals_said(&name),
            None,
            "a box with nothing in its host state was read as having said something"
        );
        let state = crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str());
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("signals.state"), "\n").unwrap();
        assert_eq!(signals_said(&name), None, "an empty answer was read as one");
        std::fs::write(state.join("signals.state"), "unscoped no-skein\n").unwrap();
        assert_eq!(signals_said(&name).as_deref(), Some("unscoped no-skein"));
    }

    /// Why a box's signals are not walled in, from the word the launcher left.
    #[test]
    fn the_reason_a_box_is_unscoped_is_the_word_after_unscoped() {
        assert_eq!(signals_unscoped("unscoped no-skein"), Some("no-skein"));
        assert_eq!(signals_unscoped("unscoped"), Some("reason not recorded"));
        assert_eq!(signals_unscoped("scoped"), None);
        assert_eq!(signals_unscoped("workshop"), None);
        assert_eq!(signals_unscoped(""), None);
    }

    /// The host's reading of it, and the direction that must never be guessed.
    #[test]
    fn a_box_that_did_not_say_what_bounds_it_is_not_taken_to_be_bounded() {
        assert!(is_capped("capped max=1G,high=800M"));
        for silent in [
            "",
            "uncapped no-limit-computed",
            "uncapped no-cgroup-delegation",
        ] {
            assert!(
                !is_capped(silent),
                "{silent:?} was read as a box with a ceiling"
            );
        }
    }
}
