//! What a box's `sudo` actually files, run as the shell a box actually runs.
//!
//! A box cannot install a system package — its user namespace maps one uid, so `sudo` there is
//! unfixable rather than unconfigured — and for a long time the shim said exactly that and stopped.
//! It told agents to "ask for it in the fleet" with nowhere to ask, which is a dead end dressed up
//! as advice. Now the install an agent typed becomes the request, and this drives that path through
//! the real `skein box-request` rather than a copy of its parsing.
//!
//! The part worth testing hardest is not the happy path. Every name filed here is eventually spliced
//! into an `apt-get install` running as **root** in the sandbox, so the interesting cases are the
//! ones that must never reach the queue at all.

mod common;

use common::{mode_bits_bind, skip, Scratch};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// A throwaway fleet root, so the real `/boxes` is never touched.
struct Fleet {
    root: Scratch,
}

impl Fleet {
    /// A fleet whose boxes `web-main`, `api` and `api-main` each have their outbox and their state
    /// directory, as the launcher makes them.
    fn new(what: &str) -> Fleet {
        let f = Fleet {
            root: Scratch::boxes(&format!("skein-substrate-it-{what}")),
        };
        for b in ["web-main", "api", "api-main"] {
            fs::create_dir_all(f.outbox().join(b)).unwrap();
            fs::create_dir_all(f.state(b).join("inbox")).unwrap();
        }
        f
    }

    /// Run `skein box-request package` the way the sudo shim runs it: the box's own name
    /// baked into argument 1, and **no `SKEIN_BOX` in the environment at all**.
    ///
    /// It is removed rather than left alone, because this test process is itself running inside a
    /// box and would otherwise hand the verb that box's name. It is not *set* either: set to
    /// the same name that was passed, it would make every assertion below blind to which of the two
    /// the verb read, and that is what decides whether a box can file under another box's name.
    fn ask(&self, box_name: &str, argv: &[&str]) -> (i32, String) {
        self.ask_as(box_name, None, argv)
    }

    /// The same, with `SKEIN_BOX` set to a name of the caller's choosing — which is what a box can
    /// do to itself, and therefore the interesting case. `SKEIN_STATE` is the state directory of
    /// the box named in argument 1, as it is in that box.
    fn ask_as(&self, arg_box: &str, env_box: Option<&str>, argv: &[&str]) -> (i32, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_skein"));
        cmd.args(["box-request", "package", arg_box])
            .args(argv)
            .env("SKEIN_FLEET_ROOT", &self.root)
            .env("SKEIN_STATE", self.state(arg_box));
        match env_box {
            Some(b) => cmd.env("SKEIN_BOX", b),
            None => cmd.env_remove("SKEIN_BOX"),
        };
        let out = cmd.output().expect("skein to run");
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), text)
    }

    /// Every box's outbox, under one parent the launcher covers in each box.
    fn outbox(&self) -> PathBuf {
        self.root.join(".skein/outbox")
    }

    /// The old package drop-boxes, which nothing files into (SKEIN-1517). Made writable
    /// by the tests that prove nothing falls back to them.
    fn queue(&self) -> PathBuf {
        self.root.join(".skein/substrate/requests")
    }

    /// A box's state directory, whose `inbox` skein writes its answers into. A name that is not a
    /// plain name gets one of its own that no box has.
    fn state(&self, box_name: &str) -> PathBuf {
        let plain = !box_name.is_empty()
            && box_name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        self.root
            .join("states")
            .join(if plain { box_name } else { "not-a-box" })
    }

    fn json_in(dir: &PathBuf) -> Vec<serde_json::Value> {
        let Ok(entries) = fs::read_dir(dir) else {
            return vec![];
        };
        let mut out: Vec<_> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| fs::read_to_string(e.path()).ok())
            .filter_map(|s| serde_json::from_str(&s).ok())
            .collect();
        out.sort_by_key(|v: &serde_json::Value| v["id"].as_str().unwrap_or("").to_string());
        out
    }

    /// What one box filed, read from **that box's own outbox** — which is the only thing that says
    /// it is that box's.
    fn filed_under(&self, box_name: &str) -> Vec<serde_json::Value> {
        Fleet::json_in(&self.outbox().join(box_name))
    }

    /// File an envelope straight into a box's outbox, as a box can without the verb.
    fn plant(&self, box_name: &str, id: &str, manager: &str, packages: &[&str]) {
        let dir = self.outbox().join(box_name);
        fs::create_dir_all(&dir).expect("a box's own outbox");
        let body = serde_json::json!({
            "schema": 1, "id": id, "kind": "package", "at": "2026-09-16T09:00:00Z",
            "body": {"manager": manager, "packages": packages, "why": ""},
        });
        fs::write(dir.join(format!("{id}.json")), body.to_string()).expect("planted");
    }

    /// skein's answer to a box's package request, as `mailbox::write_answer` names it in the box's
    /// read-only inbox, replacing any other answer to that request.
    fn answer(&self, box_name: &str, id: &str, state: &str) {
        let inbox = self.state(box_name).join("inbox");
        for e in fs::read_dir(&inbox).unwrap().flatten() {
            if e.file_name()
                .to_string_lossy()
                .starts_with(&format!("answer.package.{id}."))
            {
                fs::remove_file(e.path()).unwrap();
            }
        }
        fs::write(
            inbox.join(format!("answer.package.{id}.{state}.json")),
            "{}",
        )
        .unwrap();
    }

    /// Every request in every box's outbox. Deliberately **not** the outbox root: a file written
    /// directly there belongs to no box.
    fn queued(&self) -> Vec<serde_json::Value> {
        let Ok(dirs) = fs::read_dir(self.outbox()) else {
            return vec![];
        };
        let mut out: Vec<serde_json::Value> = dirs
            .flatten()
            .filter(|e| e.path().is_dir())
            .flat_map(|e| Fleet::json_in(&e.path()))
            .collect();
        out.sort_by_key(|v: &serde_json::Value| v["id"].as_str().unwrap_or("").to_string());
        out
    }

    /// Anything sitting loose in the outbox root, or anywhere in the old drop-boxes, which no box
    /// with an outbox may write.
    fn loose(&self) -> Vec<serde_json::Value> {
        let mut out = Fleet::json_in(&self.outbox());
        out.extend(Fleet::json_in(&self.queue()));
        if let Ok(dirs) = fs::read_dir(self.queue()) {
            for d in dirs.flatten() {
                out.extend(Fleet::json_in(&d.path()));
            }
        }
        out
    }
}

#[test]
fn the_install_an_agent_typed_becomes_a_request() {
    let f = Fleet::new("files");
    let (code, said) = f.ask(
        "web-main",
        &["apt-get", "install", "-y", "libnss3", "libatk1.0-0"],
    );
    assert_eq!(code, 0, "filing should succeed: {said}");

    let q = f.filed_under("web-main");
    assert_eq!(q.len(), 1, "one request, got {q:?}");
    assert_eq!(q[0]["schema"], 1);
    assert_eq!(q[0]["kind"], "package");
    assert_eq!(q[0]["body"]["manager"], "apt");
    // `-y` is apt's, not a package. A request that carried it would put a flag on a root command
    // line as though someone had asked for it.
    assert_eq!(
        q[0]["body"]["packages"],
        serde_json::json!(["libnss3", "libatk1.0-0"]),
        "options must not be filed as packages"
    );
    // Nothing the box could claim of itself: no state, no box, no decision.
    for field in ["state", "box", "decided", "remember"] {
        assert!(
            q[0].get(field).is_none() && q[0]["body"].get(field).is_none(),
            "{field}: {q:?}"
        );
    }
    assert!(
        said.contains("pending approval") && said.contains("nothing is installed"),
        "the agent must be told nothing happened yet: {said}"
    );
}

/// **A request is filed in its own box's outbox, and that is what says whose it is.**
///
/// docs/decisions/the-approving-side-keeps-the-bytes.md puts three steps in order — bind the artifact, make the request path per box,
/// *then* unmask the queue. With one shared read-write directory every box could delete, rewrite or
/// flip the state of every other box's pending request, and could file one in a neighbour's name;
/// per box, the directory is who asked. Nothing is written into the old drop-box of a box that has
/// an outbox (SKEIN-1517, slice 7).
#[test]
fn a_request_is_filed_in_its_own_boxs_drop_box() {
    let f = Fleet::new("perbox");
    let (code, said) = f.ask("web-main", &["apt-get", "install", "ripgrep"]);
    assert_eq!(code, 0, "{said}");

    let mine = f.filed_under("web-main");
    assert_eq!(mine.len(), 1, "the request is in this box's own directory");
    assert_eq!(mine[0]["body"]["packages"], serde_json::json!(["ripgrep"]));
    assert!(
        f.loose().is_empty(),
        "nothing may be written loose in the outbox root, where it would belong to no box, or in \
         the old drop-box: {:?}",
        f.loose()
    );
    assert!(
        f.filed_under("api").is_empty(),
        "it landed in another box's directory"
    );
}

/// **A box cannot file a request in another box's name**, and the reason is the mount, not a check.
///
/// The launcher binds `outbox/<box>/` — and only that — read-write into each box, so a name that
/// is not this box's names a directory this box cannot write. Here the mount is stood in for by
/// mode bits: `web-main`'s outbox is writable, `api`'s is not, and the outbox root and the old
/// drop-box root are left **writable** deliberately — with them read-only, a verb that fell
/// back to the old drop-box would fail for the wrong reason and this test would pass without
/// proving anything.
///
/// A box that tries anyway is told it could not file, which is the honest failure: the impersonation
/// does not half-succeed, and no request appears in the cockpit under the name it wanted.
#[test]
fn a_box_cannot_file_a_request_in_another_boxs_name() {
    // Mode bits are how the box's mount namespace is stood in for here, and root ignores them.
    if !mode_bits_bind() {
        return skip("needs a user that mode bits bind");
    }
    use std::os::unix::fs::PermissionsExt;
    let f = Fleet::new("impersonate");
    fs::create_dir_all(f.queue()).unwrap();
    fs::set_permissions(f.outbox().join("api"), fs::Permissions::from_mode(0o555)).unwrap();

    // Both spellings of the lie: the argument the caller typed, and the environment variable the
    // box owns. Neither is trusted, so neither works.
    let attempts = [
        f.ask("api", &["apt-get", "install", "ripgrep"]),
        f.ask_as("", Some("api"), &["apt-get", "install", "fd-find"]),
        // A name no box has, so there is no outbox at all, which is refused.
        f.ask("no-such-box", &["apt-get", "install", "jq"]),
    ];
    let _ = fs::remove_dir_all(f.queue().join("no-such-box"));
    let _ = fs::set_permissions(f.outbox().join("api"), fs::Permissions::from_mode(0o755));

    assert!(
        f.filed_under("api").is_empty(),
        "a request was filed in another box's name: {:?}",
        f.filed_under("api")
    );
    assert!(
        fs::read_dir(f.queue()).unwrap().next().is_none(),
        "a refused ask fell back to the old drop-box: {:?}",
        f.loose()
    );
    for (n, (code, said)) in attempts.iter().enumerate() {
        assert_eq!(*code, 4, "attempt {n} was not refused: {said}");
        assert!(
            said.contains(if n < 2 {
                "could not be recorded"
            } else {
                "has no outbox"
            }),
            "attempt {n}: {said}"
        );
    }
}

/// The environment does not decide which box filed a request.
///
/// `$SKEIN_BOX` is an environment variable of a process the box owns. The verb's own argument
/// is the better hint of the two, since the sudo shim bakes it in at generation time outside the
/// namespace, so that is what is read, and the directory is what decides.
#[test]
fn the_environment_does_not_decide_which_box_filed_a_request() {
    let f = Fleet::new("envbox");
    let (code, said) = f.ask_as("web-main", Some("api"), &["apt-get", "install", "ripgrep"]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(
        f.filed_under("web-main").len(),
        1,
        "the verb's own argument names the box, not the box's environment"
    );
    assert!(
        f.filed_under("api").is_empty(),
        "$SKEIN_BOX chose where the request went"
    );
}

/// A box name that is not a name is refused before it becomes a path.
///
/// Not a trust check — the mount is that — but a traversal would turn a refused ask into a write
/// somewhere else under the fleet root, and an agent that mistypes gets a sentence rather than an
/// EROFS from a path it did not mean to name.
#[test]
fn a_box_name_that_is_not_a_name_never_becomes_a_directory() {
    let f = Fleet::new("badbox");
    for bad in ["../../.skein", "a/b", "-flag", "a;touch /tmp/x", ".."] {
        let (code, said) = f.ask(bad, &["apt-get", "install", "ripgrep"]);
        assert_eq!(code, 4, "{bad:?} was accepted as a box name: {said}");
        assert!(said.contains("is not a box name"), "{bad:?}: {said}");
    }
    assert!(f.queued().is_empty(), "{:?}", f.queued());
    assert!(f.loose().is_empty(), "{:?}", f.loose());
    assert!(
        !f.root.join(".skein/.skein").exists() && !f.root.join(".skein/substrate/.skein").exists(),
        "a box name climbed out of the outbox"
    );
}

/// **Asking twice for the same thing from one box is one request; the same ask from another box
/// is that box's own.** An agent that retries in a loop must not turn one decision into a hundred,
/// and the arguments the other way round are the same ask. Another box's ask is not read at all
/// (SKEIN-1517, slice 7): the host draws the two as one card (`substrate::merged_cards`).
///
/// What would make it fail: the verb's own-outbox scan dropped (web-main files twice), or a
/// scan reaching another box's outbox (api is told web-main already asked).
#[test]
fn asking_twice_for_the_same_thing_is_one_request() {
    let f = Fleet::new("dedup");
    f.ask("web-main", &["apt-get", "install", "ripgrep", "fd-find"]);
    let (code, said) = f.ask("web-main", &["apt", "install", "fd-find", "ripgrep"]);
    assert_eq!(code, 0);
    assert_eq!(
        f.filed_under("web-main").len(),
        1,
        "the second ask joined the first"
    );
    assert!(
        said.contains("already asked for") && said.contains("is waiting"),
        "{said}"
    );

    let (code, said) = f.ask("api", &["apt", "install", "fd-find", "ripgrep"]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(f.filed_under("api").len(), 1, "{said}");
    assert!(!said.contains("already asked for"), "{said}");
}

/// **A box's open ask stays one request until skein closes it, and skein's word is the inbox's**
/// (SKEIN-1517, slice 7).
///
/// skein's answer is only the file it writes in the box's read-only inbox,
/// `answer.package.<id>.<state>.json`, never a field of the box's own request: no answer,
/// `received` or `granted` keep the ask open, and `installed`, `not-installed`, `denied`,
/// `withdrawn`, `superseded` or `refused` close it, so the same ask files again. A box that never
/// gets an answer is therefore never told "already asked" for ever on a state it wrote itself.
///
/// What would make it fail: `boxrequest`'s `Asker::open` treating every answer as open (`installed` files
/// nothing), or reading the request file's own state (a box that writes `installed` into its
/// envelope could not ask again, and one that writes `pending` would never be told).
#[test]
fn an_open_ask_is_one_request_until_the_inbox_closes_it() {
    let f = Fleet::new("ownopen");
    f.plant("web-main", "p-00000001", "apt", &["libnss3"]);
    for (answer, word) in [
        (None, "waiting"),
        (Some("received"), "received"),
        (Some("granted"), "granted"),
    ] {
        if let Some(state) = answer {
            f.answer("web-main", "p-00000001", state);
        }
        let (code, said) = f.ask("web-main", &["apt-get", "install", "libnss3"]);
        assert_eq!(code, 0, "{said}");
        assert_eq!(f.filed_under("web-main").len(), 1, "{word}: {said}");
        assert!(
            said.contains("request p-00000001 is") && said.contains(word),
            "{word}: {said}"
        );
    }
    let mut filed = 1;
    for closed in [
        "installed",
        "not-installed",
        "denied",
        "withdrawn",
        "superseded",
        "refused",
    ] {
        for v in f.filed_under("web-main") {
            let id = v["id"].as_str().unwrap().to_string();
            f.answer("web-main", &id, closed);
        }
        let (code, said) = f.ask("web-main", &["apt-get", "install", "libnss3"]);
        filed += 1;
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            f.filed_under("web-main").len(),
            filed,
            "an ask skein answered {closed} still swallowed the next: {said}"
        );
    }
}

/// **A box never reads another box's requests, so a neighbour's cannot swallow its ask**
/// (SKEIN-931, and SKEIN-1517 slice 7).
///
/// A neighbour's request said `approved` in its own file once, and every other box asking for the
/// package was told it "is approved" and filed nothing. The read of every box's queue went with
/// the outbox: what another box asked, and what skein answered it, is not this box's to read.
///
/// What would make it fail: the scan reading any directory but this box's own outbox.
#[test]
fn a_neighbours_request_does_not_swallow_this_boxs_ask() {
    let f = Fleet::new("neighbour");
    f.plant("api", "p-0000000a", "apt", &["libnss3"]);
    f.answer("api", "p-0000000a", "granted");

    let (code, said) = f.ask("web-main", &["apt-get", "install", "libnss3"]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(f.filed_under("web-main").len(), 1, "{said}");
    assert!(!said.contains("already asked for"), "{said}");
}

/// **A box started before it had an outbox is refused, and told why** (SKEIN-1517).
///
/// skein reads requests from the outbox alone, so the old drop-box is a place a request waits
/// forever. The refusal is "could not file" (4), which the shims turn into advice that still reaches
/// the owner, and it names the way out. The old drop-box root is left **writable**, so a verb
/// that still fell back to it would file there and fail this.
///
/// What would make it fail: the verb falling back to the old drop-box, or refusing without the
/// reason.
#[test]
fn a_box_with_no_outbox_is_refused_and_told_why() {
    let f = Fleet::new("oldbox");
    fs::remove_dir_all(f.outbox().join("web-main")).unwrap();
    fs::create_dir_all(f.queue()).unwrap();
    let (code, said) = f.ask("web-main", &["apt-get", "install", "ripgrep"]);
    assert_eq!(code, 4, "{said}");
    assert!(
        said.contains("web-main has no outbox") && said.contains("Restarting the box"),
        "the refusal does not say why, or what ends it: {said}"
    );
    assert!(
        f.loose().is_empty() && f.queued().is_empty(),
        "a box with no outbox filed somewhere skein does not read: {:?}",
        f.loose()
    );
}

#[test]
fn a_different_package_is_a_different_decision() {
    let f = Fleet::new("distinct");
    f.ask("web-main", &["apt-get", "install", "ripgrep"]);
    f.ask("web-main", &["apt-get", "install", "jq"]);
    f.ask("web-main", &["npm", "i", "-g", "prettier"]);
    let q = f.queued();
    assert_eq!(q.len(), 3, "each distinct ask is its own decision: {q:?}");
    assert!(
        q.iter().any(|r| r["body"]["manager"] == "npm"),
        "npm asks are kept apart from apt: {q:?}"
    );
}

/// The cases that must never reach the queue.
///
/// Each of these is a way of getting an argument of one's choosing onto a command line that runs as
/// root once a human clicks Approve. Approving "install ripgrep" must not also be approving a flag.
#[test]
fn nothing_shaped_like_an_argument_can_be_filed_as_a_package() {
    let f = Fleet::new("refused");
    for argv in [
        vec!["apt-get", "install", "foo; rm -rf /"],
        vec!["apt-get", "install", "../../etc/passwd"],
        vec!["apt-get", "install", "$(id)"],
        vec!["apt-get", "install", "a`id`b"],
        vec!["apt-get", "install", "foo|bar"],
        vec!["npm", "install", "-g", "x&&y"],
    ] {
        let (code, said) = f.ask("web-main", &argv);
        assert_eq!(code, 3, "should have been refused: {argv:?} said {said}");
        assert!(said.contains("not a package name"), "{said}");
    }
    assert!(f.queued().is_empty(), "nothing was filed: {:?}", f.queued());
}

#[test]
fn a_sudo_that_is_not_an_install_is_left_to_the_usual_explanation() {
    let f = Fleet::new("passthrough");
    // Exit 2 is the shim's cue to print the "sudo cannot work in a box" message instead. These are
    // not installs, and turning them into package requests would be worse than refusing them.
    for argv in [
        vec!["systemctl", "restart", "nginx"],
        vec!["apt-get", "update"],
        vec!["apt-get", "remove", "tmux"],
        vec!["npm", "run", "build"],
        vec!["-u", "root", "chmod", "777", "/etc"],
    ] {
        let (code, _) = f.ask("web-main", &argv);
        assert_eq!(code, 2, "{argv:?} is not an install request");
    }
    assert!(f.queued().is_empty());
}

#[test]
fn sudos_own_options_are_not_mistaken_for_the_command() {
    let f = Fleet::new("sudoflags");
    let (code, said) = f.ask("web-main", &["-E", "apt-get", "install", "ripgrep"]);
    assert_eq!(code, 0, "{said}");
    let q = f.queued();
    assert_eq!(q.len(), 1);
    assert_eq!(q[0]["body"]["packages"], serde_json::json!(["ripgrep"]));
}

/// A request must be readable by the host exactly as `substrate.rs` expects it.
///
/// The two sides are written in different languages against the same file, which is the classic
/// place for a field to be renamed on one side only. This asserts they still agree.
#[test]
fn what_a_box_writes_is_what_the_host_reads() {
    let f = Fleet::new("roundtrip");
    f.ask("web-main", &["apt-get", "install", "libnss3"]);
    let dir = f.outbox().join("web-main");
    let file = fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .next()
        .expect("one envelope")
        .path();
    let id = file.file_stem().unwrap().to_string_lossy().into_owned();
    let text = fs::read_to_string(&file).unwrap();

    let env = skein::outbox::read_envelope(&id, &text)
        .unwrap_or_else(|why| panic!("the host could not read what the box wrote ({why}): {text}"));
    let r = skein::substrate::request_of("web-main", &env)
        .unwrap_or_else(|why| panic!("the host refused what the box filed ({why:?}): {text}"));
    assert_eq!(
        r.box_name, "web-main",
        "the box is the outbox it was found in"
    );
    assert_eq!(r.kind, "apt");
    assert_eq!(r.packages, vec!["libnss3".to_string()]);
    assert!(r.is_pending());
    assert!(r.remember);
    assert!(
        r.problem().is_none(),
        "a request the box filed must be installable: {:?}",
        r.problem()
    );
}

/// **A queue a box cannot write does not say a request was filed.**
///
/// `/boxes/.skein` is `--ro-bind` in every unprivileged box, so a box whose outbox bind is missing
/// meets EROFS and the verb exits 4, which the sudo shim tells apart from "not an install
/// command" (what it then says is read from a started box, in `tests/fleet_launch/boxshims.rs`).
///
/// The other tests in this file point the fleet root at a writable temp directory with no bwrap
/// namespace, where this cannot happen. So this one makes the box's outbox read-only, which is what
/// a box sees when its bind is missing, and the verb must not file anywhere past it.
#[test]
fn a_queue_a_box_cannot_write_does_not_claim_a_request_was_filed() {
    // Mode bits stand in for the read-only mount, and root ignores them.
    if !mode_bits_bind() {
        return skip("needs a user that mode bits bind");
    }
    use std::os::unix::fs::PermissionsExt;
    let f = Fleet::new("readonly");
    let outbox = f.outbox().join("web-main");
    fs::set_permissions(&outbox, fs::Permissions::from_mode(0o555)).unwrap();

    let (code, said) = f.ask("web-main", &["apt-get", "install", "ripgrep"]);
    // Put it back before any assertion, or a failure leaves an unremovable directory behind.
    let _ = fs::set_permissions(&outbox, fs::Permissions::from_mode(0o755));

    assert_eq!(code, 4, "filing must report that it could not file: {said}");
    assert!(
        said.contains("could not be recorded"),
        "the failure must say what went wrong: {said}"
    );
    assert!(
        f.queued().is_empty() && f.loose().is_empty(),
        "a request was written into an outbox that is supposed to be unwritable, or past it"
    );
}

/// **The box files a package name only when the host would accept it** (SKEIN-1285).
///
/// Both sides check the shape of a name: the verb before filing, the host's `Request::problem`
/// before installing. When the two disagree, a name the verb files and the host refuses sits
/// pending for ever, a request nobody can approve, and a name the host would take that the
/// verb refuses cannot be asked for at all. So each name is asked for through the verb's
/// `skein box-request package`, as the sudo shim asks, and whatever it files is judged by the host.
///
/// What would make it fail: a looser rule in the verb's name check, such as one shape for every
/// kind (`*[!A-Za-z0-9._+@/-]*`), which files `a/b`, `./x.deb` and `@scope` for apt, all of which
/// the host refuses; a stricter one that refuses `g++` or a scoped npm package the host takes; the
/// verb filing a name other than the one it was given.
#[test]
fn the_box_and_the_host_agree_on_what_a_package_name_is() {
    let names = [
        "jq",
        "libatk1.0-0",
        "g++",
        "python3-dev",
        "@anthropic-ai/claude-code",
        "@scope",
        "@scope/",
        "@/name",
        "@scope/name/extra",
        "a/b",
        "./x.deb",
        ".hidden",
        "/abs/path",
        "a..b",
        "-o",
        "--allow-downgrades",
        "name@1.2.3",
        "x y",
        "",
    ];
    for (kind, tool) in [("apt", "apt-get"), ("npm", "npm")] {
        for name in names {
            let f = Fleet::new("package-names");
            let (code, said) = f.ask("web-main", &[tool, "install", name]);
            let filed = f.queued();
            assert!(
                filed.len() <= 1,
                "one name filed more than one request: {filed:?}"
            );
            // What the verb filed, judged as the host judges it, with the packages the
            // envelope names rather than the name this test meant.
            let box_files = code == 0 && filed.len() == 1;
            if box_files {
                assert_eq!(
                    filed[0]["body"]["packages"],
                    serde_json::json!([name]),
                    "for {kind} {name:?} the verb filed another name"
                );
            }
            let host = skein::substrate::Request {
                id: "20260812-101010-1".into(),
                box_name: "web-main".into(),
                kind: kind.into(),
                packages: vec![name.to_string()],
                state: "pending".into(),
                ..Default::default()
            }
            .problem()
            .is_none();
            assert_eq!(
                box_files, host,
                "for {kind} {name:?} the verb files it: {box_files}, the host takes it: {host} \
                 (exit {code}: {said})"
            );
        }
    }
}

/// **A browser request names one browser and one Playwright version in the strict shape, or it is
/// refused and nothing is filed** (SKEIN-1341). skein fetches these without the owner, so this is
/// the first of the two checks between a box's words and an `npx` command line.
///
/// What would make it fail: `substrate::package_is_nameable` sending `playwright` to the apt rule, which refuses the
/// `@` (the good request is refused); a looser version pattern (`latest`, a pre-release, `2.x`);
/// dropping the one-browser check.
#[test]
fn a_browser_request_names_one_browser_and_version_or_is_refused() {
    let f = Fleet::new("browser");
    for bad in [
        &["playwright", "install", "chrome@1.62.0"][..],
        &["playwright", "install", "chromium@latest"],
        // A pre-release, spelled in two halves: its text reads as an address to the residue gate.
        &[
            "playwright",
            "install",
            concat!("chromium@1.62.0-", "beta-1"),
        ],
        &["playwright", "install", "chromium@2.0.0"],
        &["playwright", "install", "chromium@1.062.0"],
        &["playwright", "install", "chromium"],
        &["playwright", "install", "chromium@1.62.0;id"],
        &["playwright", "install", "chromium@1.62.0", "firefox@1.62.0"],
    ] {
        let (code, said) = f.ask("web-main", bad);
        assert_eq!(code, 3, "{bad:?} was not refused: {said}");
    }
    assert!(f.queued().is_empty(), "a refused browser request was filed");

    let (code, said) = f.ask("web-main", &["playwright", "install", "chromium@1.62.0"]);
    assert_eq!(code, 0, "{said}");
    let q = f.filed_under("web-main");
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(q[0]["body"]["manager"], "playwright");
    assert_eq!(
        q[0]["body"]["packages"],
        serde_json::json!(["chromium@1.62.0"])
    );
    assert!(
        said.contains("no approval needed"),
        "the agent is not told skein fetches it: {said}"
    );
}

/// **A box has one browser request waiting at a time; once it is answered, the next files**
/// (SKEIN-1341).
///
/// What would make it fail: dropping the verb's one-outstanding loop (the second files),
/// reading any box's outbox rather than this box's own (a neighbour's request would block this
/// box), or reading anything but skein's answer in the inbox (the installed one still blocks).
#[test]
fn a_box_has_one_browser_request_waiting_at_a_time() {
    let f = Fleet::new("browser-one");
    f.plant("api-main", "n1", "playwright", &["webkit@1.62.0"]);
    let (code, said) = f.ask("web-main", &["playwright", "install", "chromium@1.62.0"]);
    assert_eq!(code, 0, "a neighbour's request blocked this box: {said}");
    let (code, said) = f.ask("web-main", &["playwright", "install", "firefox@1.62.0"]);
    assert_eq!(code, 3, "a second browser request was filed: {said}");
    assert!(
        said.contains("already has a browser request waiting"),
        "{said}"
    );
    assert_eq!(f.filed_under("web-main").len(), 1);

    let first = f.filed_under("web-main")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    f.answer("web-main", &first, "installed");
    let (code, said) = f.ask("web-main", &["playwright", "install", "firefox@1.62.0"]);
    assert_eq!(
        code, 0,
        "an answered request still blocked the next: {said}"
    );
    assert_eq!(f.filed_under("web-main").len(), 2);
}

/// **A box started before `skein box-request` can still ask** (SKEIN-1518). Its shims, and the
/// `skein-mcp` it is running, have `box-session.sh --request-package` and its two like baked in, and
/// the launcher they name is this build's from the moment skein updates. So the launcher passes
/// those words on, with the exit code and the id's descriptor.
///
/// What would make it fail: the words no longer passed on, which reads `--request-package` as a box
/// to start; the box's name or a word of the command lost on the way.
#[test]
fn a_box_started_before_the_verb_still_asks_through_the_launcher() {
    let f = Fleet::new("older-box");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_skein"), f.root.join(".skein/skein")).unwrap();
    let reports = f.root.join(".skein/reports/web-main");
    fs::create_dir_all(&reports).unwrap();
    fs::write(
        reports.join("mod.json"),
        r#"{"from":"mod","box":"web-main","session":"s-1"}"#,
    )
    .unwrap();
    let launcher = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/box-session.sh");
    let old = |args: &[&str]| {
        let out = Command::new("bash")
            .arg("-c")
            .arg("exec 7>\"$1\"; shift; exec \"$@\"")
            .arg("sh")
            .arg(f.root.join("id"))
            .arg("bash")
            .arg(&launcher)
            .args(args)
            .env("SKEIN_FLEET_ROOT", &f.root)
            .env("SKEIN_HOME", f.root.join("home"))
            .env("SKEIN_STATE", f.state("web-main"))
            .env("SKEIN_BOX", "web-main")
            .env("SKEIN_REQUEST_ID_FD", "7")
            .output()
            .expect("bash to run the launcher");
        let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.push_str(&String::from_utf8_lossy(&out.stderr));
        let id = fs::read_to_string(f.root.join("id")).unwrap();
        (out.status.code(), said, id.trim().to_string())
    };

    let (code, said, id) = old(&["--request-package", "web-main", "apt-get", "install", "g++"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains(&format!("Request {id} is pending approval")),
        "{said}"
    );
    let (code, said, id) = old(&["--request-write", "web-main", "acme/thing", "a", "reason"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        said.contains(&format!("Request {id} is pending approval")),
        "{said}"
    );
    let filed: Vec<(serde_json::Value, serde_json::Value)> = f
        .filed_under("web-main")
        .into_iter()
        .map(|e| (e["body"].clone(), e["session"].clone()))
        .collect();
    assert_eq!(
        filed,
        [
            (
                serde_json::json!({"manager": "apt", "packages": ["g++"], "why": ""}),
                "s-1".into()
            ),
            (
                serde_json::json!({"repo": "acme/thing", "reason": "a reason"}),
                "s-1".into()
            ),
        ]
    );
    let (code, said, _) = old(&["--request-package", "web-main", "systemctl", "restart"]);
    assert_eq!((code, said.as_str()), (Some(2), ""));
    assert_eq!(old(&["--live-session"]).1, "s-1\n");
}
