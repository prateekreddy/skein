//! A fixture fleet whose boxes are started as skein starts them, for a test that runs a probe
//! inside a box and reads what it said (SKEIN-1529): `fleet::session_script`, the installed
//! launcher, `skein box-start` and real bwrap, with nothing lifted out of `box-session.sh`.

use super::*;

/// A fleet under one scratch directory, with this process's environment pinned at it and the
/// launcher installed. Take `env_lock` before making one and hold it while the fleet lives.
pub(super) struct RealFleet {
    pub(super) root: Scratch,
    /// The sandbox's `$HOME`, which each box's home is made from.
    pub(super) sandbox_home: PathBuf,
    _pins: common::EnvPins,
}

/// A box started by [`RealFleet::start`], still running until [`Running::end`].
pub(super) struct Running {
    name: String,
    anchor: u32,
    launched: String,
}

impl RealFleet {
    pub(super) fn realbox(tag: &str) -> RealFleet {
        let root = scratch_named(tag);
        let sandbox_home = sandbox_home_with_agent(&root);
        let mut pins = env_pins();
        pins.set("HOME", &sandbox_home)
            .set("SKEIN_HOME", root.join("skein"))
            .set("SKEIN_FLEET_ROOT", root.join("boxes"))
            .set("SKEIN_TEST_CGROUP_ROOT", common::NO_CGROUP);
        save_config(&Config {
            fleet_sandbox: FLEET.into(),
            ..Config::default()
        })
        .expect("configure the fleet this test is standing in");
        install_launcher(FLEET).expect("install box-session.sh and the kit");
        RealFleet {
            root,
            sandbox_home,
            _pins: pins,
        }
    }

    /// `$SKEIN_FLEET_ROOT`: every box's root, and `.skein` and `.repo-tools` beside them.
    pub(super) fn fleet_root(&self) -> PathBuf {
        self.root.join("boxes")
    }

    /// The root of box `name`, where its `/tmp` is `tmp`.
    pub(super) fn box_root(&self, name: &str) -> PathBuf {
        PathBuf::from(box_root(&skein::util::Name::new(name).unwrap()))
    }

    /// A managed store for repo `repo`, made as the host makes one: what a box of that repo is
    /// started with, so the launcher gives it the repo's tools area.
    pub(super) fn store(&self, repo: &str) -> PathBuf {
        let store = self.root.join(format!("skein/repos/{repo}/store/data"));
        ensure_store(&store).expect("a managed store");
        store
    }

    /// The repo's tools area on the fleet's disk, `<fleet root>/.repo-tools/<id>`.
    pub(super) fn area(&self, store: &Path) -> PathBuf {
        self.fleet_root()
            .join(".repo-tools")
            .join(skein::fleet::tools_area_id(&store.to_string_lossy()))
    }

    /// Start box `name` with `probe` as its agent, under `bash`, and the launch environment `env`:
    /// a name `fleet::session_script` sets is replaced, any other is exported in front of it. With
    /// `store`, the box is one of that repo's, with its tools area. The probe's stdout and stderr
    /// go to `/tmp/realbox.report`, written whole when it has finished; the box then sleeps until
    /// it is ended.
    pub(super) fn start(
        &self,
        name: &str,
        store: Option<&Path>,
        env: &[(&str, &str)],
        probe: &str,
    ) -> Running {
        let box_name = skein::util::Name::new(name).unwrap();
        fs::create_dir_all(self.box_root(name)).unwrap();
        let _ = fs::remove_file(self.box_root(name).join("tmp/realbox.report"));
        let at = self.root.join(format!("probe-{name}.sh"));
        fs::write(&at, probe).unwrap();
        let agent = format!(
            "bash {} > /tmp/realbox.tmp 2>&1; mv /tmp/realbox.tmp /tmp/realbox.report; \
             exec sleep 300",
            skein::util::sh_quote(at.to_string_lossy().as_ref())
        );
        let mut script = session_script(&box_name, "skein-agent", &agent);
        let mut set: Vec<(String, String)> = env
            .iter()
            .map(|(k, v)| (k.to_string(), skein::util::sh_quote(v)))
            .collect();
        if let Some(store) = store {
            let store = store.to_string_lossy().into_owned();
            set.push(("SKEIN_BOX_STORE".into(), skein::util::sh_quote(&store)));
            set.push((
                "SKEIN_BOX_TOOLS".into(),
                skein::util::sh_quote(&skein::fleet::tools_area_id(&store)),
            ));
        }
        for (k, v) in set {
            script = if script.contains(&format!("{k}=")) {
                with_launch_env(&script, &k, &v)
            } else {
                format!("export {k}={v}\n{script}")
            };
        }
        let launched = sandbox_itself(FLEET)
            .exec(&script, Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("start {name}: {e}"));
        Running {
            name: name.to_string(),
            anchor: anchor_from_launch(&launched).expect("the launcher reports its anchor pid"),
            launched,
        }
    }

    /// [`RealFleet::start`], wait for the probe's report, end the box, and return the report.
    pub(super) fn run(
        &self,
        name: &str,
        store: Option<&Path>,
        env: &[(&str, &str)],
        probe: &str,
    ) -> String {
        let running = self.start(name, store, env, probe);
        let said = self.report(name);
        running.end();
        said
    }

    /// What box `name`'s probe wrote, once it has written it; empty if it never did within a
    /// minute, which every caller's first assertion then names.
    pub(super) fn report(&self, name: &str) -> String {
        let at = self.box_root(name).join("tmp/realbox.report");
        let deadline = Instant::now() + Duration::from_secs(60);
        while !at.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        fs::read_to_string(&at).unwrap_or_default()
    }
}

impl Running {
    /// What the launch printed on its stdout: the channel skein reads the box's anchor from.
    pub(super) fn launched(&self) -> &str {
        &self.launched
    }

    /// Record where the box is, as skein records it when it starts one, and return the place a
    /// crossing into it goes through. `home` is the sandbox's `$HOME`.
    pub(super) fn place(&self, home: &Path) -> skein::place::Place {
        let ns_start = fs::read_to_string(format!("/proc/{}/stat", self.anchor))
            .ok()
            .and_then(|s| {
                let after = s.rsplit_once(") ")?.1.to_string();
                after.split(' ').nth(19)?.parse::<u64>().ok()
            })
            .expect("the anchor's start time");
        let name = skein::util::Name::new(&self.name).unwrap();
        record_place(
            &self.name,
            &PlaceRecord {
                sandbox: FLEET.into(),
                ns_pid: self.anchor,
                home: home.display().to_string(),
                tree: "/".into(),
                sock: box_sock(&name),
                generation: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                    .expect("a boot id")
                    .trim()
                    .to_string(),
                ns_start,
                ..Default::default()
            },
        )
        .expect("place the box");
        place_of(&name).expect("placed")
    }

    /// End the box and wait for its namespace to go.
    pub(super) fn end(self) {
        let box_name = skein::util::Name::new(&self.name).unwrap();
        let limits = fs::read_to_string(format!("{}/limits.state", box_state(&box_name)))
            .unwrap_or_default();
        let _ = Command::new("tmux")
            .args(["-S", &box_sock(&box_name), "kill-server"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        anchor_gone(self.anchor);
        if limits.starts_with("capped ") {
            let _ = Command::new("sudo")
                .args([
                    "-n",
                    "rmdir",
                    &format!("/sys/fs/cgroup/skein/{}/box", self.name),
                    &format!("/sys/fs/cgroup/skein/{}", self.name),
                ])
                .status();
        }
    }
}

/// The value a `<key> <value>` report gives `key`, or the empty string.
pub(super) fn said_for(report: &str, key: &str) -> String {
    report
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key} ")))
        .unwrap_or("")
        .to_string()
}
