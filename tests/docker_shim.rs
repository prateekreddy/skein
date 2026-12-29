//! The docker shim in front of a real daemon and real compose (SKEIN-2138). What it does there rests
//! on what they do with a volume that is already made, with labels and with `inspect`'s forms, which
//! the stand-in in `src/fleet/containers.rs` can only repeat.
//!
//! **Only on GitHub's runner, and only when asked** ([`common::real_docker_allowed`]): on a fleet the
//! daemon is every box's. Two made-up boxes share it, everything made has this test's own prefix in
//! its name, and only that is removed.
//!
//! The runner's daemon is rootful with systemd's cgroups, so the containers go in the slice a
//! rootless fleet's would. What that leaves out: the `/skein/containers/<box>` path of a rootful
//! fleet's cgroupfs daemon, and any ceiling on either.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const IMAGE: &str = "alpine:3.22";
const SOCKET: &str = "unix:///var/run/docker.sock";

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The daemon, and two boxes with a shim each in front of it.
struct Real {
    dir: common::Scratch,
    /// In the name of everything made.
    prefix: String,
    a: String,
    b: String,
}

impl Real {
    fn new() -> Real {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let n = MADE.fetch_add(1, Ordering::Relaxed);
        let prefix = format!("skeinrd{}x{n}", std::process::id());
        let real = Real {
            dir: common::Scratch::exec(&format!("skein-real-docker-{n}")),
            a: format!("{prefix}-main"),
            b: format!("{prefix}-other"),
            prefix,
        };
        let docker = Command::new("sh")
            .args(["-c", "command -v docker"])
            .output()
            .unwrap();
        let docker = String::from_utf8(docker.stdout).unwrap();
        for name in [&real.a, &real.b] {
            let root = real.fleet().join(name);
            std::fs::create_dir_all(root.join("tree")).unwrap();
            std::fs::create_dir_all(root.join("home")).unwrap();
            std::fs::create_dir_all(root.join("bin")).unwrap();
            std::os::unix::fs::symlink(docker.trim(), root.join("bin/docker.real")).unwrap();
            let text = skein::fleet::binds::docker_shim(
                name,
                root.to_str().unwrap(),
                real.fleet().to_str().unwrap(),
                include_str!("../src/docker-shim.sh"),
            );
            std::fs::write(root.join("bin/docker"), text).unwrap();
        }
        let pulled = (0..3).any(|_| real.plain(&["pull", "-q", IMAGE]).status.success());
        assert!(pulled, "{IMAGE} was not pulled");
        real
    }

    fn fleet(&self) -> PathBuf {
        self.dir.path().join("fleet")
    }

    fn tree(&self, name: &str) -> PathBuf {
        self.fleet().join(name).join("tree")
    }

    fn run(&self, command: Command, args: &[&str]) -> Output {
        self.run_in(&self.tree(&self.a), command, args)
    }

    fn run_in(&self, at: &Path, mut command: Command, args: &[&str]) -> Output {
        command
            .args(args)
            .env("DOCKER_HOST", SOCKET)
            .env_remove("SKEIN_DOCKER_ANY_BOX")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("COMPOSE_PROJECT_NAME")
            .env_remove("COMPOSE_ENV_FILES")
            .current_dir(at)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// `docker <args>` with no shim.
    fn plain(&self, args: &[&str]) -> Output {
        self.run(Command::new("docker"), args)
    }

    /// What `docker <args>` prints with no shim, which must succeed.
    fn asks(&self, args: &[&str]) -> String {
        let out = self.plain(args);
        assert!(out.status.success(), "docker {args:?}: {}", said(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn there(&self, kind: &str, name: &str) -> bool {
        self.plain(&[kind, "inspect", name]).status.success()
    }

    fn shim(&self, name: &str, args: &[&str]) -> Output {
        let root = self.fleet().join(name);
        let mut command = Command::new("sh");
        command.arg(root.join("bin/docker"));
        command.env("HOME", root.join("home"));
        self.run(command, args)
    }

    /// `docker <args>` in box `name` runs, and nothing it says is a warning or a question. What it
    /// said.
    fn passes(&self, name: &str, args: &[&str]) -> String {
        let out = self.shim(name, args);
        let said = said(&out);
        assert!(out.status.success(), "docker {args:?} in {name}: {said}");
        for bad in [
            "skein:",
            "level=warning",
            "WARN",
            "already exists",
            "match configuration",
        ] {
            assert!(!said.contains(bad), "docker {args:?} in {name}: {said}");
        }
        said
    }

    /// `docker <args>` in box `name` is refused by the shim, which says `whose`.
    fn refused(&self, name: &str, args: &[&str], whose: &str) {
        let out = self.shim(name, args);
        let said = said(&out);
        assert!(
            !out.status.success()
                && said.contains("skein: not run")
                && said.contains(whose)
                && said.contains("SKEIN_DOCKER_ANY_BOX=1 docker "),
            "docker {args:?} in {name}, wanted `{whose}`: {said}"
        );
    }

    /// The box a volume or network says it is of.
    fn label(&self, kind: &str, name: &str) -> String {
        self.asks(&[
            kind,
            "inspect",
            "--format",
            "{{index .Labels \"skein.box\"}}",
            name,
        ])
    }

    fn created(&self, volume: &str) -> String {
        self.asks(&["volume", "inspect", "--format", "{{.CreatedAt}}", volume])
    }

    /// A compose file in box A's checkout, and `compose` with it named and the project's name.
    fn stack(&self, services: &str) -> Stack<'_> {
        let at = self.tree(&self.a).join("compose.yaml");
        std::fs::write(&at, services).unwrap();
        Stack {
            real: self,
            file: at.to_str().unwrap().to_string(),
            project: self.prefix.clone(),
        }
    }

    /// An image with a file at `/x/seed`, built by box A with the name `tag`.
    fn builds(&self, tag: &str) {
        let at = self.tree(&self.a).join("img");
        write_image(&at, &self.prefix);
        self.passes(&self.a, &["build", "-q", "-t", tag, at.to_str().unwrap()]);
    }
}

/// `what` is in the image, so one test's is not another's under a second name.
fn write_image(at: &Path, what: &str) {
    std::fs::create_dir_all(at).unwrap();
    std::fs::write(
        at.join("Dockerfile"),
        format!("FROM {IMAGE}\nRUN mkdir /x && echo seeded > /x/seed && echo {what} > /what\n"),
    )
    .unwrap();
}

impl Drop for Real {
    fn drop(&mut self) {
        let named = format!("name={}", self.prefix);
        let tagged = format!("reference={}*", self.prefix);
        for (list, remove) in [
            (vec!["ps", "-aq", "--filter", &named], vec!["rm", "-fv"]),
            (
                vec!["volume", "ls", "-q", "--filter", &named],
                vec!["volume", "rm", "-f"],
            ),
            (
                vec!["network", "ls", "-q", "--filter", &named],
                vec!["network", "rm"],
            ),
            (vec!["images", "-q", "--filter", &tagged], vec!["rmi", "-f"]),
        ] {
            let found = String::from_utf8(self.plain(&list).stdout).unwrap_or_default();
            let found: Vec<&str> = found.split_whitespace().collect();
            if !found.is_empty() {
                self.plain(&[remove, found].concat());
            }
        }
    }
}

struct Stack<'a> {
    real: &'a Real,
    file: String,
    project: String,
}

impl Stack<'_> {
    fn args<'s>(&'s self, rest: &[&'s str]) -> Vec<&'s str> {
        [&["compose", "-f", &self.file, "-p", &self.project], rest].concat()
    }

    fn passes(&self, name: &str, rest: &[&str]) -> String {
        self.real.passes(name, &self.args(rest))
    }

    fn refused(&self, name: &str, rest: &[&str], whose: &str) {
        self.real.refused(name, &self.args(rest), whose);
    }

    fn writes(&self, word: &str) {
        let script = format!("echo {word} > /data/kept");
        self.real
            .asks(&self.args(&["exec", "-T", "db", "sh", "-c", &script]));
    }

    fn reads(&self) -> String {
        self.real
            .asks(&self.args(&["exec", "-T", "db", "cat", "/data/kept"]))
    }
}

const CANNOT: &str =
    "this is not GitHub's runner with $SKEIN_TEST_REAL_DOCKER=1, and anywhere else \
                      the Docker daemon is not a test's to change";

fn one_service() -> String {
    format!(
        "services:\n  db:\n    image: {IMAGE}\n    command: sleep 600\n    init: true\n    \
         volumes: [\"data:/data\"]\nvolumes:\n  data:\n"
    )
}

/// **A stack started through the shim keeps its data across `down` and `up`, and its volume says
/// whose it is**, with nothing said by compose of a volume it did not make; `down -v` then removes it
/// for its box and is refused for the other, whether or not a container is left.
///
/// What would make it fail: the volume made without compose's project label (compose warns), made
/// with a config hash that is not its own (compose asks to make it again), or not labelled.
#[test]
fn a_stack_keeps_its_data_and_only_its_box_takes_it_down_with_volumes() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let (a, b) = (&real.a, &real.b);
    let stack = real.stack(&one_service());
    let volume = format!("{}_data", real.prefix);

    stack.passes(a, &["up", "-d"]);
    assert_eq!(&real.label("volume", &volume), a);
    stack.writes("first");
    let made = real.created(&volume);
    stack.refused(b, &["down", "-v"], &format!("(box {a})"));
    stack.passes(a, &["down"]);
    stack.refused(b, &["down", "-v"], &format!("{volume} (box {a})"));
    stack.passes(a, &["up", "-d"]);
    assert_eq!(stack.reads(), "first");
    assert_eq!(real.created(&volume), made, "the volume was made again");

    stack.passes(a, &["down", "-v"]);
    assert!(!real.there("volume", &volume), "{volume} is still there");
    // And after a plain `down`, when no container is left.
    stack.passes(a, &["up", "-d"]);
    stack.passes(a, &["down"]);
    stack.passes(a, &["down", "-v"]);
    assert!(!real.there("volume", &volume), "{volume} is still there");
}

/// **A stack made by plain compose, before the shim labelled volumes, goes on as it was**: its
/// volume is not made again, compose asks nothing, and its box, told by the folder it was started
/// in, removes it, also after a plain `down`. The other box does not.
///
/// What would make it fail: a label put on the volume through the compose file, which compose would
/// answer by offering to make it again; or the volume not noted before its last container goes.
#[test]
fn a_stack_from_before_the_shim_keeps_its_volume_and_its_box() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let (a, b) = (&real.a, &real.b);
    let stack = real.stack(&one_service());
    let volume = format!("{}_data", real.prefix);

    real.asks(&stack.args(&["up", "-d"]));
    stack.writes("before");
    let made = real.created(&volume);
    stack.refused(b, &["down", "-v"], &format!("(box {a})"));
    real.refused(
        b,
        &["volume", "rm", &volume],
        &format!("{volume} (box {a})"),
    );

    stack.passes(a, &["up", "-d"]);
    assert_eq!(stack.reads(), "before");
    assert_eq!(real.created(&volume), made, "the volume was made again");
    stack.passes(a, &["down"]);
    stack.passes(a, &["up", "-d"]);
    assert_eq!(stack.reads(), "before");
    assert_eq!(real.created(&volume), made, "the volume was made again");

    stack.passes(a, &["down"]);
    stack.refused(b, &["down", "-v"], &format!("{volume} (no box"));
    stack.passes(a, &["down", "-v"]);
    assert!(!real.there("volume", &volume), "{volume} is still there");
}

/// **A volume `docker run` names is labelled and still starts with what the image has there**, and a
/// `--rm` container leaves one its box can remove.
///
/// What would make it fail: a volume made beforehand being treated as one already filled, or the
/// label missing.
#[test]
fn a_volume_named_in_a_run_gets_the_images_content_and_the_label() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let (a, b) = (&real.a, &real.b);
    let image = format!("{}-seeded", real.prefix);
    real.builds(&image);
    for (n, how) in [
        ["-v", "NAME:/x"],
        ["--mount", "type=volume,source=NAME,target=/x"],
    ]
    .iter()
    .enumerate()
    {
        let volume = format!("{}-v{n}", real.prefix);
        let how = [how[0], &how[1].replace("NAME", &volume)];
        let args = ["run", "--rm", how[0], how[1], &image, "cat", "/x/seed"];
        assert_eq!(real.passes(a, &args).trim(), "seeded", "{args:?}");
        assert_eq!(&real.label("volume", &volume), a);
        real.refused(
            b,
            &["volume", "rm", &volume],
            &format!("{volume} (box {a})"),
        );
        real.passes(a, &["volume", "rm", &volume]);
        assert!(!real.there("volume", &volume));
    }
}

/// **A box removes its own volumes, networks and images, and not another's**, each told by its
/// label, by the containers that use it, or by the box's own note of the name.
///
/// What would make it fail: a filter or an `inspect` form that this docker does not answer as the
/// shim reads it.
#[test]
fn a_box_removes_its_own_volume_network_and_image_and_not_anothers() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let (a, b) = (&real.a, &real.b);
    let p = &real.prefix;
    let its = format!("(box {a})");

    // By label.
    for kind in ["volume", "network"] {
        let name = format!("{p}-{kind}");
        real.passes(a, &[kind, "create", &name]);
        assert_eq!(&real.label(kind, &name), a);
        real.refused(b, &[kind, "rm", &name], &its);
        real.passes(a, &[kind, "rm", &name]);
        assert!(!real.there(kind, &name));
    }

    // By the container that uses each, stopped as well as running.
    let (volume, network, image) = (format!("{p}-uv"), format!("{p}-un"), format!("{p}-ui"));
    let container = format!("{p}-c");
    real.asks(&["volume", "create", &volume]);
    real.asks(&["network", "create", &network]);
    let nobodys = real.tree(a).join("nobodys");
    write_image(&nobodys, &image);
    real.asks(&["build", "-q", "-t", &image, nobodys.to_str().unwrap()]);
    real.builds(&format!("{p}-own"));
    let own = format!("{p}-own");
    let mount = format!("{volume}:/data");
    real.passes(
        a,
        &[
            "run",
            "-d",
            "--init",
            "--name",
            &container,
            "-v",
            &mount,
            "--network",
            &network,
            &own,
            "sleep",
            "600",
        ],
    );
    for _ in ["running", "stopped"] {
        real.refused(b, &["volume", "rm", &volume], &its);
        real.refused(b, &["network", "rm", &network], &its);
        real.refused(b, &["rmi", &own], &its);
        real.passes(a, &["stop", "-t", "1", &container]);
    }
    real.passes(a, &["rm", &container]);
    real.passes(a, &["volume", "rm", &volume]);
    assert!(!real.there("volume", &volume));
    real.refused(a, &["network", "rm", &network], "(no box");

    // Images by the names the box gave, and one nobody can be named for.
    real.refused(a, &["rmi", &image], "(no box");
    let other = format!("{p}-again");
    real.passes(a, &["tag", &own, &other]);
    for name in [&other, &own] {
        real.refused(b, &["rmi", name], "(no box");
        real.passes(a, &["rmi", name]);
        assert!(!real.there("image", name));
    }

    // One image under a name of each box's: only the name goes, whoever's container is made from it.
    let context = real.tree(a).join("img");
    let theirs = format!("{p}-theirs");
    real.builds(&own);
    real.passes(
        b,
        &["build", "-q", "-t", &theirs, context.to_str().unwrap()],
    );
    let id = |name: &str| real.asks(&["image", "inspect", "--format", "{{.ID}}", name]);
    assert_eq!(id(&own), id(&theirs), "the two builds made two images");
    let used = format!("{p}-used");
    real.passes(
        b,
        &[
            "run", "-d", "--init", "--name", &used, &theirs, "sleep", "600",
        ],
    );
    real.refused(a, &["rmi", &theirs], &format!("(box {b})"));
    real.passes(a, &["rmi", &own]);
    assert!(real.there("image", &theirs) && !real.there("image", &own));
    real.passes(b, &["rm", "-f", &used]);
    real.passes(b, &["rmi", &theirs]);

    // One that another box's image was committed on, with a container of that.
    real.builds(&own);
    real.passes(b, &["run", "--name", &used, &own, "touch", "/upper"]);
    real.passes(b, &["commit", &used, &theirs]);
    real.passes(b, &["rm", &used]);
    real.passes(
        b,
        &[
            "run", "-d", "--init", "--name", &used, &theirs, "sleep", "600",
        ],
    );
    real.passes(a, &["rmi", &own]);
    assert!(!real.there("image", &own));

    let hello = "hello-world:latest";
    if !real.there("image", hello) {
        real.passes(a, &["pull", "-q", hello]);
        real.refused(b, &["rmi", hello], "(no box");
        real.passes(a, &["rmi", hello]);
        assert!(!real.there("image", hello));
    }
}

/// **A compose file with more in it works as it does without the shim**: a volume with driver
/// settings, one from outside the project, a service behind a profile with a volume of its own, and a
/// service that is built. `down -v --rmi local` leaves nothing but the outside volume.
///
/// What would make it fail: a volume with settings made without them; the outside one labelled or
/// removed; a volume made for a profile that is off and then left behind; or the built image not
/// known as the box's.
#[test]
fn a_compose_file_with_settings_profiles_and_a_build_works() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let (a, b) = (&real.a, &real.b);
    let p = &real.prefix;
    let device = real.dir.path().join("device");
    std::fs::create_dir_all(&device).unwrap();
    std::fs::write(device.join("given"), "from the device\n").unwrap();
    let outside = format!("{p}-outside");
    real.asks(&["volume", "create", &outside]);
    write_image(&real.tree(a).join("img"), p);
    let stack = real.stack(&format!(
        "services:\n  \
           db:\n    image: {IMAGE}\n    command: sleep 600\n    init: true\n    \
             volumes: [\"data:/data\", \"tuned:/tuned\", \"outside:/outside\"]\n  \
           made:\n    build: ./img\n    command: sleep 600\n    init: true\n    \
             volumes: [\"seeded:/x\"]\n  \
           extra:\n    image: {IMAGE}\n    command: sleep 600\n    init: true\n    \
             profiles: [more]\n    volumes: [\"spare:/spare\"]\n\
         volumes:\n  data:\n  seeded:\n  spare:\n  \
           tuned:\n    driver: local\n    driver_opts:\n      type: none\n      o: bind\n      \
             device: {device}\n  \
           outside:\n    external: true\n    name: {outside}\n",
        device = device.display(),
    ));
    let held = || -> Vec<String> {
        let named = format!("name={p}");
        let all = real.asks(&["volume", "ls", "-q", "--filter", &named]);
        let mut all: Vec<String> = all.lines().map(String::from).collect();
        all.sort();
        all
    };

    let exec =
        |service: &str, file: &str| real.asks(&stack.args(&["exec", "-T", service, "cat", file]));
    for profile in [&[][..], &["--profile", "more"][..]] {
        let with = |rest: &[&'static str]| -> Vec<&'static str> { [profile, rest].concat() };
        stack.passes(a, &with(&["up", "-d", "--build"]));
        assert_eq!(exec("db", "/tuned/given"), "from the device");
        assert_eq!(exec("made", "/x/seed"), "seeded");
        let running = real.asks(&stack.args(&["ps", "--services"]));
        assert_eq!(running.contains("extra"), !profile.is_empty(), "{running}");
        assert_eq!(real.label("volume", &outside), "");
        assert_eq!(&real.label("volume", &format!("{p}_data")), a);

        stack.refused(
            b,
            &with(&["down", "-v", "--rmi", "local"]),
            &format!("(box {a})"),
        );
        stack.passes(a, &with(&["down"]));
        stack.refused(b, &with(&["down", "-v"]), &format!("{p}_data (box {a})"));
        stack.passes(a, &with(&["up", "-d"]));
        stack.passes(a, &with(&["down", "-v", "--rmi", "local"]));
        assert_eq!(held(), [outside.as_str()], "with {profile:?}");
        assert!(
            !real.there("image", &format!("{p}-made")),
            "the built image"
        );
    }
    assert!(device.join("given").exists());

    // A service whose profile is off, named in the command.
    let spare = format!("{p}_spare");
    stack.passes(a, &["run", "--rm", "-T", "extra", "touch", "/spare/x"]);
    assert_eq!(&real.label("volume", &spare), a);
    real.refused(b, &["volume", "rm", &spare], &format!("(box {a})"));
    stack.passes(a, &["--profile", "more", "down", "-v"]);
    assert_eq!(held(), [outside.as_str()]);
}

/// One box's folder with a compose file, whose name every box's has, and `docker compose` typed there
/// with no name given.
struct Folder<'a> {
    real: &'a Real,
    name: &'a str,
    at: PathBuf,
}

impl<'a> Folder<'a> {
    fn new(real: &'a Real, name: &'a str, file: &str) -> Folder<'a> {
        let at = real.tree(name).join(format!("{}app", real.prefix));
        std::fs::create_dir_all(at.join("sub")).unwrap();
        std::fs::write(at.join("compose.yaml"), file).unwrap();
        Folder { real, name, at }
    }

    /// `docker compose <args>` in `below`, with `env` as well.
    fn typed(&self, below: &str, env: &[(&str, &str)], args: &[&str]) -> String {
        let root = self.real.fleet().join(self.name);
        let mut command = Command::new("sh");
        command.arg(root.join("bin/docker")).arg("compose");
        // The run takes the variable away first, so it is given behind that.
        if !env.is_empty() {
            command = Command::new("env");
            command.args(env.iter().map(|(k, v)| format!("{k}={v}")));
            command
                .arg("sh")
                .arg(root.join("bin/docker"))
                .arg("compose");
        }
        command.env("HOME", root.join("home"));
        let out = self.real.run_in(&self.at.join(below), command, args);
        let said = said(&out);
        assert!(
            out.status.success() && !said.contains("skein:") && !said.contains("level=warning"),
            "docker compose {args:?} in {}: {said}",
            self.name
        );
        said
    }

    fn does(&self, args: &[&str]) -> String {
        self.typed("", &[], args)
    }

    fn writes(&self, word: &str) {
        let script = format!("echo {word} > /data/kept");
        self.does(&["exec", "-T", "db", "sh", "-c", &script]);
    }

    fn reads(&self) -> String {
        let script = "cat /data/kept 2>/dev/null || echo nothing";
        let said = self.does(&["exec", "-T", "db", "sh", "-c", script]);
        said.trim().to_string()
    }
}

/// **Two boxes whose compose files are in folders of one name have a stack each** (SKEIN-2194): each
/// box's own data, whether or not the other's stack is up, and every command finds the stack its
/// `up` made, from the folder, from one below it and with the file named.
///
/// What would make it fail: compose left to name both after the folder; or a name one command works
/// out and another does not.
#[test]
fn two_boxes_with_folders_of_one_name_have_a_stack_each() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let a = Folder::new(&real, &real.a, &one_service());
    let b = Folder::new(&real, &real.b, &one_service());

    a.does(&["up", "-d"]);
    a.writes("first");
    a.does(&["down"]);
    b.does(&["up", "-d"]);
    assert_eq!(b.reads(), "nothing", "one box was given the other's data");
    b.writes("second");

    // Both up at once, and each way of saying it reaches the box's own.
    a.does(&["up", "-d"]);
    assert_eq!(a.reads(), "first");
    let file = a.at.join("compose.yaml");
    for (below, before) in [
        ("", &[][..]),
        ("sub", &[][..]),
        ("sub", &["-f", file.to_str().unwrap()][..]),
        ("sub", &["--project-directory", ".."][..]),
    ] {
        let ids = a.typed(below, &[], &[before, &["ps", "-q"]].concat());
        assert_eq!(ids, a.does(&["ps", "-q"]), "{before:?} in `{below}`");
        assert_eq!(ids.lines().count(), 1, "{ids}");
    }
    assert_ne!(a.does(&["ps", "-q"]), b.does(&["ps", "-q"]));

    a.does(&["down", "-v"]);
    assert_eq!(b.reads(), "second");
    b.does(&["down"]);
    b.does(&["up", "-d"]);
    assert_eq!(b.reads(), "second");
}

/// **A stack a box has under the folder's name stays its stack**, as long as a container or a volume
/// of it is the box's, and the other box is not given it.
///
/// What would make it fail: the box's own name taken while the old stack is there (its data seems
/// gone), or taken once a plain `down` has left only the volume.
#[test]
fn a_stack_under_the_folders_name_stays_with_its_box() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let a = Folder::new(&real, &real.a, &one_service());
    let b = Folder::new(&real, &real.b, &one_service());
    let old = format!("{}app", real.prefix);

    // As compose alone starts it: no label of skein's, and the folder's name.
    let up = real.run_in(&a.at, Command::new("docker"), &["compose", "up", "-d"]);
    assert!(up.status.success(), "{}", said(&up));
    let volume = format!("{old}_data");
    assert_eq!(real.label("volume", &volume), "");
    a.writes("before");
    b.does(&["up", "-d"]);
    assert_eq!(b.reads(), "nothing", "one box was given the other's data");
    b.writes("second");

    for _ in 0..2 {
        a.does(&["up", "-d"]);
        assert_eq!(a.reads(), "before");
        a.does(&["down"]);
    }
    a.does(&["down", "-v"]);
    assert!(!real.there("volume", &volume), "{volume} is still there");
    assert_eq!(b.reads(), "second");
    // With nothing left of it, the next is the box's own.
    a.does(&["up", "-d"]);
    assert!(!real.there("volume", &volume), "{volume} was made again");
}

/// **A name somebody chose is left alone**, though it is the folder's: with `-p`, in the
/// environment, in `.env`, or in the file.
///
/// What would make it fail: the box's name put over any of them.
#[test]
fn a_project_name_somebody_chose_is_left_alone() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let a = Folder::new(&real, &real.a, &one_service());
    let name = format!("{}app", real.prefix);
    let named = |env: &[(&str, &str)], below: &str, args: &[&str]| {
        let said = a.typed(below, env, &[args, &["config"]].concat());
        said.lines().next().unwrap().to_string()
    };
    let chosen = format!("name: {name}");
    assert_ne!(named(&[], "", &[]), chosen, "nobody chose one here");
    assert_eq!(named(&[], "", &["-p", &name]), chosen);
    assert_eq!(named(&[("COMPOSE_PROJECT_NAME", &name)], "", &[]), chosen);
    for at in [".env", "sub/.env"] {
        std::fs::write(a.at.join(at), format!("COMPOSE_PROJECT_NAME={name}\n")).unwrap();
        let below = at.trim_end_matches(".env");
        assert_eq!(named(&[], below, &[]), chosen, "{at}");
        std::fs::remove_file(a.at.join(at)).unwrap();
    }
    let file = format!("name: {name}\n{}", one_service());
    std::fs::write(a.at.join("compose.yaml"), file).unwrap();
    assert_eq!(named(&[], "", &[]), chosen, "in the file");
}

/// **An old volume nobody can place is asked about, and each line it says does what it says**
/// (SKEIN-2198): the first brings the old data back, the second starts empty and leaves it there.
///
/// What would make it fail: the volume used without a word, or an answer that is not kept after a
/// plain `down`.
#[test]
fn an_old_volume_nobody_can_place_is_asked_about() {
    if !common::real_docker_allowed() {
        return common::skip(CANNOT);
    }
    let mut pins = common::env_pins();
    pins.set("SKEIN_TEST_DOCKER_ROOTLESS", "1");
    let real = Real::new();
    let a = Folder::new(&real, &real.a, &one_service());
    let old = format!("{}app", real.prefix);
    // As compose alone made it and took it down: a volume, and nothing to say whose.
    let plainly = |args: &[&str]| {
        let out = real.run_in(&a.at, Command::new("docker"), args);
        assert!(out.status.success(), "{args:?}: {}", said(&out));
    };
    plainly(&["compose", "up", "-d"]);
    let write = "echo before > /data/kept";
    plainly(&["compose", "exec", "-T", "db", "sh", "-c", write]);
    plainly(&["compose", "down"]);

    let root = real.fleet().join(&real.a);
    let mut command = Command::new("sh");
    command.arg(root.join("bin/docker"));
    command.env("HOME", root.join("home"));
    let out = real.run_in(&a.at, command, &["compose", "up", "-d"]);
    let text = said(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains(&format!("\n  {old}_data\n")), "{text}");
    let names: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("  COMPOSE_PROJECT_NAME="))
        .filter_map(|l| l.strip_suffix(" docker compose up -d"))
        .collect();
    assert_eq!(names.len(), 2, "{text}");
    assert_eq!(names[0], old);

    for (name, wants) in [(names[1], "nothing"), (names[0], "before")] {
        a.typed("", &[("COMPOSE_PROJECT_NAME", name)], &["up", "-d"]);
        for _ in 0..2 {
            assert_eq!(a.reads(), wants, "{name}");
            a.does(&["down"]);
            a.does(&["up", "-d"]);
        }
        a.does(&["down", "-v"]);
    }
    assert!(!real.there("volume", &format!("{old}_data")));
}
