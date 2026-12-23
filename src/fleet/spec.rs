//! A box as a value: everything skein decides about one box's start, decided once, in Rust, and
//! rendered to the command that runs `box-session.sh` (SKEIN-1518, `docs/designs/box-spec.md`).
//!
//! **Slice 1 of that plan.** The spec carries every input the launcher is handed, and it owns one
//! decision outright: what the box is born as — its cover ([`Exposure`]), its GitHub scope, its
//! telemetry setting, and the sentence a box that is uncovered says at start. The launcher used to
//! decide those itself and print them back as `SKEIN_EXPOSURE`, `SKEIN_SCOPE`, `SKEIN_TELEMETRY`
//! and `SKEIN_NOTICE` lines that skein parsed out of its stdout. Each was a pure function of what
//! skein had just handed it, so the round trip only added a channel: the launch's stdout also
//! carries whatever the box's own login profile prints, and a forged `SKEIN_NOTICE` line was one a
//! person read as skein's (SKEIN-1498). Now the placement record and the notice are read off the
//! spec, and the launcher is told the sentence rather than choosing it.
//!
//! The mount cover is the spec's too since slice 8 ([`BoxSpec::walls`], `fleet::walls`), decided
//! from `privileged` and `mounts`, the same two values [`BoxSpec::exposure`] reads, so what the
//! spec says the cover is and the walls the start applies are one value's.

use super::*;
use crate::place::{BROKERED_REMOVES, INHERITED_ENV, VISITING_REMOVES};

/// Everything one box's start is given, decided before the launcher runs.
///
/// Fields are the launcher's inputs in skein's own types; [`BoxSpec::render`] is the one place
/// they become the shell words `box-session.sh` reads. `Default` is a spec with nothing in it,
/// which a test fills in field by field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoxSpec {
    /// The skein that runs the start, `skein box-start --launch`, in front of the launcher
    /// ([`super::boxstart::box_start_bin`]).
    pub start_bin: String,
    /// The workshop box: exempt from the mount cover by a switch somebody threw. Already `false`
    /// for a visiting box, which is never the workshop box whatever the switch says.
    pub privileged: bool,
    /// A box running another machine's job (SKEIN-1742): no login, no keys, no gateways.
    pub visiting: bool,
    /// The host mounts the launcher covers, one per line ([`mount_manifest`]). Empty when skein
    /// could not name this box's repository, which is what leaves a box uncovered.
    pub mounts: String,
    /// This box's repository store, bound back through the cover. Empty with no repository.
    pub store: String,
    /// The master copy of a repo that lives only on this machine (SKEIN-1660), else empty.
    pub master: String,
    /// Whether Claude Code's built-in telemetry plugin may run in this box (SKEIN-1225).
    pub telemetry: bool,
    /// The repository this box may write on GitHub, `owner/name`, or empty.
    pub repo: String,
    /// The sandbox this box lives in, for sentences about it.
    pub fleet_name: String,
    /// The depot entries this box is given, by key: each agent CLI and its Rust toolchains
    /// (SKEIN-1372), only ones the depot holds in a shape a box can be given
    /// (`versions::wanted_versions`). The launcher binds what this names, and the placement record
    /// keeps it (slice 4): the launcher no longer reports what it bound.
    pub versions: std::collections::BTreeMap<String, String>,
    /// The kinds of project the repo is, when they can be told (SKEIN-1373).
    pub kinds: Option<String>,
    /// The repo tools area this box gets, by repo id ([`tools_area_id`]): its repo's, or a visiting
    /// box's repo's. Empty for a box with no area.
    pub tools: String,
    /// `$SKEIN_FLEET_ROOT`, which every box's root and the fleet's `.skein` are under.
    pub fleet_root: String,
    /// The sandbox user's `HOME`, the sandbox's runtime directory and its shell-environment file:
    /// where the walls put the peer network, the `/run` cover and the `.sh` cover (slice 8b).
    pub home: String,
    pub runtime_dir: String,
    pub shell_env_file: String,
    /// The box's own root, pidfile and host state directory.
    pub root: String,
    pub pidfile: String,
    pub state: String,
    /// The box's cgroup ceiling, the fleet's shared ceilings, and its guarantees.
    pub limits: String,
    pub fleet_limits: String,
    pub guarantees: String,
    /// The cgroup tree every write the launcher makes is under (SKEIN-1842).
    pub cgroup_root: String,
    /// The boxes' cgroup below it (`fleet::boxes_cgroup_rel`, SKEIN-2020).
    pub boxes_cgroup: String,
    /// Where this box's agent keeps its model scratch: the sandbox user's `HOME` joined to
    /// [`MODEL_SCRATCH`], or empty when there is no `HOME` to join it to. See
    /// [`BoxSpec::identity_env`].
    pub model_scratch: String,
    /// The names this box inherits from the environment of whatever starts it ([`inherits`]);
    /// everything else is removed in front of the launcher. Empty, as in `Default`, inherits
    /// nothing.
    pub inherits: Vec<&'static str>,
    /// The GitHub broker this box goes through (SKEIN-2002), as `<port> <broker dir>`, or empty
    /// when the fleet has started none ([`gh_broker`]). The launcher reads the box's key and the CA from the
    /// directory, outside the box, so neither is on this command line.
    pub gh_broker: String,
}

/// [`BoxSpec::gh_broker`] for `name`, a box whose switch is on (`ghbroker::on_for`): the broker the
/// server started (`ghbroker::configured`, whose server is alive, `ghbroker::running`, whether or
/// not it answers this second), with the box's key made if it had none. Empty when the switch is
/// off. Empty too when the switch is on and no broker is running or the key cannot be made: the
/// launcher then takes the direct route and the box is placed its own token
/// (`ghbroker::places_placeholders`, SKEIN-2024).
pub fn gh_broker(name: &Name) -> String {
    let home = crate::config::skein_home();
    if !crate::ghbroker::on_for(&home, name.as_str()) {
        return String::new();
    }
    match crate::ghbroker::configured(&home) {
        // A listen file whose server is gone is no broker (SKEIN-2024): the box is started on the
        // direct route with its own token, and its row says why, rather than given a route to a
        // port nothing serves and placeholders nothing swaps.
        Some(at)
            if crate::ghbroker::running(&home)
                && crate::ghbroker::book::box_key(&home, name).is_ok() =>
        {
            format!(
                "{} {}",
                at.port,
                crate::ghbroker::book::dir(&home).display()
            )
        }
        _ => String::new(),
    }
}

/// The names a box inherits: [`INHERITED_ENV`], less [`VISITING_REMOVES`] for a visiting box, and
/// less [`BROKERED_REMOVES`] for a box that goes through the GitHub broker.
pub fn inherits(visiting: bool, brokered: bool) -> Vec<&'static str> {
    INHERITED_ENV
        .iter()
        .copied()
        .filter(|n| !(visiting && VISITING_REMOVES.contains(n)))
        .filter(|n| !(brokered && BROKERED_REMOVES.contains(n)))
        .collect()
}

/// What a box was born as, which the placement record keeps and "restart to apply" compares
/// against what a start would decide now ([`why_cover_is_stale`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BornAs {
    pub scoped: bool,
    pub exposure: Exposure,
    pub telemetry: bool,
    /// The depot entries it was given ([`BoxSpec::versions`]).
    pub versions: std::collections::BTreeMap<String, String>,
    /// The walls it was given, with what they were decided from ([`BoxSpec::walls`]).
    pub walls: crate::place::WallsBorn,
}

/// **Which repo's tools area a box with this store gets** (SKEIN-1431; decided here since
/// SKEIN-1518, slice 9, where the launcher used to read it back out of `SKEIN_BOX_STORE`): the
/// `<id>` of a managed store, `<anything>/repos/<id>/store/data`, the shape
/// `store/shared-home` is read from too. Empty for any other store, which is one kept elsewhere by
/// the old `skein add --store`: it names no repo id any box shares, so its boxes get no area and keep
/// their own tools and caches. A path with an empty, `.` or `..` component names nothing.
pub fn tools_area_id(store: &str) -> String {
    let Some(rest) = store.strip_prefix('/') else {
        return String::new();
    };
    let parts: Vec<&str> = rest.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
    {
        return String::new();
    }
    match parts.as_slice() {
        [above @ .., "repos", id, "store", "data"] if !above.is_empty() => id.to_string(),
        _ => String::new(),
    }
}

impl BoxSpec {
    /// The spec skein would start `name` with now. What [`mount_manifest`] has to say about the
    /// box's cover goes to `tell`.
    pub fn for_box(name: &Name, tell: &mut dyn FnMut(&str)) -> BoxSpec {
        let visiting = crate::repos::visiting::for_box(name);
        // By either record: one that cannot be read does not make another machine's box this one's.
        let is_visiting = visiting.is_some()
            || crate::place::shared_record(name)
                .is_some_and(|r| r.purpose == crate::place::Purpose::Visiting);
        let gh_broker = gh_broker(name);
        let brokered = crate::ghbroker::on_for(&crate::config::skein_home(), name.as_str());
        let inherits = inherits(is_visiting, brokered);
        // A per-box size that does not parse is never handed over (`box_limits`); the start says
        // so rather than starting the box on a ceiling nobody chose without a word (SKEIN-1942).
        if let Some(why) = super::limits::box_limits_problem() {
            tell(&format!(
                "{why} {name} starts with skein's own share until it is fixed."
            ));
        }
        let store = repo_for_box(name).map(|r| r.store).unwrap_or_default();
        BoxSpec {
            start_bin: super::boxstart::box_start_bin(),
            // The launcher's own rule, made here: a visiting box is never the workshop box.
            privileged: !is_visiting && box_is_privileged(name),
            visiting: is_visiting,
            mounts: mount_manifest(name, tell),
            tools: Some(tools_area_id(&store))
                .filter(|id| !id.is_empty())
                .or_else(|| visiting.as_ref().map(|v| v.repo_id.clone()))
                .unwrap_or_default(),
            store,
            master: crate::repos::box_master_copy(name),
            telemetry: crate::config::telemetry_plugin_allowed(),
            repo: crate::gitgate::box_repo_slug(name),
            fleet_name: crate::place::fleet_sandbox(),
            versions: super::versions::wanted_versions(name),
            kinds: box_kinds(name).map(|k| k.join(" ")),
            fleet_root: fleet_root(),
            home: std::env::var("HOME").unwrap_or_default(),
            runtime_dir: runtime_dir(),
            shell_env_file: shell_env_file(),
            root: box_root(name),
            pidfile: box_pidfile(name),
            state: crate::state::boxes::of_box(&crate::config::skein_home(), name.as_str())
                .display()
                .to_string(),
            limits: box_limits(),
            fleet_limits: fleet_limits(),
            guarantees: fleet_guarantees(),
            cgroup_root: crate::util::cgroup_root(),
            boxes_cgroup: super::boxes_cgroup_rel(),
            model_scratch: scratch_under(std::env::var("HOME").ok().as_deref()),
            inherits,
            gh_broker,
        }
    }

    /// **Who this box is, for everything that runs inside it** (slice 2): the five names the
    /// launcher used to export just before `exec bwrap`, decided here and handed to it on its own
    /// command line. Every one was already known to skein — the box's name, its host state
    /// directory, and the scratch path — so the launcher was only spelling skein's answers back.
    ///
    /// * `SKEIN_BOX`: the box's name. The probes record their signals under it; `SANDBOX_VM_ID`
    ///   names the sandbox, which every box in it shares, so a board reading that found nothing
    ///   and called every box stale.
    /// * `SANDBOX_VM_ID`: the same name (SKEIN-329, the owner's option A of 2026-12-14), for hooks
    ///   skein did not write that still spell the box `vmid="${SANDBOX_VM_ID:-$(hostname)}"` and
    ///   shard their files by it: with the sandbox's value every box wrote one fused file
    ///   (docs/delivery.md section 4.1b). The sandbox's own value is not on the inherited list,
    ///   so nothing in a box sees it. The hostname is left alone.
    /// * `SKEIN_STATE`: the host state directory, bound read-only into the box, which is what
    ///   makes a message skein puts in its `inbox` one no box can have written (docs/decisions/a-box-is-covered-not-enumerated.md,
    ///   R10).
    /// * `SKEIN_IN_BOX`: that this is a box at all, for `apiauth::off_switch_refused`, which
    ///   refuses `$SKEIN_NO_API_AUTH` to a `skein-server` started in one (SKEIN-1086).
    /// * `CLAUDE_CODE_TMPDIR`: the agent's model scratch, so the CLI does not derive one under a
    ///   `/tmp` it refuses when something else got there first ([`MODEL_SCRATCH`]). The box's
    ///   private home is bound over the sandbox's at the same path, so the sandbox's `HOME` names
    ///   it. Absent rather than empty with no `HOME`: `$HOME/` joined to nothing would be a
    ///   directory skein never meant to name.
    ///
    /// The agent, its hooks and every process they fork are children of the tmux server the
    /// launcher starts, so one assignment on the launcher reaches them all. A crossing sets
    /// `SKEIN_BOX` and `SANDBOX_VM_ID` from the placement (`Place::wrap`), `SKEIN_IN_BOX` on its
    /// own `exec`, and takes the other two from the session's exports.
    pub fn identity_env(&self, name: &str) -> Vec<(&'static str, String)> {
        let mut env = vec![
            ("SKEIN_BOX", name.to_string()),
            ("SANDBOX_VM_ID", name.to_string()),
            ("SKEIN_STATE", self.state.clone()),
            ("SKEIN_IN_BOX", "1".to_string()),
        ];
        if !self.model_scratch.is_empty() {
            env.push(("CLAUDE_CODE_TMPDIR", self.model_scratch.clone()));
        }
        env
    }

    /// Which cover this box gets: decided from the two inputs the launcher's isolation block
    /// covers by, in its order. Privileged first, because that state was chosen; then an empty
    /// manifest, which leaves every host mount where the sandbox put it.
    pub fn exposure(&self) -> Exposure {
        match (self.privileged, self.mounts.is_empty()) {
            (true, _) => Exposure::Workshop,
            (false, true) => Exposure::Uncovered,
            (false, false) => Exposure::Covered,
        }
    }

    /// **The walls** (slice 8): the mount cover this box gets, in the order bwrap applies it
    /// ([`cover`]). Rendered for the launcher as `SKEIN_BOX_WALLS`; the launcher checks each
    /// wall's source in the sandbox and applies it.
    pub fn walls(&self, name: &str) -> Vec<Wall> {
        cover(&CoverOf {
            name,
            fleet_root: &self.fleet_root,
            root: &self.root,
            state: &self.state,
            mounts: &self.mounts,
            store: &self.store,
            master: &self.master,
            privileged: self.privileged,
            visiting: self.visiting,
            home: &self.home,
            runtime_dir: &self.runtime_dir,
            shell_env_file: &self.shell_env_file,
        })
    }

    /// What this box is born as. Every box is scoped to its own repository on GitHub since the
    /// fleet-wide scope went (SKEIN-1643).
    pub fn born(&self, name: &str) -> BornAs {
        BornAs {
            scoped: true,
            exposure: self.exposure(),
            telemetry: self.telemetry,
            versions: self.versions.clone(),
            walls: crate::place::WallsBorn {
                fleet_root: self.fleet_root.clone(),
                root: self.root.clone(),
                state: self.state.clone(),
                mounts: self.mounts.clone(),
                store: self.store.clone(),
                master: self.master.clone(),
                privileged: self.privileged,
                visiting: self.visiting,
                home: self.home.clone(),
                runtime_dir: self.runtime_dir.clone(),
                shell_env_file: self.shell_env_file.clone(),
                rendered: render_walls(&self.walls(name)),
            },
        }
    }

    /// The sentence a box that is not covered says at every start, or `None` for a covered one.
    ///
    /// Two sentences and deliberately not one (SKEIN-836): the workshop banner describes a switch
    /// somebody threw and names where to throw it back; the other describes something that
    /// happened TO the box, so it says what is reachable and what skein would have to know for it
    /// not to be. One line, no newline: the launcher prints it as the first thing in the box's pane.
    pub fn notice(&self, name: &str) -> Option<String> {
        match self.exposure() {
            Exposure::Covered => None,
            Exposure::Workshop => Some(format!(
                "{name} is skein's DEVELOPER box, for developing and debugging skein itself. It \
                 sees every box's files but nothing under private/, and acts at fleet scope; the \
                 mount cover is off for it. This box's own Box settings → skein developer box \
                 turns this off."
            )),
            Exposure::Uncovered => Some(format!(
                "{name} came up UNCOVERED, and nobody chose that. Nothing told it which mounts are \
                 its own, so every other repo's store and work tree are readable from here, and so \
                 is whatever the fleet's own state sits on. Its own checkout and the other boxes' \
                 are still separate. skein can only name a box's mounts when the box's name \
                 matches a repository it knows."
            )),
        }
    }

    /// The shell command that starts box `name`: its namespace, its tmux server, and
    /// `agent_command` inside session `session`.
    ///
    /// Everything but the six positionals rides in the environment, because a sandbox keeps
    /// whichever copy of the launcher was installed when it was built, and an argument it did not
    /// expect would be read as part of the agent command; an old launcher ignores a variable.
    ///
    /// **What the box inherits is decided first** (slice 3): the shell in front of the launcher
    /// removes every exported name not on [`BoxSpec::inherits`] (`place::keep_only`, the filter a
    /// crossing runs too), and `env -u` drops the names bash cannot hold. Then skein's own values
    /// for the launcher and the box's identity are set on the `env` that runs it, after the filter,
    /// so nothing the caller's environment holds under those names can reach the box. It is the
    /// shape of `env -i` with the list kept, without a kept value ever reaching an argv.
    pub fn render(&self, name: &Name, session: &str, agent_command: &str) -> String {
        let flag = |on: bool| sh_quote(if on { "1" } else { "0" });
        let broker_env = match self.gh_broker.split_once(' ') {
            Some((port, dir)) => format!(
                "SKEIN_GH_BROKER_AT={} SKEIN_GH_BROKER_DIR={} ",
                sh_quote(port),
                sh_quote(dir)
            ),
            None => String::new(),
        };
        let kinds_env = match &self.kinds {
            Some(kinds) => format!("SKEIN_BOX_KINDS={} ", sh_quote(kinds)),
            None => String::new(),
        };
        format!(
            "[ -f {start_q} ] && [ -x {start_q} ] || {{ echo {missing_q} >&2; exit 1; }}\n\
             {filter}SKEIN_FLEET_LIMITS={fleet_q} SKEIN_FLEET_GUARANTEES={guard_q} \
             SKEIN_CGROUP_ROOT={cgroup_q} SKEIN_BOXES_CGROUP={boxes_q} SKEIN_BOX_REPO={repo_q} \
             SKEIN_BOX_PRIVILEGED={priv_q} \
             SKEIN_BOX_WALLS={walls_q} SKEIN_BOX_STORE={store_q} SKEIN_BOX_MASTER={master_q} \
             SKEIN_BOX_TELEMETRY={telemetry_q} SKEIN_BOX_NOTICE={notice_q} \
             SKEIN_FLEET_NAME={fleetname_q} SKEIN_BOX_VERSIONS={versions_q} {kinds_env}{broker_env}\
             SKEIN_BOX_VISITING={visiting_q} SKEIN_BOX_TOOLS={tools_q} {identity}\
             env \"${{skein_odd[@]}}\" {start_q} {verb} --launch {launcher} {name_q} {root_q} {pid_q} {session_q} {state_q} {limits_q} bash -lc {cmd_q}",
            launcher = sh_quote(&box_session_path()),
            cgroup_q = sh_quote(&self.cgroup_root),
            boxes_q = sh_quote(&self.boxes_cgroup),
            filter = crate::place::keep_only(&self.inherits),
            identity = self
                .identity_env(name)
                .iter()
                .map(|(k, v)| format!("{k}={} ", sh_quote(v)))
                .collect::<String>(),
            walls_q = sh_quote(&render_walls(&self.walls(name))),
            store_q = sh_quote(&self.store),
            master_q = sh_quote(&self.master),
            telemetry_q = flag(self.telemetry),
            notice_q = sh_quote(&self.notice(name).unwrap_or_default()),
            priv_q = flag(self.privileged),
            repo_q = sh_quote(&self.repo),
            name_q = sh_quote(name),
            root_q = sh_quote(&self.root),
            pid_q = sh_quote(&self.pidfile),
            session_q = sh_quote(session),
            state_q = sh_quote(&self.state),
            limits_q = sh_quote(&self.limits),
            fleet_q = sh_quote(&self.fleet_limits),
            guard_q = sh_quote(&self.guarantees),
            fleetname_q = sh_quote(&self.fleet_name),
            versions_q = sh_quote(&super::versions::versions_env(&self.versions)),
            visiting_q = sh_quote(if self.visiting { "1" } else { "" }),
            tools_q = sh_quote(&self.tools),
            start_q = sh_quote(&self.start_bin),
            verb = super::boxstart::VERB,
            missing_q = sh_quote(&format!(
                "skein: {name} cannot start: there is no skein at {} to make and check its home \
                 with. Updating skein in this sandbox puts it back.",
                self.start_bin
            )),
            cmd_q = sh_quote(agent_command),
        )
    }

    /// Put the spec's notice in front of whoever ran the command, through `tell`.
    pub fn tell_notice(&self, name: &str, tell: &mut dyn FnMut(&str)) {
        if let Some(notice) = self.notice(name) {
            tell(&notice);
        }
    }
}

/// [`MODEL_SCRATCH`] under `home`, or empty when there is no home to put it under.
fn scratch_under(home: Option<&str>) -> String {
    match home {
        Some(home) if !home.is_empty() => format!("{home}/{MODEL_SCRATCH}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **A box placed as a visiting one starts as one, whatever its visiting record says**, so one
    /// that cannot be read does not start it with this machine's login.
    #[test]
    fn a_box_placed_as_a_visiting_one_starts_as_one() {
        let _g = crate::testutil::env_lock();
        let dir = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &dir)
            .set("SKEIN_FLEET_ROOT", dir.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        for (name, purpose) in [
            ("visiting-m3-main", crate::place::Purpose::Visiting),
            ("web-main", crate::place::Purpose::Manual),
        ] {
            crate::fleet::testkit::place_box(name, purpose);
            let spec = BoxSpec::for_box(&Name::new(name).unwrap(), &mut |_| {});
            assert_eq!(spec.visiting, purpose == crate::place::Purpose::Visiting);
        }
    }

    /// **A box gets its repo's tools area when its store is a managed one, and none otherwise**
    /// (SKEIN-1431), decided here rather than by the launcher reading `SKEIN_BOX_STORE` back
    /// (SKEIN-1518, slice 9). Each row is a store and the area it names, the launcher's old
    /// `case` row for row: both managed shapes, a store kept elsewhere, and the paths that would
    /// name a different directory than they read as.
    ///
    /// What would make this fail: an area for a store kept elsewhere (its boxes would share one
    /// nobody chose), or one for a path with `..` in it.
    #[test]
    fn a_box_gets_its_repos_tools_area_only_from_a_managed_store() {
        for (store, want) in [
            ("/host/.skein/repos/web/store/data", "web"),
            ("/host/.skein/repos/web/store/.claude", ""),
            ("/a/b/repos/api.v2/store/data", "api.v2"),
            ("/host/elsewhere/store/data", ""),
            ("/repos/web/store/data", ""),
            ("/host/repos/web/store/other", ""),
            ("/host/../repos/web/store/data", ""),
            ("/host/./repos/web/store/data", ""),
            ("/host//repos/web/store/data", ""),
            ("host/repos/web/store/data", ""),
            ("/host/repos/web/x/store/data", ""),
            ("", ""),
        ] {
            assert_eq!(tools_area_id(store), want, "the store {store:?}");
        }
    }
    use crate::testutil::*;

    fn spec(privileged: bool, mounts: &str) -> BoxSpec {
        BoxSpec {
            privileged,
            mounts: mounts.to_string(),
            fleet_root: "/boxes".to_string(),
            root: "/boxes/web-main".to_string(),
            state: "/s/boxes/web-main".to_string(),
            ..BoxSpec::default()
        }
    }

    /// **The four ways a box can be born, and the cover each one names** — the table the
    /// launcher's `exposure=` lines used to compute, now computed here. What would make it fail:
    /// testing the manifest before the switch (a workshop box with no repository then reads as an
    /// accident), or reading "uncovered" off anything but an empty manifest.
    #[test]
    fn a_spec_names_the_cover_the_launcher_builds_from_the_same_two_inputs() {
        assert_eq!(spec(false, "/repos\n").exposure(), Exposure::Covered);
        assert_eq!(spec(false, "").exposure(), Exposure::Uncovered);
        assert_eq!(spec(true, "/repos\n").exposure(), Exposure::Workshop);
        assert_eq!(spec(true, "").exposure(), Exposure::Workshop);
        assert!(spec(false, "/repos\n").born("web-main").scoped);
    }

    /// **A covered box says nothing; the two uncovered boxes say different things, each naming the
    /// box** (SKEIN-836). What would make it fail: a notice on a covered box (every start would
    /// print one and the two that matter would be lost), the workshop told it is an accident, or
    /// either sentence growing a newline the pane's first line would split.
    #[test]
    fn only_an_uncovered_box_has_a_notice_and_the_two_kinds_say_different_things() {
        assert_eq!(spec(false, "/repos\n").notice("web-main"), None);
        let loose = spec(false, "").notice("web-main").unwrap();
        let workshop = spec(true, "").notice("web-main").unwrap();
        assert!(loose.starts_with("web-main came up UNCOVERED"), "{loose}");
        for term in ["store", "work tree", "still separate"] {
            assert!(loose.contains(term), "`{term}` is gone from: {loose}");
        }
        assert!(
            workshop.contains("DEVELOPER box") && !workshop.contains("UNCOVERED"),
            "{workshop}"
        );
        assert!(!loose.contains('\n') && !workshop.contains('\n'));
    }

    /// **The rendered command hands the launcher the notice the spec decided, and the walls
    /// decided from the same inputs.** What would make it fail: `render` dropping
    /// `SKEIN_BOX_NOTICE` or `SKEIN_BOX_WALLS`, or passing a privileged flag the spec did not
    /// compute its exposure from.
    #[test]
    fn the_rendered_start_carries_the_notice_and_the_inputs_it_came_from() {
        // `render` names the launcher under the fleet root, which a test must pin.
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let name = Name::new("web-main").unwrap();
        let loose = spec(false, "").render(&name, "skein-shell", "exec bash -l");
        assert!(loose.contains("SKEIN_BOX_PRIVILEGED='0' "), "{loose}");
        assert!(
            loose.contains("SKEIN_BOX_WALLS='tmpfs\t/boxes\t/boxes\n"),
            "{loose}"
        );
        assert!(!loose.contains("/repos"), "{loose}");
        assert!(
            loose.contains("SKEIN_BOX_NOTICE='web-main came up UNCOVERED"),
            "{loose}"
        );
        let covered = spec(false, "/repos\n").render(&name, "skein-shell", "exec bash -l");
        assert!(covered.contains("SKEIN_BOX_NOTICE='' "), "{covered}");
        assert!(
            covered.contains("tmpfs\t/repos\t/repos\tdir:/repos\n"),
            "{covered}"
        );
        // The workshop box: only the two `private/` covers (SKEIN-2002).
        let workshop = spec(true, "/repos\n").render(&name, "skein-shell", "exec bash -l");
        assert!(
            workshop.contains(
                " SKEIN_BOX_WALLS='tmpfs\t/boxes/.skein/private\t/boxes/.skein/private\tdir:/boxes/.skein/private\n\
                 tmpfs\t/s/private\t/s/private\tdir:/s/private\n' "
            ),
            "{workshop}"
        );
    }

    /// **The spec decides who the box is, and the rendered start hands the launcher exactly
    /// that** (slice 2). The five names are the box's name twice, its host state directory, the
    /// in-a-box mark, and the scratch path under the sandbox's home; with no home, no scratch at
    /// all. What would make it fail: `SANDBOX_VM_ID` left as the sandbox's (every box one shard,
    /// SKEIN-329); an empty `CLAUDE_CODE_TMPDIR` rendered for a home that is not there, which names
    /// `$HOME/` itself; or `render` dropping the identity, which leaves the box nameless now that
    /// the launcher no longer exports it.
    #[test]
    fn a_spec_decides_the_identity_a_box_is_started_with() {
        let mut spec = BoxSpec {
            state: "/boxes/.skein/state/web-main".into(),
            model_scratch: scratch_under(Some("/home/agent")),
            ..BoxSpec::default()
        };
        assert_eq!(
            spec.identity_env("web-main"),
            [
                ("SKEIN_BOX", "web-main".to_string()),
                ("SANDBOX_VM_ID", "web-main".to_string()),
                ("SKEIN_STATE", "/boxes/.skein/state/web-main".to_string()),
                ("SKEIN_IN_BOX", "1".to_string()),
                ("CLAUDE_CODE_TMPDIR", format!("/home/agent/{MODEL_SCRATCH}")),
            ]
        );
        assert_eq!(scratch_under(Some("")), "");
        assert_eq!(scratch_under(None), "");
        spec.model_scratch = scratch_under(None);
        assert!(
            !spec
                .identity_env("web-main")
                .iter()
                .any(|(k, _)| *k == "CLAUDE_CODE_TMPDIR"),
            "a box with no home to put scratch under is handed a scratch path anyway"
        );

        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        spec.model_scratch = scratch_under(Some("/home/agent"));
        let start = spec.render(
            &Name::new("web-main").unwrap(),
            "skein-shell",
            "exec bash -l",
        );
        for (k, v) in spec.identity_env("web-main") {
            assert!(
                start.contains(&format!(" {k}={} ", sh_quote(&v))),
                "the rendered start does not hand the launcher {k}: {start}"
            );
        }
    }

    /// **A visiting box inherits the list less its removals, and every other box the whole list**
    /// (slice 3, SKEIN-1742). What would make it fail: a visiting box handed a credential name,
    /// or its list cut so far that it loses its network (the proxy) or its home.
    #[test]
    fn a_visiting_box_inherits_the_list_less_its_removals() {
        assert_eq!(inherits(false, false), INHERITED_ENV);
        let brokered = inherits(false, true);
        for gone in BROKERED_REMOVES {
            assert!(!brokered.contains(gone), "a brokered box inherits {gone}");
        }
        assert_eq!(BROKERED_REMOVES, ["GH_TOKEN", "SSH_AUTH_SOCK_GATEWAY"]);
        assert!(brokered.contains(&"HTTPS_PROXY") && brokered.contains(&"SSL_CERT_FILE"));
        let visiting = inherits(true, false);
        for gone in VISITING_REMOVES {
            assert!(
                INHERITED_ENV.contains(gone),
                "{gone} is not on the list to remove"
            );
            assert!(!visiting.contains(gone), "a visiting box inherits {gone}");
        }
        for kept in [
            "HOME",
            "PATH",
            "HTTPS_PROXY",
            "SSL_CERT_FILE",
            "SKEIN_BOX_VISITING",
        ] {
            assert!(
                visiting.contains(&kept),
                "a visiting box does not inherit {kept}"
            );
        }
    }

    /// **The rendered start hands the launcher only what the spec lets it inherit, and the spec's
    /// own values over whatever the caller held** (slice 3). Run for real: the rendered command
    /// under `bash -c`, as `Place::exec` runs it, with a stand-in launcher that writes out its
    /// environment, from a caller environment that stands for skein-server's.
    ///
    /// What would make it fail: dropping the filter from `render` (the canary arrives); a filter
    /// that keeps the identity names from the caller (its forged `SKEIN_BOX` and its
    /// `CLAUDE_CODE_TMPDIR` arrive); dropping `env "${skein_odd[@]}"` (the name bash cannot unset
    /// arrives); the visiting removals not applied (`GH_TOKEN` reaches a visiting launcher); the
    /// brokered removals not applied (`GH_TOKEN` or the ssh-agent gateway reaches the launcher of a
    /// box that goes through the GitHub broker); or a filter that removes what is on the list
    /// (`SANDBOX_NAME` is gone).
    #[test]
    fn the_rendered_start_hands_the_launcher_only_the_specs_environment() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let launcher = home.join("fleet/.skein/box-session.sh");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        let seen = home.join("seen");
        std::fs::write(
            &launcher,
            format!(
                "#!/bin/bash\nenv -0 > {}\n",
                sh_quote(&seen.to_string_lossy())
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            &launcher,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        // A stand-in for `skein box-start --launch <launcher> …`, which execs the launcher with its
        // environment and nothing else of its own but `SKEIN_BOX_HELD`.
        let start = home.join("fleet/.skein/skein");
        std::fs::write(&start, "#!/bin/bash\nshift 2\nexec \"$@\"\n").unwrap();
        std::fs::set_permissions(&start, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let name = Name::new("web-main").unwrap();
        let run_as = |visiting: bool, brokered: bool| -> Vec<(String, String)> {
            let spec = BoxSpec {
                start_bin: start.to_string_lossy().into_owned(),
                visiting,
                state: "/boxes/.skein/state/web-main".into(),
                inherits: inherits(visiting, brokered),
                ..BoxSpec::default()
            };
            let _ = std::fs::remove_file(&seen);
            let ran = std::process::Command::new("bash")
                .arg("-c")
                .arg(spec.render(&name, "skein-shell", "exec bash -l"))
                .env_clear()
                .env("PATH", crate::place::FLEET_PATH)
                .env("HOME", "/home/agent")
                .env("SANDBOX_NAME", "skein-test-allowed")
                .env("GH_TOKEN", "skein-test-token")
                .env("SSH_AUTH_SOCK_GATEWAY", "skein-test-gateway.invalid:3129")
                .env("SKEIN_TEST_LEAK_CANARY", "1")
                .env("SKEIN_BOX", "forged")
                .env("CLAUDE_CODE_TMPDIR", "skein-test-server-scratch")
                .env("BASH_FUNC_skein_leak%%", "() {  echo leaked\n}")
                .env("SKEIN_TEST_ODD-NAME", "1")
                .status()
                .unwrap();
            assert!(ran.success(), "the rendered start did not run");
            std::fs::read(&seen)
                .expect("the stand-in launcher ran")
                .split(|b| *b == 0)
                .filter(|e| !e.is_empty())
                .map(|e| {
                    let e = String::from_utf8_lossy(e);
                    let (k, v) = e.split_once('=').unwrap_or((&e, ""));
                    (k.to_string(), v.to_string())
                })
                .collect()
        };
        let run = |visiting: bool| run_as(visiting, false);
        let value = |env: &[(String, String)], key: &str| {
            env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
        };
        let own = run(false);
        assert_eq!(
            value(&own, "SANDBOX_NAME").as_deref(),
            Some("skein-test-allowed")
        );
        assert_eq!(value(&own, "GH_TOKEN").as_deref(), Some("skein-test-token"));
        assert_eq!(value(&own, "SKEIN_BOX").as_deref(), Some("web-main"));
        assert_eq!(value(&own, "SKEIN_IN_BOX").as_deref(), Some("1"));
        for gone in [
            "SKEIN_TEST_LEAK_CANARY",
            "CLAUDE_CODE_TMPDIR",
            "BASH_FUNC_skein_leak%%",
            "SKEIN_TEST_ODD-NAME",
        ] {
            assert_eq!(
                value(&own, gone),
                None,
                "{gone} reached the launcher: {own:?}"
            );
        }
        // A box that goes through the GitHub broker (SKEIN-2002): its launcher, the one process in
        // the box ever started with the caller's environment, is handed neither GitHub route.
        let brokered = run_as(false, true);
        for gone in BROKERED_REMOVES {
            assert_eq!(
                value(&brokered, gone),
                None,
                "{gone} reached a brokered launcher"
            );
        }
        assert_eq!(
            value(&own, "SSH_AUTH_SOCK_GATEWAY").as_deref(),
            Some("skein-test-gateway.invalid:3129")
        );
        let visiting = run(true);
        assert_eq!(value(&visiting, "GH_TOKEN"), None, "{visiting:?}");
        assert_eq!(
            value(&visiting, "SANDBOX_NAME").as_deref(),
            Some("skein-test-allowed")
        );
    }

    /// Publish CLI entry `entry` into the pinned depot as npm lays a prefix out, its command a link
    /// to `link` and its package directory there when `package`, and roll it out as the fleet's
    /// claude.
    fn publish_cli(entry: &str, link: &str, package: bool) {
        use super::super::versions::{update_rollouts, Rolled, AGENT_CLI, CLIS};
        let out = tempdir().join("out");
        let at = out.join(entry);
        let cli = &CLIS[0];
        let dir = match package {
            true => at.join("lib/node_modules").join(cli.package),
            false => at.join("lib/node_modules/other"),
        };
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/cli.exe"), "x").unwrap();
        std::fs::create_dir_all(at.join("bin")).unwrap();
        std::os::unix::fs::symlink(link, at.join("bin").join(cli.command)).unwrap();
        let staged = depot::verify(&out, &AGENT_CLI).unwrap();
        depot::publish(&out, &depot::kind_dir(&AGENT_CLI), &staged).unwrap();
        update_rollouts(|r| {
            r.current.insert(
                cli.runtime.into(),
                Rolled {
                    entry: entry.into(),
                    ..Rolled::default()
                },
            );
            Ok(())
        })
        .unwrap();
    }

    /// **The spec names the depot entries a box is given, the rendered start hands the launcher
    /// exactly those, and what the box is born as carries them for the record** (slice 4). Run
    /// for real: entries published into a pinned depot and rolled out, and the spec built by
    /// `for_box`, as a start builds it.
    ///
    /// What would make it fail: `for_box` not reading the rollouts (no `claude`); `render`
    /// dropping `SKEIN_BOX_VERSIONS` or spelling it otherwise than `versions_env`; `born` not
    /// carrying the map (the record would keep nothing); or a spec naming a published entry whose
    /// command is not the link npm makes into its own package, which the launcher used to leave
    /// out of what it reported, so that the record and "restart to apply" would say the box runs
    /// a CLI it was never given.
    #[test]
    fn a_spec_names_the_depot_entries_its_box_is_given() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            // Cgroups are not what is asserted: `for_box` reads the root, and nothing is there.
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let name = Name::new("web-main").unwrap();
        let good = "claude@1.0.0";
        let own = "../lib/node_modules/@anthropic-ai/claude-code/bin/cli.exe";
        publish_cli(good, own, true);
        let spec = BoxSpec::for_box(&name, &mut |_| {});
        let want = std::collections::BTreeMap::from([("claude".to_string(), good.to_string())]);
        assert_eq!(spec.versions, want);
        assert_eq!(spec.born("web-main").versions, want);
        let start = spec.render(&name, "skein-shell", "exec bash -l");
        assert!(
            start.contains(" SKEIN_BOX_VERSIONS='claude=claude@1.0.0' "),
            "{start}"
        );

        // Each stays inside its entry, which is all the depot's own check asks of a link.
        for (entry, link, package) in [
            (
                "claude@1.0.1",
                "../lib/node_modules/@anthropic-ai/claude-code/../../other/bin/cli.exe",
                true,
            ),
            (
                "claude@1.0.2",
                "../lib/node_modules/other/bin/cli.exe",
                true,
            ),
            ("claude@1.0.3", own, false),
        ] {
            publish_cli(entry, link, package);
            let spec = BoxSpec::for_box(&name, &mut |_| {});
            assert!(
                spec.versions.is_empty(),
                "{entry}, whose command is `{link}`, was named: {:?}",
                spec.versions
            );
            assert!(spec
                .render(&name, "skein-shell", "exec bash -l")
                .contains(" SKEIN_BOX_VERSIONS='' "));
        }
        depot::make_writable(&home);
    }

    /// **A box whose "GitHub through the broker" switch is on is started through the broker and
    /// inherits neither `GH_TOKEN` nor the ssh-agent gateway, even with no broker started; the box
    /// beside it with the switch off is started as before** (SKEIN-2002). Built by `for_box`, as a
    /// start builds it.
    ///
    /// What would make it fail: the start deciding by anything but the box's own switch
    /// (`ghbroker::on_for`): by the fleet's listen file (the box beside it loses its token, or the
    /// box with the switch on gets it back once the broker is gone), or by nothing.
    #[test]
    fn only_the_box_whose_switch_is_on_starts_through_the_broker() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", home.join("home"))
            .set("SKEIN_FLEET_ROOT", home.join("fleet"))
            .set("SKEIN_TEST_CGROUP_ROOT", "/dev/null/cgroup");
        let skein_home = home.join("home");
        let on = Name::new("web-main").unwrap();
        let off = Name::new("web-beside").unwrap();
        crate::ghbroker::set_for(&skein_home, &on, true).unwrap();
        let listen = crate::ghbroker::listen_path(&skein_home);
        std::fs::create_dir_all(listen.parent().unwrap()).unwrap();
        std::fs::write(&listen, "4321 1\n").unwrap();

        let spec = BoxSpec::for_box(&on, &mut |_| {});
        assert!(spec.gh_broker.starts_with("4321 "), "{:?}", spec.gh_broker);
        for gone in BROKERED_REMOVES {
            assert!(!spec.inherits.contains(gone), "the box inherits {gone}");
        }
        let beside = BoxSpec::for_box(&off, &mut |_| {});
        assert_eq!(
            beside.gh_broker, "",
            "the box beside it was sent to the broker"
        );
        assert_eq!(
            beside.inherits, INHERITED_ENV,
            "the box beside it lost what it inherits"
        );

        // A listen file left by a server that is gone (SKEIN-2024): no route to a port nothing
        // serves. A pid above the largest a Linux kernel hands out is a process that cannot exist. Fails if the
        // spec goes by the listen file alone (`ghbroker::configured` without `ghbroker::running`).
        std::fs::write(&listen, "4321 2147483647\n").unwrap();
        assert_eq!(
            BoxSpec::for_box(&on, &mut |_| {}).gh_broker,
            "",
            "a box was sent to the broker of a server that is gone"
        );

        // No broker started: no route to one, and still nothing of the sandbox's GitHub routes.
        std::fs::remove_file(&listen).unwrap();
        let spec = BoxSpec::for_box(&on, &mut |_| {});
        assert_eq!(spec.gh_broker, "");
        for gone in BROKERED_REMOVES {
            assert!(
                !spec.inherits.contains(gone),
                "with no broker started, the box inherits {gone}"
            );
        }
    }
}
