//! **A box's cgroup and the fleet's shared ceilings** (SKEIN-1518): what `src/box-session.sh` did
//! to cgroups before it ran anything else, as `skein box-cgroup`.
//!
//! Two calls, the two the launcher had:
//!
//! - `skein box-cgroup <box> <pid> <limits>`, from the launcher at every box start, before it
//!   builds the box: makes the box's cgroup and its leaf under the tree skein named, writes the
//!   fleet's shared ceilings and floors and the box's own limits, moves `<pid>` (the launcher, so
//!   everything it then starts) into the leaf, and prints the state `limits.state` records:
//!   `capped <limits>` or `uncapped <why>`.
//! - `skein box-cgroup --ceilings`, from skein (`fleet::ceilings_command`) at a server start and
//!   for the cockpit's "apply now": the shared ceilings and floors alone.
//!
//! Both read what skein named in the environment, as the launcher did: `SKEIN_CGROUP_ROOT` (the
//! tree; no default, SKEIN-1842), `SKEIN_BOXES_CGROUP` (where under it the boxes are,
//! `fleet::boxes_cgroup_rel`, SKEIN-2020), `SKEIN_FLEET_LIMITS` and `SKEIN_FLEET_GUARANTEES`.
//! Neither ever fails a start: every write is best-effort and said, and the exit status is 0.
//!
//! **The words are the launcher's.** Each write is tried directly first and then through `sudo -n`
//! with the launcher's own `sh -c` script and arguments ([`Op::script`]), because those are the
//! words the image's sudoers admits for root's `/sys/fs/cgroup/skein`; what is said on stderr is
//! the launcher's sentence for sentence. `tests/data/launcher-cgroup-5853aac1.sh` is the launcher's
//! blocks as they were, and this module's tests run both on the same made-up trees and compare the
//! trees, the `sudo` and `systemctl` calls, the words and the state. Where they differ on purpose
//! is listed at [`DIFFERENCES`].

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The verb, as the launcher and `fleet::ceilings_command` spell it.
pub const VERB: &str = "box-cgroup";

/// What this does differently from the launcher's blocks it replaces, each one on purpose. The
/// comparison tests assert each of these where it applies and equality everywhere else.
pub const DIFFERENCES: &[&str] = &[
    // 1. The containers' and the fleet's ceilings on agent's slices (SKEIN-2016, SKEIN-2020) were
    //    behind the same `[ -d "$cgroup_mount/<name>" ]` as root's cgroups, so a fleet with no
    //    `/sys/fs/cgroup/skein/containers` (every rootless one) never wrote the containers' slice
    //    ceiling, and one whose boxes are under the user manager (no `/sys/fs/cgroup/skein` at all)
    //    never wrote skein.slice's. A pair sent to a slice is written whatever root's tree holds.
    "a ceiling sent to a slice of agent's user manager is written without root's cgroup of that name",
    // 2. A size with a leading zero was octal to bash's `$(( ))`, or an error that ended the
    //    subshell; it is decimal here. Only a scaled size went through `$(( ))`.
    "a scaled size with a leading zero is read as decimal",
    // 3. A pair holding `*`, `?` or `[` was a glob to the launcher's unquoted word splitting and
    //    could become the names of files in its working directory. It is a word here.
    "a limit or a ceiling with a glob character is not expanded",
    // 4. "the shared ceilings could not be applied for <box>" was said when the subshell that
    //    wrote them died, which only `set -u` or an arithmetic error could do (2, above). Nothing
    //    here dies, so it is never said.
    "the shared ceilings' subshell cannot die, so its sentence is never said",
    // 5. The launcher read `SKEIN_FLEET_GUARANTEES` in place and never unset it, so every box's
    //    environment carried the fleet's floors. It now hands them to this verb and unsets them
    //    with the cgroup root and tree, so no box sees them. Nothing in a box read them.
    "a box's environment no longer carries the fleet's floors",
    // 6. The launcher said `capped <limits>` whenever the box joined its cgroup, whatever became of
    //    the limits' own writes, and named a limit it had just ignored. Only what reads back is
    //    named here, and a memory ceiling that does not is `uncapped limit-not-written`.
    "the state names the limits that read back, not the ones that were asked for",
];

/// What skein named for this call, read from the environment the launcher was given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    /// `SKEIN_CGROUP_ROOT`, the cgroup tree's mount: empty means none was named, and nothing is
    /// written.
    pub mount: String,
    /// `SKEIN_BOXES_CGROUP`, under `mount`: `skein` when unnamed or when it would climb.
    pub boxes_rel: String,
    /// `SKEIN_FLEET_LIMITS`: `<cgroup>=<max>/<high>` pairs, and `total=<MiB>M`.
    pub fleet_limits: String,
    /// `SKEIN_FLEET_GUARANTEES`: `<cgroup>=<MiB>M` pairs, and `boxes=`.
    pub guarantees: String,
}

impl Named {
    /// As the launcher read them.
    pub fn from_env() -> Named {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        Named::new(
            &var("SKEIN_CGROUP_ROOT"),
            &var("SKEIN_BOXES_CGROUP"),
            &var("SKEIN_FLEET_LIMITS"),
            &var("SKEIN_FLEET_GUARANTEES"),
        )
    }

    /// The four values, with the boxes' tree defaulted and refused as the launcher did: unnamed is
    /// `skein`, and so is a name with a `..`, `.` or empty component, so no value aims the writes
    /// outside the tree.
    pub fn new(mount: &str, boxes_rel: &str, fleet_limits: &str, guarantees: &str) -> Named {
        let boxes_rel = match boxes_rel {
            "" => "skein".to_string(),
            rel if format!("/{rel}/").contains("/../")
                || format!("/{rel}/").contains("/./")
                || format!("/{rel}/").contains("//") =>
            {
                "skein".to_string()
            }
            rel => rel.to_string(),
        };
        Named {
            mount: mount.to_string(),
            boxes_rel,
            fleet_limits: fleet_limits.to_string(),
            guarantees: guarantees.to_string(),
        }
    }
}

/// One write the launcher made through `cg_sh`, with its script and arguments as it spelled them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `echo "$1" > "$2"` with a value and a file.
    Value { value: String, file: String },
    /// `echo $1 > "$2"` with a pid and a `cgroup.procs`.
    Procs { pid: String, file: String },
    /// `echo "+memory +pids +cpu" > "$1/cgroup.subtree_control"` with a cgroup.
    Delegate { dir: String },
    /// `echo "+memory +pids" > <dir>/cgroup.subtree_control`, the boxes' parent, its path in the
    /// script.
    DelegateBoxes { dir: String },
    /// `echo "+$1" > "$2/cgroup.subtree_control"` with one controller and a cgroup.
    DelegateOne { ctl: String, dir: String },
    /// `echo "$1" > "$2/<name>"` with a value and a cgroup, for the leaf's `cpu.weight` and
    /// `memory.min`.
    Leaf {
        name: &'static str,
        value: String,
        dir: String,
    },
}

impl Op {
    /// The `sh -c` script and its arguments after `_`, as the launcher handed them to `sudo -n`.
    pub fn script(&self) -> (String, Vec<String>) {
        match self {
            Op::Value { value, file } => (
                "echo \"$1\" > \"$2\"".into(),
                vec![value.clone(), file.clone()],
            ),
            Op::Procs { pid, file } => ("echo $1 > \"$2\"".into(), vec![pid.clone(), file.clone()]),
            Op::Delegate { dir } => (
                "echo \"+memory +pids +cpu\" > \"$1/cgroup.subtree_control\"".into(),
                vec![dir.clone()],
            ),
            Op::DelegateBoxes { dir } => (
                format!("echo \"+memory +pids\" > {dir}/cgroup.subtree_control"),
                Vec::new(),
            ),
            Op::DelegateOne { ctl, dir } => (
                "echo \"+$1\" > \"$2/cgroup.subtree_control\"".into(),
                vec![ctl.clone(), dir.clone()],
            ),
            Op::Leaf { name, value, dir } => (
                format!("echo \"$1\" > \"$2/{name}\""),
                vec![value.clone(), dir.clone()],
            ),
        }
    }

    /// The file it writes and what it writes there, `echo`'s newline included.
    pub fn target(&self) -> (String, String) {
        match self {
            Op::Value { value, file } => (file.clone(), format!("{value}\n")),
            Op::Procs { pid, file } => (file.clone(), format!("{pid}\n")),
            Op::Delegate { dir } => (
                format!("{dir}/cgroup.subtree_control"),
                "+memory +pids +cpu\n".into(),
            ),
            Op::DelegateBoxes { dir } => (
                format!("{dir}/cgroup.subtree_control"),
                "+memory +pids\n".into(),
            ),
            Op::DelegateOne { ctl, dir } => {
                (format!("{dir}/cgroup.subtree_control"), format!("+{ctl}\n"))
            }
            Op::Leaf { name, value, dir } => (format!("{dir}/{name}"), format!("{value}\n")),
        }
    }
}

/// What the cgroup work asks of the machine. [`Kernel`] is the machine; its programs and files are
/// fields so a test can point them at stand-ins and made-up trees.
pub trait Host {
    /// One write: directly, then through `sudo -n` with [`Op::script`]'s words.
    fn run(&mut self, op: &Op) -> bool;
    /// `mkdir -p`, directly, then through `sudo -n mkdir -p`.
    fn mkdir(&mut self, dir: &str) -> bool;
    /// What `file` holds, or `None` when it cannot be read.
    fn read(&self, file: &str) -> Option<String>;
    /// `[ -d ]`.
    fn is_dir(&self, path: &str) -> bool;
    /// `"<dir>"/*/` as bash expands it in the C locale: each directory in `dir` not starting with
    /// `.`, as `<dir>/<name>/`, sorted.
    fn dirs_in(&self, dir: &str) -> Vec<String>;
    /// `systemctl --user set-property --runtime <slice> <props> CPUWeight=50`.
    fn set_property(&mut self, slice: &str, props: &[String]) -> bool;
    /// `MemTotal` in MiB, rounded down.
    fn mem_total_mib(&self) -> Option<i64>;
    /// Whether Docker is rootless here: the user unit `fleet::docker_rootless` reads.
    fn rootless(&self) -> bool;
}

/// The machine, through the programs and files the launcher used.
#[derive(Debug, Clone)]
pub struct Kernel {
    pub sudo: PathBuf,
    pub systemctl: PathBuf,
    pub meminfo: PathBuf,
    pub docker_unit: PathBuf,
    /// For `XDG_RUNTIME_DIR`, `/run/user/<uid>`.
    pub uid: u32,
    /// A test's record of every direct attempt, in the launcher's words: `-c <script> _ <args>`
    /// for a write, as `sh` was handed it, and `mkdir -p <dir>`. `None` in skein.
    pub trace: Option<PathBuf>,
}

impl Default for Kernel {
    fn default() -> Kernel {
        Kernel {
            sudo: "sudo".into(),
            systemctl: "systemctl".into(),
            meminfo: "/proc/meminfo".into(),
            docker_unit: super::ROOTLESS_DOCKER_UNIT.into(),
            // SAFETY: getuid cannot fail and touches no memory.
            uid: unsafe { libc::getuid() },
            trace: None,
        }
    }
}

impl Kernel {
    /// The machine whose cgroup tree is mounted at `mount`. The user manager's slices are in the
    /// machine's own tree, so a run over another, which only a test names, has no manager to ask:
    /// `set-property` would cap the live fleet's containers.
    fn over(mount: &str) -> Kernel {
        let mut kernel = Kernel::default();
        if mount != crate::util::DEFAULT_CGROUP_ROOT {
            kernel.systemctl = "/dev/null/systemctl".into();
        }
        kernel
    }

    fn traced(&self, line: &str) {
        if let Some(trace) = &self.trace {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(trace)
            {
                let _ = writeln!(f, "{line}");
            }
        }
    }

    /// `sudo -n`, because nobody is watching: a box start comes from `skein-server`, detached, and
    /// a `sudo` with no cached timestamp and no `-n` asks for a password on `/dev/tty`, which a
    /// null stdin does not stop, so the start would never return until skein's own deadline. `-n`
    /// refuses at once, and every caller here is written for a refusal: the box starts uncapped
    /// and says so (SKEIN-555, once the launcher's own comment; `tests/fleet_launch/sudo.rs`).
    fn sudo(&self, args: &[&str]) -> bool {
        Command::new(&self.sudo)
            .arg("-n")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

impl Host for Kernel {
    fn run(&mut self, op: &Op) -> bool {
        let (file, content) = op.target();
        let (script, args) = op.script();
        self.traced(&match args.is_empty() {
            true => format!("-c {script}"),
            false => format!("-c {script} _ {}", args.join(" ")),
        });
        if std::fs::write(&file, content).is_ok() {
            return true;
        }
        let mut argv = vec!["sh", "-c", &script];
        if !args.is_empty() {
            argv.push("_");
            argv.extend(args.iter().map(String::as_str));
        }
        self.sudo(&argv)
    }

    fn mkdir(&mut self, dir: &str) -> bool {
        self.traced(&format!("mkdir -p {dir}"));
        std::fs::create_dir_all(dir).is_ok() || self.sudo(&["mkdir", "-p", dir])
    }

    fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(file).ok()
    }

    fn is_dir(&self, path: &str) -> bool {
        Path::new(path).is_dir()
    }

    fn dirs_in(&self, dir: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        names.into_iter().map(|n| format!("{dir}/{n}/")).collect()
    }

    fn set_property(&mut self, slice: &str, props: &[String]) -> bool {
        Command::new(&self.systemctl)
            .env("XDG_RUNTIME_DIR", format!("/run/user/{}", self.uid))
            .args(["--user", "set-property", "--runtime", slice])
            .args(props)
            .arg("CPUWeight=50")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn mem_total_mib(&self) -> Option<i64> {
        std::fs::read_to_string(&self.meminfo)
            .ok()?
            .lines()
            .find(|l| l.starts_with("MemTotal:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<f64>()
            .ok()
            .map(|kib| (kib / 1024.0) as i64)
    }

    fn rootless(&self) -> bool {
        self.docker_unit.is_file()
    }
}

/// The launcher's word splitting of a comma list: commas and whitespace both separate, and empty
/// words go.
fn words(list: &str) -> Vec<&str> {
    list.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect()
}

/// `${pair%%=*}` and `${pair#*=}`: the name, and what follows its first `=`; both the whole pair
/// when it has none.
fn split_pair(pair: &str) -> (&str, &str) {
    pair.split_once('=').unwrap_or((pair, pair))
}

/// `${dir##*/}`.
fn last(dir: &str) -> &str {
    dir.rsplit('/').next().unwrap_or(dir)
}

/// A size the launcher understands, `${x%M}` all digits and not empty.
fn digits(size: &str) -> Option<&str> {
    let n = size.strip_suffix('M').unwrap_or(size);
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(n)
}

/// The file a box's limit is written to, by its key in the limits.
pub(super) fn limit_file(key: &str) -> Option<&'static str> {
    match key {
        "max" => Some("memory.max"),
        "high" => Some("memory.high"),
        "pids" => Some("pids.max"),
        _ => None,
    }
}

/// Whether a limit's file, reading `reads`, holds what was written, `wrote`. The kernel answers a
/// size in bytes, rounded down to a page, which is at most 64 KiB on the machines skein runs on.
pub(super) fn holds(wrote: &str, reads: &str) -> bool {
    let bytes = |size: &str| -> Option<u64> {
        let size = size.trim();
        let (n, unit) = match size.char_indices().last()? {
            (at, 'K' | 'k') => (&size[..at], 1 << 10),
            (at, 'M' | 'm') => (&size[..at], 1 << 20),
            (at, 'G' | 'g') => (&size[..at], 1 << 30),
            _ => (size, 1),
        };
        n.parse::<u64>().ok()?.checked_mul(unit)
    };
    match (bytes(wrote), bytes(reads)) {
        (Some(wrote), Some(reads)) if wrote == reads => true,
        // Only a size is rounded: a count of processes is not, and none is this large.
        (Some(wrote), Some(reads)) => wrote >= 1 << 20 && reads < wrote && wrote - reads < 64 << 10,
        _ => !wrote.trim().is_empty() && wrote.trim() == reads.trim(),
    }
}

/// One run of the cgroup work: what skein named, the machine, and what it says.
pub struct Work<'h> {
    named: Named,
    host: &'h mut dyn Host,
    /// The lines said on stderr, in order.
    pub said: Vec<String>,
    containers_slice: Option<&'static str>,
    fleet_slice: Option<&'static str>,
    /// `Some((actual, planned))` when the sandbox has less memory than skein planned for.
    scale: Option<(i64, i64)>,
}

impl<'h> Work<'h> {
    pub fn new(named: Named, host: &'h mut dyn Host) -> Work<'h> {
        // A rootless daemon's containers are in its slices (SKEIN-2016), and with the boxes beside
        // them under the user manager the fleet's ceiling is skein.slice's (SKEIN-2020).
        let containers_slice = host.rootless().then_some(super::CONTAINER_SLICE);
        let fleet_slice = (containers_slice.is_some() && named.boxes_rel != "skein")
            .then_some(super::FLEET_SLICE);
        Work {
            named,
            host,
            said: Vec::new(),
            containers_slice,
            fleet_slice,
            scale: None,
        }
    }

    fn say(&mut self, line: String) {
        self.said.push(line);
    }

    fn sized(&self, mib: &str) -> String {
        match self.scale {
            Some((actual, planned)) => {
                let n: i64 = mib.parse().unwrap_or(0);
                format!("{}", n.saturating_mul(actual) / planned)
            }
            None => mib.to_string(),
        }
    }

    /// The boxes' parent, and with a rootful daemon the containers' cgroup beside them, each made
    /// and then handed the memory, pids and cpu controllers: a controller reaches only a cgroup
    /// whose parent was handed it first. Under the user manager, skein-boxes.service's cgroup
    /// hands them down to the boxes' parent first.
    fn ensure_container_cgroup(&mut self) {
        let mount = self.named.mount.clone();
        let mut dirs = vec![
            format!("{mount}/skein"),
            format!("{mount}/skein/containers"),
        ];
        if self.containers_slice.is_some() {
            let boxes = format!("{mount}/{}", self.named.boxes_rel);
            if self.named.boxes_rel != "skein" {
                let parent = boxes.rsplit_once('/').map(|(p, _)| p).unwrap_or(&boxes);
                self.host.run(&Op::Delegate {
                    dir: parent.to_string(),
                });
            }
            dirs = vec![boxes];
        }
        for dir in dirs {
            if !self.host.mkdir(&dir) {
                return;
            }
            self.host.run(&Op::Delegate { dir });
        }
    }

    /// The containers' or the fleet's ceiling on a slice of agent's user manager, the high and max
    /// halves scaled as root's are, with half a box's CPU weight.
    fn slice_ceiling(&mut self, slice: &str, high: &str, max: &str) {
        let props: Vec<String> = [("MemoryHigh", high), ("MemoryMax", max)]
            .iter()
            .map(|(name, mib)| match *mib {
                "max" => format!("{name}=infinity"),
                mib => format!(
                    "{name}={}M",
                    self.sized(mib.strip_suffix('M').unwrap_or(mib))
                ),
            })
            .collect();
        if !self.host.set_property(slice, &props) {
            self.say(format!(
                "skein: the containers' ceiling could not be written on {slice}"
            ));
        }
    }

    /// The fleet's shared ceilings and the boxes' floors: `--ceilings`, and every box start.
    pub fn apply_fleet_ceilings(&mut self) {
        if self.named.fleet_limits.is_empty() {
            return;
        }
        if self.named.mount.is_empty() {
            self.say(
                "skein: no cgroup root was named ($SKEIN_CGROUP_ROOT is unset), so the shared \
                 ceilings and the boxes' floors were not written"
                    .to_string(),
            );
            return;
        }
        self.ensure_container_cgroup();
        let mount = self.named.mount.clone();
        let limits = self.named.fleet_limits.clone();
        let mut planned = String::new();
        for pair in words(&limits) {
            if let Some(total) = pair.strip_prefix("total=") {
                planned = total.strip_suffix('M').unwrap_or(total).to_string();
            }
        }
        let actual = self.host.mem_total_mib();
        self.scale = match (planned.parse::<i64>(), actual) {
            (Ok(planned), Some(actual)) if actual < planned => Some((actual, planned)),
            _ => None,
        };
        if let Some((actual, planned)) = self.scale {
            self.say(format!(
                "skein: this sandbox has {actual}M, not the {planned}M skein is configured for; \
                 scaling the shared ceilings to fit"
            ));
        }

        // What the plumbing is guaranteed, and the boxes' floors, divided between the boxes that
        // exist now.
        let guarantees = self.named.guarantees.clone();
        for pair in words(&guarantees) {
            let (name, want) = split_pair(pair);
            let dir = format!("{mount}/{name}");
            if name != "boxes" && !self.host.is_dir(&dir) {
                continue;
            }
            let Some(mib) = digits(want) else {
                self.say(format!(
                    "skein: ignoring the guarantee on {}: '{want}' is not a size this launcher \
                     understands",
                    last(&dir)
                ));
                continue;
            };
            let mib = self.sized(mib);
            if name == "boxes" {
                let containers = format!("{mount}/skein/containers/");
                let boxes: Vec<String> = self
                    .host
                    .dirs_in(&format!("{mount}/{}", self.named.boxes_rel))
                    .into_iter()
                    .filter(|b| *b != containers)
                    .collect();
                if boxes.is_empty() {
                    continue;
                }
                let each = mib.parse::<i64>().unwrap_or(0) / boxes.len() as i64;
                for b in boxes {
                    self.host.run(&Op::Value {
                        value: format!("{each}M"),
                        file: format!("{b}memory.min"),
                    });
                }
                continue;
            }
            self.host.run(&Op::Value {
                value: format!("{mib}M"),
                file: format!("{dir}/memory.min"),
            });
        }

        // A container weighs half a box (docs/decisions/a-box-is-covered-not-enumerated.md, R11).
        let containers = format!("{mount}/skein/containers");
        if self.host.is_dir(&containers) {
            self.host.run(&Op::Value {
                value: "50".into(),
                file: format!("{containers}/cpu.weight"),
            });
        }

        for pair in words(&limits) {
            if pair.starts_with("total=") {
                continue;
            }
            let (name, spec) = split_pair(pair);
            let dir = format!("{mount}/{name}");
            let slice = match name {
                "skein/containers" => self.containers_slice,
                "skein" => self.fleet_slice,
                _ => None,
            };
            // Only ever narrow a cgroup of root's tree that is already there; a slice is the
            // manager's, and is written whatever root's tree holds (DIFFERENCES 1).
            if slice.is_none() && !self.host.is_dir(&dir) {
                continue;
            }
            let high = spec.rsplit('/').next().unwrap_or(spec);
            let max = spec.split('/').next().unwrap_or(spec);
            let mut readable = true;
            for half in [high, max] {
                if half != "max" && digits(half).is_none() {
                    self.say(format!(
                        "skein: ignoring the ceilings on {}: '{half}' is not a size this launcher \
                         understands — it is older than the skein that sent it",
                        last(&dir)
                    ));
                    readable = false;
                }
            }
            if !readable {
                continue;
            }
            if let Some(slice) = slice {
                self.slice_ceiling(slice, high, max);
                continue;
            }
            // `high` before `max`, so the hard limit lands on a cgroup that has just reclaimed.
            for (file, mib) in [("memory.high", high), ("memory.max", max)] {
                let value = match mib {
                    "max" => "max".to_string(),
                    mib => format!("{}M", self.sized(mib.strip_suffix('M').unwrap_or(mib))),
                };
                self.host.run(&Op::Value {
                    value,
                    file: format!("{dir}/{file}"),
                });
            }
        }
    }

    /// The box's cgroup, its limits and its leaf, the shared ceilings, and `pid` moved into the
    /// leaf. Returns what `limits.state` records.
    pub fn place(&mut self, name: &str, pid: &str, limits: &str) -> String {
        let mount = self.named.mount.clone();
        let cgroup_root = format!("{mount}/{}", self.named.boxes_rel);
        let cg = format!("{cgroup_root}/{name}");
        if !mount.is_empty() && self.named.boxes_rel != "skein" {
            let parent = cgroup_root
                .rsplit_once('/')
                .map(|(p, _)| p)
                .unwrap_or(&cgroup_root);
            self.host.run(&Op::Delegate {
                dir: parent.to_string(),
            });
        }
        if mount.is_empty() {
            self.say(format!(
                "skein: no cgroup root was named ($SKEIN_CGROUP_ROOT is unset), so {name} was \
                 given no cgroup and runs WITHOUT a memory ceiling"
            ));
            return "uncapped no-cgroup-root".to_string();
        }
        let delegated = self.host.mkdir(&cgroup_root)
            && self.host.run(&Op::DelegateBoxes {
                dir: cgroup_root.clone(),
            })
            && self.host.mkdir(&cg);
        if !delegated {
            self.say(format!(
                "skein: no cgroup delegation in this sandbox; {name} runs WITHOUT a memory \
                 ceiling, so a runaway build in it can take the whole fleet down"
            ));
            return "uncapped no-cgroup-delegation".to_string();
        }
        self.apply_fleet_ceilings();
        let (mut held, mut missing) = (Vec::new(), Vec::new());
        for kv in words(limits) {
            let file = kv
                .split_once('=')
                .and_then(|(key, v)| Some((limit_file(key)?, v)));
            match file {
                Some((file, value)) => {
                    let path = format!("{cg}/{file}");
                    self.host.run(&Op::Value {
                        value: value.to_string(),
                        file: path.clone(),
                    });
                    match self.host.read(&path).is_some_and(|got| holds(value, &got)) {
                        true => held.push(kv),
                        false => missing.push(file),
                    }
                }
                None => self.say(format!("skein: ignoring unknown limit {kv} for {name}")),
            }
        }
        if !missing.is_empty() {
            self.say(format!(
                "skein: {name}'s {} could not be written, so that limit does not hold",
                missing.join(" and ")
            ));
        }
        // The box's processes go in a leaf, `box`, so a granted heavy job can have a cgroup of its
        // own beside them (SKEIN-1419, `jobs::cgroup`); the leaf weighs 50 against a job's 100 a
        // core, and its floor is `max` so the box's floor reaches it.
        let mut leaf = cg.clone();
        let boxed = format!("{cg}/box");
        if self.host.mkdir(&boxed) {
            leaf = boxed;
            for ctl in ["cpu", "memory"] {
                self.host.run(&Op::DelegateOne {
                    ctl: ctl.into(),
                    dir: cg.clone(),
                });
            }
            self.host.run(&Op::Leaf {
                name: "cpu.weight",
                value: "50".into(),
                dir: leaf.clone(),
            });
            self.host.run(&Op::Leaf {
                name: "memory.min",
                value: "max".into(),
                dir: leaf.clone(),
            });
        }
        if self.host.run(&Op::Procs {
            pid: pid.to_string(),
            file: format!("{leaf}/cgroup.procs"),
        }) {
            if limits.is_empty() {
                self.say(format!(
                    "skein: no memory ceiling computed for {name}; it runs uncapped"
                ));
                "uncapped no-limit-computed".to_string()
            } else if held.is_empty() || missing.contains(&"memory.max") {
                "uncapped limit-not-written".to_string()
            } else {
                format!("capped {}", held.join(","))
            }
        } else {
            self.say(format!(
                "skein: {name} could not join its cgroup; it runs without a memory ceiling"
            ));
            "uncapped could-not-join-cgroup".to_string()
        }
    }
}

/// `skein box-cgroup`: `--ceilings`, or `<box> <pid> <limits>`. Always exits 0, having said on
/// stderr, as notices, whatever was not written, and for a box printed its state on stdout.
pub fn run(args: &[String]) -> ! {
    let named = Named::from_env();
    let mut kernel = Kernel::over(&named.mount);
    let mut work = Work::new(named, &mut kernel);
    let state = match args {
        [flag] if flag == "--ceilings" => {
            work.apply_fleet_ceilings();
            None
        }
        [name, pid, limits] if crate::util::Name::new(name).is_some() => {
            Some(work.place(name, pid, limits))
        }
        [name, pid] if crate::util::Name::new(name).is_some() => Some(work.place(name, pid, "")),
        _ => {
            eprintln!(
                "skein: {VERB} takes --ceilings, or a box's name, the pid to move into its cgroup \
                 and its limits"
            );
            std::process::exit(2);
        }
    };
    let said = std::mem::take(&mut work.said);
    let mut err = std::io::stderr().lock();
    for line in said {
        let _ = writeln!(err, "{}", crate::place::notice(&line));
    }
    if let Some(state) = state {
        println!("{state}");
    }
    std::process::exit(0)
}

/// What the tests elsewhere in the crate run this module with: a [`Kernel`] over a made-up tree,
/// with stand-ins for `sudo` and `systemctl` and a `/proc/meminfo` of the test's own.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A stand-in program at `path`: `body` in a `sh` script.
    pub fn program(path: &Path, body: &str) {
        crate::testutil::write_executable(path, format!("#!/bin/sh\n{body}\n"));
    }

    /// A machine under `dir`: `sudo` that logs its arguments to `dir/sudo.log` and runs them,
    /// `systemctl` that logs to `dir/systemctl.log` and succeeds, `dir/meminfo` holding `mem_kib`,
    /// and rootless Docker when `rootless`.
    pub fn kernel(dir: &Path, mem_kib: u64, rootless: bool) -> Kernel {
        std::fs::write(
            dir.join("meminfo"),
            format!("MemTotal:       {mem_kib} kB\n"),
        )
        .unwrap();
        kernel_as_laid_out(dir, rootless)
    }

    /// [`kernel`] with whatever `dir/meminfo` the test wrote.
    pub fn kernel_as_laid_out(dir: &Path, rootless: bool) -> Kernel {
        let sudo = dir.join("sudo");
        program(
            &sudo,
            &format!(
                "printf '%s\\n' \"$*\" >> {log}\n{drop}\nexec \"$@\"",
                log = crate::util::sh_quote(&dir.join("sudo.log").to_string_lossy()),
                drop = crate::testutil::sudo_drops_its_own_options!(),
            ),
        );
        let systemctl = dir.join("systemctl");
        program(
            &systemctl,
            &format!(
                "printf '%s %s\\n' \"$XDG_RUNTIME_DIR\" \"$*\" >> {}",
                crate::util::sh_quote(&dir.join("systemctl.log").to_string_lossy())
            ),
        );
        let unit = dir.join("docker.service");
        if rootless {
            std::fs::write(&unit, "").unwrap();
        }
        Kernel {
            sudo,
            systemctl,
            meminfo: dir.join("meminfo"),
            docker_unit: unit,
            // SAFETY: getuid cannot fail and touches no memory.
            uid: unsafe { libc::getuid() },
            trace: Some(dir.join("direct.log")),
        }
    }

    /// The shared ceilings and floors written over `<dir>/cgroup`, a rootful fleet's, with the
    /// `meminfo` the test wrote. Returns what was said.
    pub fn ceilings(dir: &Path, fleet: &str, guarantees: &str) -> Vec<String> {
        let mut k = kernel_as_laid_out(dir, false);
        let named = Named::new(&dir.join("cgroup").to_string_lossy(), "", fleet, guarantees);
        let mut work = Work::new(named, &mut k);
        work.apply_fleet_ceilings();
        std::mem::take(&mut work.said)
    }

    /// A start of box `demo` over `<dir>/cgroup` with `limits`, a rootful fleet's, without the
    /// shared ceilings. Returns the state and what was said.
    pub fn place(
        dir: &Path,
        mount: Option<&str>,
        limits: &str,
        fleet: &str,
    ) -> (String, Vec<String>) {
        if !dir.join("meminfo").exists() {
            std::fs::write(dir.join("meminfo"), "MemTotal:       27262976 kB\n").unwrap();
        }
        let mut k = kernel_as_laid_out(dir, false);
        let mount = match mount {
            Some(m) => m.to_string(),
            None => String::new(),
        };
        let named = Named::new(&mount, "", fleet, "docker=256M,boxes=512M");
        let mut work = Work::new(named, &mut k);
        let state = work.place("demo", &std::process::id().to_string(), limits);
        (state, std::mem::take(&mut work.said))
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{kernel, program};
    use super::*;
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;

    /// **A run over a test's tree has no user manager to ask**: the slices it would cap are the
    /// machine's. What makes it fail: `Kernel::over` answering the machine for any mount.
    #[test]
    fn a_run_over_another_tree_asks_no_user_manager() {
        let of = |mount: &str| Kernel::over(mount).systemctl;
        assert_eq!(of("/dev/null/cgroup"), Path::new("/dev/null/systemctl"));
        assert_eq!(of(crate::util::DEFAULT_CGROUP_ROOT), Path::new("systemctl"));
    }

    /// The launcher's blocks as they were (module doc).
    const BEFORE: &str = include_str!("../../tests/data/launcher-cgroup-5853aac1.sh");

    /// Where under the mount a box is under agent's user manager, as `fleet::boxes_cgroup_rel`
    /// answers it for uid 1000.
    const UNDER_THE_MANAGER: &str =
        "user.slice/user-1000.slice/user@1000.service/skein.slice/skein-boxes.service/boxes";

    /// Who can write the made-up tree.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Access {
        /// The test's user owns it, as agent owns its user manager's subtree.
        Owned,
        /// Read-only, and `sudo` writes it, as root's `skein` in a sandbox with sudo.
        Sudo,
        /// Read-only, and `sudo` refuses: a sandbox with no delegation.
        Refused,
    }

    #[derive(Debug, Clone)]
    struct Case {
        rootless: bool,
        boxes_rel: &'static str,
        /// Cgroups made before the run, under the mount; `<box>` is the box's name.
        before: Vec<String>,
        /// Files made read-only before the run, so `Access::Owned` cannot write them either.
        stuck: Vec<String>,
        access: Access,
        mount: bool,
        limits: &'static str,
        fleet: &'static str,
        guarantees: &'static str,
        mem_kib: u64,
        systemctl_ok: bool,
        /// `--ceilings` rather than a box start.
        ceilings: bool,
    }

    /// What a run left: the tree, the calls, the words and the state.
    #[derive(Debug, PartialEq)]
    struct Outcome {
        tree: BTreeMap<String, String>,
        direct: Vec<String>,
        sudo: Vec<String>,
        systemctl: Vec<String>,
        said: Vec<String>,
        state: String,
    }

    const NAME: &str = "web-main";

    /// A fresh made-up machine for `case` under `dir`, its tree laid out and locked as asked.
    fn lay_out(dir: &Path, case: &Case) -> Kernel {
        let k = kernel(dir, case.mem_kib, case.rootless);
        let mount = dir.join("cgroup");
        std::fs::create_dir_all(&mount).unwrap();
        for c in &case.before {
            let path = mount.join(c.replace("<box>", NAME));
            match c.ends_with(".procs") {
                true => std::fs::write(&path, "4242\n").unwrap(),
                false => std::fs::create_dir_all(&path).unwrap(),
            }
        }
        for f in &case.stuck {
            let path = mount.join(f.replace("<box>", NAME));
            std::fs::write(&path, "").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        let log = crate::util::sh_quote(&dir.join("sudo.log").to_string_lossy());
        let tree = crate::util::sh_quote(&mount.to_string_lossy());
        match case.access {
            Access::Owned => {}
            Access::Sudo => {
                lock(&mount, true);
                // Writable only for the call, and locked again after, as root's tree is.
                program(
                    &k.sudo,
                    &format!(
                        "printf '%s\\n' \"$*\" >> {log}\n{drop}\nchmod -R u+w {tree}\n\"$@\"\n\
                         rc=$?\nchmod -R a-w {tree}\nexit $rc",
                        drop = crate::testutil::sudo_drops_its_own_options!(),
                    ),
                );
            }
            Access::Refused => {
                lock(&mount, true);
                program(&k.sudo, &format!("printf '%s\\n' \"$*\" >> {log}\nexit 1"));
            }
        }
        if !case.systemctl_ok {
            let log = crate::util::sh_quote(&dir.join("systemctl.log").to_string_lossy());
            program(
                &k.systemctl,
                &format!("printf '%s %s\\n' \"$XDG_RUNTIME_DIR\" \"$*\" >> {log}\nexit 1"),
            );
        }
        k
    }

    /// `chmod -R a-w` (`locked`) or `u+w`.
    fn lock(dir: &Path, locked: bool) {
        let mode = if locked { "a-w" } else { "u+w" };
        let ok = Command::new("chmod")
            .args(["-R", mode])
            .arg(dir)
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok, "chmod -R {mode} {}", dir.display());
    }

    /// Everything under `dir/cgroup`, as paths relative to it: `<path>/` for a directory and the
    /// file's contents for a file.
    fn snapshot(dir: &Path) -> BTreeMap<String, String> {
        let mount = dir.join("cgroup");
        lock(&mount, false);
        let mut out = BTreeMap::new();
        let mut stack = vec![mount.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let rel = p
                    .strip_prefix(&mount)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if p.is_dir() {
                    out.insert(format!("{rel}/"), String::new());
                    stack.push(p);
                } else {
                    out.insert(rel, std::fs::read_to_string(&p).unwrap_or_default());
                }
            }
        }
        out
    }

    fn lines(path: &Path, dir: &Path) -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .replace(&dir.to_string_lossy().into_owned(), "<dir>")
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn mount_of(dir: &Path, case: &Case) -> String {
        match case.mount {
            true => dir.join("cgroup").to_string_lossy().into_owned(),
            false => String::new(),
        }
    }

    /// The launcher's blocks, run as the launcher ran them, with four words pointed at the case's
    /// machine: `/proc/meminfo`, the Docker user unit, `systemctl`, and `$$` in the one write
    /// that moved the launcher itself, which is the pid both sides are handed here. `sudo` is a
    /// function that runs the stand-in, which the launcher's `PATH` would have found; `sh` and
    /// `mkdir` are functions that record each direct attempt before making it, as [`Kernel`]'s
    /// trace does, since a tree keeps only a file's last write.
    fn before(case: &Case) -> Outcome {
        let dir = crate::testutil::tempdir();
        let k = lay_out(&dir, case);
        let mut body = BEFORE.to_string();
        for (from, to) in [
            ("/proc/meminfo", "\"$MEMINFO\""),
            ("/etc/systemd/user/docker.service", "\"$DOCKER_UNIT\""),
            ("systemctl --user", "\"$SYSTEMCTL\" --user"),
            (
                "_ \"$$\" \"$box_leaf/cgroup.procs\"",
                "_ \"$BOX_PID\" \"$box_leaf/cgroup.procs\"",
            ),
        ] {
            assert_eq!(
                body.matches(from).count(),
                1,
                "{from} in the frozen launcher"
            );
            body = body.replace(from, to);
        }
        let harness = format!(
            "set -uo pipefail\nexport LC_ALL=C\nsudo() {{ \"$SUDO\" \"$@\"; }}\n\
             sh() {{ printf '%s\\n' \"$*\" >> \"$DIRECT\"; command sh \"$@\"; }}\n\
             mkdir() {{ printf 'mkdir %s\\n' \"$*\" >> \"$DIRECT\"; command mkdir \"$@\"; }}\n\
             {args}\nbox={NAME}\nlimits={limits}\nfleet_limits={fleet}\n{body}\n\
             printf '%s\\n' \"$limits_state\"\n",
            args = if case.ceilings {
                "set -- --ceilings"
            } else {
                "set --"
            },
            limits = crate::util::sh_quote(case.limits),
            fleet = crate::util::sh_quote(case.fleet),
        );
        let out = Command::new("bash")
            .arg("-c")
            .arg(&harness)
            .current_dir(&*dir)
            .env("SKEIN_CGROUP_ROOT", mount_of(&dir, case))
            .env("SKEIN_BOXES_CGROUP", case.boxes_rel)
            .env("SKEIN_FLEET_LIMITS", case.fleet)
            .env("SKEIN_FLEET_GUARANTEES", case.guarantees)
            .env("MEMINFO", &k.meminfo)
            .env("DOCKER_UNIT", &k.docker_unit)
            .env("SYSTEMCTL", &k.systemctl)
            .env("SUDO", &k.sudo)
            .env("BOX_PID", "777")
            .env("DIRECT", dir.join("direct.log"))
            .output()
            .unwrap();
        assert!(out.status.success(), "the old launcher: {out:?}");
        outcome(
            &dir,
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .map(str::to_string)
                .collect(),
        )
    }

    /// The same case through [`Work`], on the [`Kernel`] skein runs with.
    fn after(case: &Case) -> Outcome {
        let dir = crate::testutil::tempdir();
        let mut k = lay_out(&dir, case);
        let named = Named::new(
            &mount_of(&dir, case),
            case.boxes_rel,
            case.fleet,
            case.guarantees,
        );
        let mut work = Work::new(named, &mut k);
        let state = match case.ceilings {
            true => {
                work.apply_fleet_ceilings();
                String::new()
            }
            false => work.place(NAME, "777", case.limits),
        };
        let said = std::mem::take(&mut work.said);
        outcome(&dir, state, said)
    }

    fn outcome(dir: &Path, state: String, said: Vec<String>) -> Outcome {
        let d = dir.to_string_lossy().into_owned();
        Outcome {
            tree: snapshot(dir),
            direct: lines(&dir.join("direct.log"), dir),
            sudo: lines(&dir.join("sudo.log"), dir),
            systemctl: lines(&dir.join("systemctl.log"), dir),
            said: said.into_iter().map(|l| l.replace(&d, "<dir>")).collect(),
            state,
        }
    }

    /// The cases: every Docker mode and boxes' tree, three trees before the start (empty, a fleet
    /// already running, this box already running), the three kinds of access, a start and
    /// `--ceilings`, with the limits, ceilings and floors varied across them; then the faults one
    /// at a time.
    fn cases() -> Vec<Case> {
        let fleets = [
            "total=26624M,skein=15975M/14377M,skein/containers=11182M/10063M,docker=max/max",
            "total=26624M,skein=15975M/14377M,docker=somethingnew/7188M",
            "skein=1000M/900M,skein/containers=600M/500M,docker=notasize/max",
        ];
        let limits = ["max=1G,high=800M,pids=512", "", "max=1G,weird=3,high=800M"];
        let guarantees = ["docker=256M,boxes=512M", "docker=x,boxes=300", "boxes=512M"];
        let mems = [13_631_488, 41_943_040, 27_262_976];
        let mut out = Vec::new();
        let mut n = 0;
        for rootless in [false, true] {
            for boxes_rel in ["", UNDER_THE_MANAGER] {
                if boxes_rel == UNDER_THE_MANAGER && !rootless {
                    continue; // `boxes_tree` names the manager only beside a rootless Docker
                }
                let boxes = if boxes_rel.is_empty() {
                    "skein"
                } else {
                    boxes_rel
                };
                for before in [
                    vec![],
                    vec![
                        "skein".to_string(),
                        "skein/containers".into(),
                        "docker".into(),
                        format!("{boxes}/other-a"),
                        format!("{boxes}/other-b"),
                    ],
                    vec![
                        "docker".to_string(),
                        format!("{boxes}/<box>/box"),
                        format!("{boxes}/<box>/box/cgroup.procs"),
                    ],
                ] {
                    for access in [Access::Owned, Access::Sudo, Access::Refused] {
                        for ceilings in [false, true] {
                            out.push(Case {
                                rootless,
                                boxes_rel,
                                before: before.clone(),
                                stuck: vec![],
                                access,
                                mount: true,
                                limits: limits[n % 3],
                                fleet: fleets[(n / 3) % 3],
                                guarantees: guarantees[(n / 2) % 3],
                                mem_kib: mems[n % 3],
                                systemctl_ok: n % 4 != 3,
                                ceilings,
                            });
                            n += 1;
                        }
                    }
                }
            }
        }
        let base = Case {
            rootless: false,
            boxes_rel: "",
            before: vec!["skein".into(), "docker".into()],
            stuck: vec![],
            access: Access::Owned,
            mount: true,
            limits: limits[0],
            fleet: fleets[0],
            guarantees: guarantees[0],
            mem_kib: mems[2],
            systemctl_ok: true,
            ceilings: false,
        };
        // No limit computed for the box.
        out.push(Case {
            limits: "",
            ..base.clone()
        });
        // No tree named, at a start and for `--ceilings`.
        for ceilings in [false, true] {
            out.push(Case {
                mount: false,
                ceilings,
                ..base.clone()
            });
        }
        // The boxes' parent will not take the controllers.
        out.push(Case {
            stuck: vec!["skein/cgroup.subtree_control".into()],
            ..base.clone()
        });
        // A limit that cannot be written, and the leaf that cannot be joined.
        out.push(Case {
            before: vec!["skein".into(), "docker".into(), "skein/<box>".into()],
            stuck: vec!["skein/<box>/memory.max".into()],
            ..base.clone()
        });
        out.push(Case {
            before: vec!["skein".into(), "skein/<box>/box".into()],
            stuck: vec!["skein/<box>/box/cgroup.procs".into()],
            ..base.clone()
        });
        // The manager absent: every slice write refused.
        for boxes_rel in ["", UNDER_THE_MANAGER] {
            out.push(Case {
                rootless: true,
                boxes_rel,
                systemctl_ok: false,
                ..base.clone()
            });
        }
        // A tree name that climbs is root's `skein`.
        out.push(Case {
            boxes_rel: "skein/../etc",
            ..base.clone()
        });
        out
    }

    /// `DIFFERENCES` 1: the slice writes the launcher skipped for want of root's cgroup of the same
    /// name, each asserted to be one (rootless, and that cgroup absent). Returns their slices, so
    /// the comparison can take them out of the new outcome and hold the rest equal.
    fn slice_writes_the_launcher_skipped(case: &Case, new: &Outcome, old: &Outcome) -> Vec<String> {
        let extra: Vec<&String> = new
            .systemctl
            .iter()
            .filter(|l| !old.systemctl.contains(l))
            .collect();
        for line in &extra {
            let slice = line.split_whitespace().nth(4).unwrap_or("");
            let name = match slice {
                "skein-containers.slice" => "skein/containers",
                "skein.slice" => "skein",
                other => panic!("an extra systemctl call for {other}: {line}"),
            };
            let had = case.before.iter().any(|b| b == name)
                || (name == "skein" && case.boxes_rel.is_empty());
            assert!(
                case.rootless && !had,
                "the new side wrote {slice} where the launcher would have too: {case:?}\n{line}"
            );
        }
        extra
            .iter()
            .map(|l| l.split_whitespace().nth(4).unwrap_or("").to_string())
            .collect()
    }

    /// **A size reads back as the kernel answers it, in bytes and rounded down to a page**, and
    /// nothing else is taken for what was written.
    ///
    /// What would make it fail: the texts compared, when no written ceiling ever reads back; or any
    /// number taken for any other.
    #[test]
    fn a_limit_reads_back_as_the_kernel_answers_it() {
        for (wrote, reads) in [
            ("1G", "1073741824\n"),
            ("1G", "1G\n"),
            ("max", "max\n"),
            ("512", "512\n"),
            // 4194305 KiB, on 16 KiB pages.
            ("4194305K", "4294967296\n"),
        ] {
            assert!(holds(wrote, reads), "{wrote} read back as {reads:?}");
        }
        for (wrote, reads) in [
            ("1G", "max\n"),
            ("1G", "2147483648\n"),
            ("1G", "1072693248\n"),
            ("512", "511\n"),
            ("512", "max\n"),
            ("1G", ""),
            ("", ""),
        ] {
            assert!(!holds(wrote, reads), "{wrote:?} taken for {reads:?}");
        }
    }

    /// **Each write's direct half writes what its `sudo` half's script writes**, so the two ways a
    /// write is made cannot drift: every [`Op`] is run once as `sh -c <script> _ <args>`, as `sudo`
    /// would run it, and once through [`Op::target`], each in a fresh cgroup-shaped directory, and
    /// the files compared.
    ///
    /// What makes it fail: a target whose file or content is not the script's, such as the boxes'
    /// parent handed `+cpu` directly and not through `sudo` (the sabotage that was run, which the
    /// comparison below cannot see because a later write to the same file replaces it).
    #[test]
    fn every_write_made_directly_is_the_one_its_script_makes() {
        let ops = |dir: &str| {
            vec![
                Op::Value {
                    value: "800M".into(),
                    file: format!("{dir}/memory.high"),
                },
                Op::Procs {
                    pid: "4242".into(),
                    file: format!("{dir}/cgroup.procs"),
                },
                Op::Delegate {
                    dir: dir.to_string(),
                },
                Op::DelegateBoxes {
                    dir: dir.to_string(),
                },
                Op::DelegateOne {
                    ctl: "cpu".into(),
                    dir: dir.to_string(),
                },
                Op::Leaf {
                    name: "cpu.weight",
                    value: "50".into(),
                    dir: dir.to_string(),
                },
                Op::Leaf {
                    name: "memory.min",
                    value: "max".into(),
                    dir: dir.to_string(),
                },
            ]
        };
        let a = crate::testutil::tempdir();
        let b = crate::testutil::tempdir();
        let (da, db) = (
            a.to_string_lossy().into_owned(),
            b.to_string_lossy().into_owned(),
        );
        for (by_script, direct) in ops(&da).into_iter().zip(ops(&db)) {
            let (script, args) = by_script.script();
            let mut sh = Command::new("sh");
            sh.args(["-c", &script]);
            if !args.is_empty() {
                sh.arg("_").args(&args);
            }
            assert!(sh.status().unwrap().success(), "{by_script:?}");
            let (file, content) = direct.target();
            std::fs::write(&file, content).unwrap();
            let name = Path::new(&file).file_name().unwrap().to_owned();
            assert_eq!(
                std::fs::read_to_string(a.join(&name)).unwrap(),
                std::fs::read_to_string(b.join(&name)).unwrap(),
                "{direct:?} writes what its script does not"
            );
            assert!(
                Path::new(&by_script.target().0).exists(),
                "{by_script:?}'s target is not the file its script wrote"
            );
        }
    }

    /// **The old launcher and `skein box-cgroup` leave the same trees, make the same `sudo` and
    /// `systemctl` calls, say the same words and record the same state**, on every case
    /// [`cases`] builds, except where [`DIFFERENCES`] says otherwise, which is asserted as
    /// itself. Both sides run the same stand-ins on a fresh copy of the same made-up tree; the
    /// old side is the launcher's blocks byte for byte, from `tests/data`.
    ///
    /// What makes it fail: any write, path, word, order or state of the module that is not the
    /// launcher's. The sabotages run: the leaf's weight written as 100, the floors divided by one
    /// more box than there are, `+memory +pids` given `+cpu` too, and the no-delegation sentence
    /// reworded; each failed here on the cases it touches.
    #[test]
    fn the_module_does_to_cgroups_what_the_launcher_did() {
        let cases = cases();
        let mut differed = 0;
        let mut reached: BTreeMap<String, usize> = BTreeMap::new();
        for (i, case) in cases.iter().enumerate() {
            let old = before(case);
            let mut new = after(case);
            let extra = slice_writes_the_launcher_skipped(case, &new, &old);
            if !extra.is_empty() {
                differed += 1;
                new.systemctl.retain(|l| old.systemctl.contains(l));
                // And the sentence a refused one said, once for each.
                if !case.systemctl_ok {
                    for slice in &extra {
                        let line = format!(
                            "skein: the containers' ceiling could not be written on {slice}"
                        );
                        if let Some(at) = new.said.iter().rposition(|l| *l == line) {
                            new.said.remove(at);
                        }
                    }
                }
            }
            // DIFFERENCES 6, asserted as itself and then taken out.
            let mut old = old;
            if let Some(asked) = old.state.strip_prefix("capped ") {
                let stuck = case.stuck.iter().any(|f| f.ends_with("/memory.max"));
                let want = match stuck {
                    true => "uncapped limit-not-written".to_string(),
                    false => {
                        let known: Vec<&str> = words(asked)
                            .into_iter()
                            .filter(|kv| *kv != "weird=3")
                            .collect();
                        format!("capped {}", known.join(","))
                    }
                };
                assert_eq!(new.state, want, "case {i}: {case:?}");
                if stuck {
                    let line = format!(
                        "skein: {NAME}'s memory.max could not be written, so that limit does not \
                         hold"
                    );
                    let at = new.said.iter().position(|l| *l == line);
                    new.said
                        .remove(at.unwrap_or_else(|| panic!("not said: {:?}", new.said)));
                }
                old.state = new.state.clone();
            }
            assert_eq!(old, new, "case {i}: {case:?}");
            let words: Vec<&str> = old.state.split_whitespace().collect();
            let state = match words.as_slice() {
                ["uncapped", why, ..] => format!("uncapped {why}"),
                [first, ..] => first.to_string(),
                [] => "none".to_string(),
            };
            *reached.entry(format!("state {state}")).or_default() += 1;
            for (seen, what) in [
                (!old.direct.is_empty(), "direct"),
                (!old.sudo.is_empty(), "sudo"),
                (!old.systemctl.is_empty(), "systemctl"),
                (old.said.iter().any(|l| l.contains("scaling")), "scaled"),
                (
                    old.said.iter().any(|l| l.contains("ignoring the ceilings")),
                    "unreadable",
                ),
                (
                    old.said
                        .iter()
                        .any(|l| l.contains("ignoring the guarantee")),
                    "bad floor",
                ),
                (old.tree.keys().any(|k| k.ends_with("memory.min")), "floors"),
            ] {
                if seen {
                    *reached.entry(what.to_string()).or_default() += 1;
                }
            }
        }
        // The cases reach every state and every kind of call, or equality says little.
        for wanted in [
            "state capped",
            "state uncapped no-limit-computed",
            "state uncapped no-cgroup-root",
            "state uncapped no-cgroup-delegation",
            "state uncapped could-not-join-cgroup",
            "state uncapped limit-not-written",
            "direct",
            "sudo",
            "systemctl",
            "scaled",
            "unreadable",
            "bad floor",
            "floors",
        ] {
            assert!(
                reached.contains_key(wanted),
                "no case reached {wanted}: {reached:?}"
            );
        }
        assert!(
            differed > 0,
            "no case reached DIFFERENCES 1, so the comparison no longer shows it"
        );
    }
}
