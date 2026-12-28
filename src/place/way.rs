//! The three ways a fleet runs: an sbx sandbox, an Incus container, and skein's own VM. One record
//! of each, [`Way`], with what a person is told that differs between them.
//!
//! skein is inside the machine in all three, so nothing here runs anything on the host: each
//! command is one for the person to run there, and each exists. sbx's are the README's and
//! `docs/sbx-flags.toml`'s, Incus's the README's ("Linux without virtualisation"), and the VM's
//! the verbs of `krunboot/install/skein-fleet`, which a test here reads them against.

use super::*;

/// A size to give the fleet's machine, in what each way's command takes. Empty or `None` is a part
/// nobody gave a size for, and is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Size {
    /// As typed: Incus takes a number, a range or a list.
    pub cpus: String,
    /// As typed: `26g`.
    pub memory: String,
    /// `memory`, read; `None` when it is not a size.
    pub memory_mib: Option<u64>,
    pub disk_gib: Option<u64>,
    /// `memory` is the build's own, which any save of any setting writes, and nobody chose it.
    pub memory_unchosen: bool,
}

/// What a person is told when a box or skein cannot reach GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub why: String,
    /// What to do, for the person: [`Blocked::command`] with who runs it, or words.
    pub fix: String,
}

/// The words around the fleet's size in Settings → Fleet, which that page draws as they are.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SizePage {
    pub title: &'static str,
    pub sub: &'static str,
    /// When a new memory or CPU count applies.
    pub when: &'static str,
    /// When a new disk size applies.
    pub disk_when: &'static str,
    /// When "Docker shares the fleet disk" applies.
    pub one_disk_when: &'static str,
    pub memory_hint: &'static str,
    /// What a blank CPU count gives.
    pub cpus_hint: &'static str,
    /// The row that carries the host's line, and why the line is the host's to run.
    pub host_title: &'static str,
    pub host_why: &'static str,
    /// What the line is sized by (SKEIN-688).
    pub sized_by: &'static str,
}

/// The secret a way's host keeps for skein's server.
pub struct HostSecret {
    /// The host command that sets it.
    pub set: fn(fleet: &str) -> String,
    /// What takes it away again.
    pub lost: &'static str,
}

/// How the machine is made again, with everything in it lost.
pub struct Remake {
    /// The host command that destroys it, up to the name.
    pub destroy: &'static str,
    /// What the host calls it.
    pub name: fn(fleet: &str) -> String,
    /// Where the steps that make it again are, or `None` where skein writes both lines itself, in
    /// the forms `crate::warden_client::Act` prints.
    pub steps: Option<&'static str>,
}

/// A command and the one that undoes it, for a fleet and a port.
pub type PassPort = fn(fleet: &str, port: u16) -> (String, String);

/// One way to run a fleet. `fleet` in the functions below is skein's name for it
/// ([`fleet_sandbox`]), which is also sbx's name for the sandbox; Incus's container is named by
/// [`incus_container`], and there is one VM, which has no name.
pub struct Way {
    /// Its name in skein's own answers.
    pub key: &'static str,
    /// What it is called in a sentence.
    pub machine: &'static str,
    /// Whether the machine whose files are under `root` runs this way.
    pub is: fn(root: &std::path::Path) -> bool,
    /// The host command that changes its size with every box's work kept, or `None` where the size
    /// is fixed when it is made.
    pub resize: Option<fn(&Size) -> String>,
    /// What `resize` does to what is running, as a sentence with no full stop.
    pub resized: &'static str,
    /// Where the disk's size is when it is no part of `resize`, as a sentence.
    pub disk_apart: Option<&'static str>,
    /// How it is made again, or `None` where nothing needs that.
    pub remake: Option<Remake>,
    /// The host command that runs `command`, a shell command line, inside it as the fleet's user, or
    /// `None` where the host has no way in.
    pub exec: Option<fn(fleet: &str, command: &str) -> String>,
    /// The host command that stops it and starts it again. Everything running in it ends.
    pub restart: fn(fleet: &str) -> String,
    /// The host command that updates the machine itself to skein's latest release and restarts it, or
    /// `None` where it is no part of a release.
    pub update: Option<&'static str>,
    /// The host command that says whether it is running.
    pub status: &'static str,
    /// How a directory of the host's outside skein's home is made visible in it, as a sentence, or
    /// `None` where that takes making it again.
    pub show_dir: Option<fn(dir: &str) -> String>,
    /// GitHub did not answer, for whatever reason, and what to look at.
    pub github_unreached: fn(fleet: &str) -> Blocked,
    /// GitHub is known to be refused by the machine's own network policy, and what lifts that, or
    /// `None` where the machine has no such policy.
    pub github_walled: Option<fn(fleet: &str) -> Blocked>,
    /// The `$GH_TOKEN` skein's server gets from the host, where there is one.
    pub gh_token: Option<HostSecret>,
    /// Why its wall to the host is weaker than a VM's, where it is.
    pub weaker_wall: Option<&'static str>,
    /// The host's network bridge it is on, whose traffic the host's own firewall can drop.
    pub bridge: Option<&'static str>,
    /// The host commands that pass a port of the computer's in to the fleet and that stop doing so,
    /// or `None` where nobody has to type one.
    pub pass_port: Option<PassPort>,
    pub size_page: SizePage,
}

/// A Docker sandbox made by `sbx create`.
pub static SBX: Way = Way {
    key: "sbx",
    machine: "sandbox",
    is: |_| true,
    resize: None,
    resized: "",
    disk_apart: None,
    remake: Some(Remake {
        destroy: "sbx rm -f",
        name: |fleet| fleet.into(),
        steps: None,
    }),
    exec: Some(|fleet, command| format!("sbx exec {fleet} {command}")),
    restart: |fleet| {
        format!("sbx stop {fleet} && sbx run -d --name {fleet} --kit \"$HOME/.skein/fleet-kit\"")
    },
    update: None,
    status: "sbx ls",
    show_dir: None,
    github_unreached: |fleet| Blocked {
        why: "GitHub cannot be reached from the sandbox".into(),
        fix: format!(
            "It is for the owner to look at on their host: whether the host itself reaches \
             github.com. If it does and this stays, the sandbox's network policy may be what stops \
             it. {}",
            sbx_allows_github(fleet)
        ),
    },
    github_walled: Some(|fleet| Blocked {
        why: "GitHub is blocked by the sandbox's network policy".into(),
        fix: sbx_allows_github(fleet),
    }),
    gh_token: Some(HostSecret {
        set: |fleet| format!("sbx secret set github --sandbox {fleet}"),
        lost: "`sbx rm` deletes a sandbox-scoped secret along with the sandbox",
    }),
    weaker_wall: None,
    bridge: None,
    pass_port: Some(|fleet, port| {
        let spec = format!("0.0.0.0:{port}:{port}");
        (
            format!("sbx ports {fleet} --publish {spec}"),
            format!("sbx ports {fleet} --unpublish {spec}"),
        )
    }),
    size_page: SizePage {
        title: "The next sandbox",
        sub: "What the sandbox is made with. The one running now keeps its size until it is made \
              again.",
        when: "When the sandbox is next made.",
        disk_when: "When the sandbox is next made.",
        one_disk_when: "When the sandbox is next made.",
        memory_hint: "Box ceilings are shares of what the sandbox has, so this reaches them only \
                      once a sandbox is made at it.",
        cpus_hint:
            "Blank, the sandbox takes every core of the host, which then answers slowly while \
                    the fleet compiles. One fewer than the host has leaves it one.",
        host_title: "Making it again is a job for the host",
        host_why: "Its size is fixed when it is made, and skein runs inside it, so this page \
                   cannot remake it.",
        sized_by: "This line creates the sandbox at the size in Settings → Fleet. Change the size \
                   there first, or edit the size flags in the line before you run it.",
    },
};

/// The command that lets a sandbox reach GitHub, with whose it is to run.
fn sbx_allows_github(fleet: &str) -> String {
    match fleet {
        // A half-written `--sandbox ` reads as a finished command and is not one (SKEIN-1529).
        "" => "skein was never told its sandbox's name, so it cannot finish the command. It is \
               for the owner to run on their host: 'sbx ls' for the name, then: sbx policy \
               allow network --sandbox THAT-NAME github.com,api.github.com"
            .into(),
        fleet => format!(
            "It is a command for the owner to run on their host:  sbx policy allow network \
             --sandbox {fleet} github.com,api.github.com"
        ),
    }
}

/// The Incus system container the README makes by hand, on a host with no hypervisor.
pub static INCUS: Way = Way {
    key: "incus",
    machine: "Incus container",
    is: is_lxc_container,
    resize: Some(incus_resize),
    resized: "Incus resizes a running container",
    disk_apart: Some(
        "The disk is the storage pool's, not a limit on the container, so it is not in that line.",
    ),
    remake: Some(Remake {
        destroy: "incus delete --force",
        name: |_| incus_container(),
        steps: Some(
            "the steps in README.md, under \"Linux without virtualisation: an Incus container\"",
        ),
    }),
    // Through `su -`, which gives it `agent`'s groups, as the README's own lines do.
    exec: Some(|_, command| {
        format!(
            "incus exec {} -- su - agent -c {}",
            incus_container(),
            sh_quote(command)
        )
    }),
    restart: |_| format!("incus restart {}", incus_container()),
    update: None,
    status: "incus list",
    show_dir: Some(|dir| {
        format!(
            "Mount it into the running Incus container from the host, without a restart: `incus \
             config device add {} <name> disk source={dir} path={dir}`",
            incus_container()
        )
    }),
    github_unreached: |_| Blocked {
        why: "GitHub cannot be reached from the fleet's Incus container".into(),
        fix: "It is for the owner to look at on their host: whether the host itself reaches \
              github.com, and whether its firewall forwards the container's traffic (README.md, \
              \"Linux without virtualisation\")"
            .into(),
    },
    github_walled: None,
    gh_token: None,
    weaker_wall: Some(
        "this fleet is a system container sharing the host's kernel, a weaker wall than a VM: a \
         kernel flaw would let a box out onto the host. Run skein on a dedicated VM or machine",
    ),
    bridge: Some("incusbr0"),
    pass_port: Some(|_, port| {
        let c = incus_container();
        (
            format!(
                "incus config device add {c} skein-machines proxy listen=tcp:0.0.0.0:{port} \
                 connect=tcp:127.0.0.1:{port}"
            ),
            format!("incus config device remove {c} skein-machines"),
        )
    }),
    size_page: SizePage {
        title: "The container's size",
        sub: "What the line below gives the Incus container on the host.",
        when: "When you run the line below on the host.",
        disk_when: "Not used: the disk is the Incus storage pool's.",
        one_disk_when: "When Docker next starts in the container.",
        memory_hint: "Box ceilings are shares of what the container has.",
        cpus_hint: "Blank, the line leaves the CPU count as it is.",
        host_title: "Changing its size is a job for the host",
        host_why: "skein runs inside the container, so this page cannot change it.",
        sized_by: "The incus config set line sets the running container to the size in Settings → \
                   Fleet. Change the size there first, or edit limits.cpu and limits.memory in \
                   the line before you run it.",
    },
};

/// skein's own VM, which `skein-fleet` runs on the host (docs/decisions/the-host-runs-skein-fleet.md).
pub static OWN_VM: Way = Way {
    key: "vm",
    machine: "VM",
    // The program its image starts the cockpit with, which only that image has.
    is: |root| root.join("usr/lib/skein/skein-cockpit").is_file(),
    resize: Some(vm_resize),
    resized: "the VM stops, takes the new size and starts again, with every box's work kept. What \
              is running in the boxes ends with the stop",
    disk_apart: None,
    // What would take the VM away is an uninstall, and its size, its release and its programs all
    // change without one.
    remake: None,
    exec: None,
    restart: |_| "skein-fleet stop && skein-fleet start".into(),
    update: Some("skein-fleet update"),
    status: "skein-fleet status",
    show_dir: Some(|dir| {
        format!(
            "The VM sees only ~/.skein of the host: move {dir} into ~/.skein there, and in \
             ~/.skein/repos.json change the repo's `store` to where the VM sees it, under {}",
            skein_home().display()
        )
    }),
    github_unreached: |_| Blocked {
        why: "GitHub cannot be reached from skein's VM".into(),
        fix:
            "It is for the owner to look at on their host, whose network the VM uses: whether the \
              host itself reaches github.com. If it does, `skein-fleet log` there shows what the \
              VM's network said"
                .into(),
    },
    github_walled: None,
    gh_token: None,
    weaker_wall: None,
    bridge: None,
    // Its launcher passes the port in when the server asks (`machine::letin`).
    pass_port: None,
    size_page: SizePage {
        title: "The VM's size",
        sub: "What the line below gives the VM on the host.",
        when: "When you run the line below on the host.",
        disk_when: "When you run the line below on the host. A disk only grows.",
        one_disk_when: "When Docker next starts in the VM.",
        memory_hint: "Box ceilings are shares of what the VM has.",
        cpus_hint: "Blank, the line leaves the CPU count as it is.",
        host_title: "Changing its size is a job for the host",
        host_why: "skein runs inside the VM, and the VM restarts to change size, so this page \
                   cannot do it.",
        sized_by: "This line carries the sizes saved in Settings → Fleet, and what it leaves out \
                   stays as it is. Change them there first, or edit the line before you run it: \
                   memory is in MiB, disk in GiB.",
    },
};

/// Every way there is, in the order they are tried. The container is before the VM, whose image is
/// also published as a tree for an Incus container. An sbx sandbox leaves no mark of its own, so it
/// is last, and what everything else is taken for.
pub static WAYS: [&Way; 3] = [&INCUS, &OWN_VM, &SBX];

/// What [`OWN_VM`]'s `restart` ends besides skein's server, said wherever that command is given to start
/// the server. `retry_command` in `src/server-doorway.py` says the same.
const RESTART_ENDS: &str = "It restarts the whole VM, so everything running in your boxes ends; \
                            their files and chats are kept.";

/// Whether the machine under `root` is an LXC system container, from what LXC shows the container
/// itself: systemd writes the container manager's name, `lxc` for Incus and LXC, to
/// `run/systemd/container`, and LXC makes `dev/.lxc` whether or not systemd runs. `bootstrap.sh` and
/// `src/server-doorway.py` read the same two.
fn is_lxc_container(root: &std::path::Path) -> bool {
    let said_by_systemd = std::fs::read_to_string(root.join("run/systemd/container"))
        .map(|manager| manager.trim() == "lxc")
        .unwrap_or(false);
    said_by_systemd || root.join("dev/.lxc").is_dir()
}

impl Way {
    /// The way this fleet runs.
    pub fn here() -> &'static Way {
        Way::under(&machine_root())
    }

    /// The way of the machine whose files are under `root` ([`machine_root`] outside tests).
    pub fn under(root: &std::path::Path) -> &'static Way {
        WAYS.into_iter().find(|way| (way.is)(root)).unwrap_or(&SBX)
    }

    /// The host command that starts skein's server again, `door` being the script that does it in the
    /// machine, and what else that command ends, as a sentence, or `""` where it ends nothing.
    pub fn start_server(&self, fleet: &str, door: &str) -> (String, &'static str) {
        match self.exec {
            Some(exec) => (exec(fleet, door), ""),
            None => ((self.restart)(fleet), RESTART_ENDS),
        }
    }

    /// What the `git` in a box adds when GitHub did not answer it, for the agent there. A connection
    /// that dropped for a moment looks the same, so trying again comes before asking the owner.
    pub fn github_unreached_in_a_box(&self, fleet: &str) -> String {
        let Blocked { why, fix } = (self.github_unreached)(fleet);
        format!(
            "skein: {why} just now. Try again in a minute. If it still fails, nothing in this box \
             can mend it: ask the owner with skein_ask_person. {fix}"
        )
    }

    /// What the `git` in a box adds when it is known that the machine's network policy refuses
    /// GitHub, or nothing where there is no such policy.
    pub fn github_walled_in_a_box(&self, fleet: &str) -> String {
        let Some(walled) = self.github_walled else {
            return String::new();
        };
        let Blocked { why, fix } = walled(fleet);
        format!(
            "skein: {why}. This is a wall, not a fault, and nothing in this box can lift it: ask \
             the owner with skein_ask_person. {fix}"
        )
    }
}

/// `incus config set`, which gives the running container its size. sbx's `26g` is spelled as Incus
/// reads it, `26GiB`. The disk is the storage pool's, and no part of it.
fn incus_resize(size: &Size) -> String {
    let mut line = format!("incus config set {}", incus_container());
    if !size.cpus.trim().is_empty() {
        line.push_str(&format!(" limits.cpu={}", size.cpus.trim()));
    }
    if !size.memory.trim().is_empty() {
        line.push_str(&format!(
            " limits.memory={}",
            incus_memory(size.memory.trim())
        ));
    }
    if !line.contains(" limits.") {
        line.push_str(" limits.cpu=N limits.memory=NGiB");
    }
    line
}

/// `26g` → `26GiB`, `512m` → `512MiB`: sbx's binary suffixes in the spelling Incus takes. Anything
/// else (`26GiB` already, a percentage) is passed through for Incus to judge.
fn incus_memory(memory: &str) -> String {
    let digits = memory.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = &memory[digits.len()..];
    let binary = match unit.to_ascii_lowercase().as_str() {
        "g" | "gb" => "GiB",
        "m" | "mb" => "MiB",
        "k" | "kb" => "KiB",
        _ => return memory.to_string(),
    };
    match !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
        true => format!("{digits}{binary}"),
        false => memory.to_string(),
    }
}

/// `skein-fleet resize`, with a flag for each part that has a size it can take, or as its own usage
/// writes it when none has.
fn vm_resize(size: &Size) -> String {
    let mut line = "skein-fleet resize".to_string();
    let cpus = size.cpus.trim().parse::<u32>().ok().filter(|n| *n > 0);
    if let Some(n) = cpus {
        line.push_str(&format!(" --cpus {n}"));
    }
    // Not a memory nobody chose: it can be more than the host has.
    if let Some(mib) = size.memory_mib.filter(|n| *n > 0 && !size.memory_unchosen) {
        line.push_str(&format!(" --memory {mib}"));
    }
    if let Some(gib) = size.disk_gib.filter(|n| *n > 0) {
        line.push_str(&format!(" --disk {gib}"));
    }
    match line.as_str() {
        "skein-fleet resize" => "skein-fleet resize --cpus N --memory MIB --disk GIB".into(),
        _ => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root with the marks of each way, by its key.
    fn root_of(key: &str) -> crate::testutil::TempDir {
        let root = crate::testutil::tempdir();
        crate::testutil::mark_way(&root, key);
        root
    }

    /// **Each way is known by its own marks, and by nobody else's.** What would make it fail: the
    /// VM taken for sbx, which is how its cockpit came to give `sbx` commands (SKEIN-2079); or the
    /// VM's image run as an Incus container taken for the VM.
    #[test]
    fn each_way_is_known_by_its_own_marks() {
        for way in WAYS {
            assert_eq!(Way::under(&root_of(way.key)).key, way.key);
        }
        let both = root_of("vm");
        std::fs::create_dir_all(both.join("dev/.lxc")).unwrap();
        assert_eq!(Way::under(&both).key, "incus");
        // Either of LXC's two marks alone, and no other container manager's name.
        let marked = |dir: &str, manager: Option<&str>| {
            let root = crate::testutil::tempdir();
            std::fs::create_dir_all(root.join(dir)).unwrap();
            if let Some(manager) = manager {
                std::fs::write(root.join(dir).join("container"), manager).unwrap();
            }
            Way::under(&root).key
        };
        assert_eq!(marked("run/systemd", Some("lxc\n")), "incus");
        assert_eq!(marked("dev/.lxc", None), "incus");
        assert_eq!(marked("run/systemd", Some("docker\n")), "sbx");
    }

    /// **Only a fleet that shares its host's kernel is told that its wall is weaker**, and what is
    /// stronger. What would make it fail: the warning on a VM, or gone from the container.
    #[test]
    fn only_a_shared_kernel_is_called_a_weaker_wall() {
        for way in WAYS {
            assert_eq!(way.weaker_wall.is_some(), way.key == "incus", "{}", way.key);
        }
        let said = INCUS.weaker_wall.unwrap();
        assert!(said.contains("sharing the host's kernel"), "{said}");
        assert!(said.contains("dedicated VM or machine"), "{said}");
    }

    /// **Every command a way gives is one of its own.** What would make it fail: any fact of one
    /// way filled with another's program.
    #[test]
    fn every_command_of_a_way_runs_that_ways_own_program() {
        let _env = crate::testutil::env_lock();
        let home = crate::testutil::tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", &*home);
        let size = Size {
            cpus: "6".into(),
            memory: "12g".into(),
            memory_mib: Some(12288),
            disk_gib: Some(100),
            memory_unchosen: false,
        };
        for way in WAYS {
            let mut lines = vec![way.status.to_string(), (way.restart)("a-fleet")];
            lines.extend(way.update.map(String::from));
            lines.extend(way.resize.map(|f| f(&size)));
            lines.extend(way.exec.map(|f| f("a-fleet", "docker ps")));
            lines.extend(way.gh_token.as_ref().map(|s| (s.set)("a-fleet")));
            let port = way
                .pass_port
                .map(|f| <[String; 2]>::from(f("a-fleet", 7879)));
            lines.extend(port.into_iter().flatten());
            if let Some(remake) = &way.remake {
                lines.push(format!("{} {}", remake.destroy, (remake.name)("a-fleet")));
            }
            let mut words = lines.clone();
            words.push(way.resized.into());
            words.extend(way.disk_apart.map(String::from));
            words.extend(way.gh_token.as_ref().map(|s| s.lost.into()));
            words.extend(way.remake.as_ref().and_then(|r| r.steps).map(String::from));
            words.extend(way.weaker_wall.map(String::from));
            // One of the two is what a person is told when they ask for another size.
            assert!(way.resize.is_some() || way.remake.is_some(), "{}", way.key);
            assert_eq!(way.resize.is_some(), !way.resized.is_empty(), "{}", way.key);
            words.extend(way.show_dir.map(|f| f("/srv/store")));
            let walled = way.github_walled.map(|f| f("a-fleet"));
            for said in [Some((way.github_unreached)("a-fleet")), walled] {
                words.extend(said.into_iter().flat_map(|b| [b.why, b.fix]));
            }
            words.push(serde_json::to_string(&way.size_page).unwrap());
            let program = |key: &str| match key {
                "vm" => "skein-fleet ",
                "incus" => "incus ",
                _ => "sbx ",
            };
            for line in &lines {
                assert!(line.starts_with(program(way.key)), "{}: {line}", way.key);
            }
            for other in WAYS.iter().filter(|o| o.key != way.key) {
                // An Incus container may itself be called `skein-fleet`, so that program is known
                // by its verbs too.
                let marks = match other.key {
                    "vm" => vec!["skein-fleet st", "skein-fleet resize", "skein-fleet log"],
                    key => vec![program(key)],
                };
                for said in &words {
                    for mark in &marks {
                        assert!(!said.contains(mark), "{}: {said}", way.key);
                    }
                }
            }
        }
    }

    /// **The VM's lines are ones `skein-fleet` takes**: each verb is a case of its dispatch, and
    /// each flag of `resize` one that `cmd_resize` reads. What would make it fail: a verb or flag
    /// made up here, or renamed there.
    #[test]
    fn the_vms_commands_are_skein_fleets_own() {
        let program = include_str!("../../krunboot/install/skein-fleet");
        let dispatch = &program[program.rfind("\ncase $cmd in").expect("its dispatch")..];
        let resize = &program[program.find("\ncmd_resize() {").expect("cmd_resize")..];
        let resize = &resize[..resize.find("\n}\n").unwrap()];
        let line = vm_resize(&Size {
            cpus: "6".into(),
            memory: "12g".into(),
            memory_mib: Some(12288),
            disk_gib: Some(100),
            memory_unchosen: false,
        });
        assert_eq!(
            line,
            "skein-fleet resize --cpus 6 --memory 12288 --disk 100"
        );
        let said = [
            line,
            vm_resize(&Size::default()),
            (OWN_VM.restart)(""),
            OWN_VM.status.to_string(),
            OWN_VM.update.unwrap().to_string(),
            (OWN_VM.github_unreached)("").fix,
        ]
        .join(" ; ");
        let words: Vec<&str> = said.split([' ', '`']).collect();
        let mut verbs = 0;
        for (i, _) in words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.ends_with("skein-fleet"))
        {
            verbs += 1;
            assert!(
                dispatch.contains(&format!("\n    {}) cmd_", words[i + 1])),
                "skein-fleet has no {:?}",
                words[i + 1]
            );
        }
        assert_eq!(verbs, 7, "{said}");
        for flag in words.iter().filter(|w| w.starts_with("--")) {
            assert!(
                resize.contains(&format!(" {flag}) ")),
                "resize takes no {flag}"
            );
        }
    }

    /// A size the VM cannot take is left out, and with none left the line is the usage. What would
    /// make it fail: `--memory` with nothing after it, which `skein-fleet` would write to its
    /// settings.
    #[test]
    fn a_part_with_no_size_is_left_out_of_the_vms_line() {
        let mut size = Size {
            cpus: "all".into(),
            memory: "lots".into(),
            ..Size::default()
        };
        assert_eq!(
            vm_resize(&size),
            "skein-fleet resize --cpus N --memory MIB --disk GIB"
        );
        size.memory_mib = Some(8192);
        assert_eq!(vm_resize(&size), "skein-fleet resize --memory 8192");
    }
}
