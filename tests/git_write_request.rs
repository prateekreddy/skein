//! Which GitHub credential a box actually gets, run through the real scripts.
//!
//! A box holds a per-repository write token, a read-only one for the repos the App is installed on,
//! and nothing at all for anything else, chosen between by `git-credential-skein`. No box holds an
//! account-wide user token.
//!
//! **Most assertions here are about the credential the helper hands over; one is about what a box
//! reaches.** The two differ through the sandbox's credential-injecting proxy, which answers a
//! request carrying no credential as the account (SKEIN-548). The launcher puts the GitHub hosts in
//! `NO_PROXY`, so a box reaches GitHub DIRECT and silence falls through to an unauthenticated
//! request; a started box's `NO_PROXY` is read in `tests/fleet_launch/boxshims.rs`.
//! The credential assertions hold either way: silence is the right answer, and the wrong token is a
//! 403 where silence is not.
//!
//! The helper sits on a path every box takes constantly, so it is driven here as git drives it,
//! over git's own protocol on stdin, rather than as a Rust re-implementation of what it is believed
//! to do. The `git` shim in front of it is run inside a started box, in
//! `tests/fleet_launch/boxshims.rs`. Here are `skein box-request write`, which the shim files
//! through, and the shim of a box started inside a box.
//!
//! The cases that matter most are the refusals. A helper handing the write token to the wrong
//! repository has quietly rebuilt the blast radius all of this exists to remove.

mod common;

use common::{mode_bits_bind, skip, Scratch};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn script(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(name)
}

/// A throwaway token directory, so the real box state is never touched.
///
/// The scratch directory is held rather than derived, because holding it is what removes it: every
/// test here builds a git tree under `/var/tmp`, and one left behind per test adds up fast.
/// `Scratch` keeps it when the test fails, which is when somebody wants to look inside.
struct Box_ {
    root: Scratch,
    tokens: PathBuf,
    fleet: PathBuf,
}

impl Box_ {
    /// A box's world, in which the boxes that file here, `web-main`, `notes-main`, `web-two` and
    /// `api-main`, each have their outbox and their state directory, as the launcher makes them.
    /// `api` has neither: it is the neighbour a box tries to file as.
    fn new(what: &str) -> Box_ {
        let root = Scratch::boxes(&format!("skein-gitgate-it-{what}"));
        let tokens = root.join("tokens");
        let fleet = root.join("fleet");
        fs::create_dir_all(&tokens).unwrap();
        fs::create_dir_all(&fleet).unwrap();
        let b = Box_ {
            root,
            tokens,
            fleet,
        };
        for name in ["web-main", "notes-main", "web-two", "api-main"] {
            fs::create_dir_all(b.outbox().join(name)).unwrap();
            fs::create_dir_all(b.state(name).join("inbox")).unwrap();
        }
        b
    }

    /// Place the write token the host would have minted for `slug`.
    fn place_token(&self, slug: &str, token: &str) {
        fs::write(self.tokens.join(slug.replace('/', "%2F")), token).unwrap();
    }

    /// Place the read-only token the host mints for one App installation owner.
    fn place_read(&self, owner: &str, token: &str) {
        let dir = self.tokens.join("read");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(owner), token).unwrap();
    }

    /// Put a `sleep` first on the scripts' `PATH` that writes `body` to `file` and returns: the file
    /// a host rename was half-way through placing, there by the second look (SKEIN-1553).
    fn arrives_during_the_wait(&self, file: &Path, body: &str) {
        let bin = self.root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let sleep = bin.join("sleep");
        crate::common::write_executable(
            &sleep,
            format!("#!/bin/sh\nprintf '%s' '{body}' > '{}'\n", file.display()),
        );
    }

    /// `PATH` for the scripts: this box's `bin` first when [`Box_::arrives_during_the_wait`] made one.
    fn path(&self) -> String {
        let bin = self.root.join("bin");
        let rest = std::env::var("PATH").unwrap_or_default();
        if bin.is_dir() {
            format!("{}:{rest}", bin.display())
        } else {
            rest
        }
    }

    /// Ask the helper for a credential exactly as git does.
    fn credential(&self, host: &str, path: &str) -> String {
        self.credential_said(host, path).0
    }

    /// [`Box_::credential`], with what the helper said on stderr.
    fn credential_said(&self, host: &str, path: &str) -> (String, String) {
        use std::io::Write;
        let mut child = Command::new("sh")
            .arg(script("git-credential-skein.sh"))
            .arg("get")
            .env("SKEIN_GIT_TOKENS", &self.tokens)
            .env("PATH", self.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the helper to run");
        write!(
            child.stdin.take().unwrap(),
            "protocol=https\nhost={host}\npath={path}\n\n"
        )
        .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "the helper failed: {out:?}");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Run `skein box-request write` the way the git shim runs it: the box's own name baked
    /// into argument 1, and **no `SKEIN_BOX` in the environment at all**.
    ///
    /// Removed rather than left alone, because this test process runs inside a box and would
    /// otherwise hand the verb that box's name. Not *set* either: set to the same name that was
    /// passed, it would make every assertion here blind to which of the two the verb read,
    /// which is the property these tests pin.
    fn ask(&self, box_name: &str, argv: &[&str]) -> (i32, String) {
        self.ask_as(box_name, None, argv)
    }

    /// The same, with `SKEIN_BOX` set to a name of the caller's choosing — which is what a box can
    /// do to itself, and therefore the only interesting case.
    fn ask_as(&self, arg_box: &str, env_box: Option<&str>, argv: &[&str]) -> (i32, String) {
        self.ask_with(arg_box, env_box, false, argv)
    }

    /// [`Box_::ask`] from a scoped box: `SKEIN_GIT_TOKENS` names this box's token directory, as the
    /// launcher exports it for every scoped box and the git shim passes it on.
    fn ask_scoped(&self, box_name: &str, argv: &[&str]) -> (i32, String) {
        self.ask_with(box_name, None, true, argv)
    }

    fn ask_with(
        &self,
        arg_box: &str,
        env_box: Option<&str>,
        scoped: bool,
        argv: &[&str],
    ) -> (i32, String) {
        self.ask_from(arg_box, env_box, scoped, None, argv)
    }

    /// [`Box_::ask`] from a box of a repo that lives only on this machine: `SKEIN_BOX_MASTER`
    /// names its master copy, as `fleet::session_script` hands it to that box's launcher.
    fn ask_machine_only(&self, box_name: &str, master: &str, argv: &[&str]) -> (i32, String) {
        self.ask_from(box_name, None, false, Some(master), argv)
    }

    fn ask_from(
        &self,
        arg_box: &str,
        env_box: Option<&str>,
        scoped: bool,
        master: Option<&str>,
        argv: &[&str],
    ) -> (i32, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_skein"));
        match master {
            Some(m) => cmd.env("SKEIN_BOX_MASTER", m),
            None => cmd.env_remove("SKEIN_BOX_MASTER"),
        };
        if scoped {
            cmd.env("SKEIN_GIT_TOKENS", &self.tokens);
        } else {
            cmd.env_remove("SKEIN_GIT_TOKENS");
        }
        cmd.args(["box-request", "write", arg_box])
            .args(argv)
            .env("SKEIN_FLEET_ROOT", &self.fleet)
            .env("SKEIN_STATE", self.state(arg_box))
            .env("PATH", self.path());
        match env_box {
            Some(b) => cmd.env("SKEIN_BOX", b),
            None => cmd.env_remove("SKEIN_BOX"),
        };
        let out = cmd.output().expect("skein to run");
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), text)
    }

    /// The old queue root, which nothing files into (SKEIN-1517). Made writable by the
    /// tests that prove nothing falls back to it.
    fn queue(&self) -> PathBuf {
        self.fleet.join(".skein/gitgate/requests")
    }

    /// Every box's outbox, under one parent the launcher covers in each box.
    fn outbox(&self) -> PathBuf {
        self.fleet.join(".skein/outbox")
    }

    /// A box's state directory, whose `inbox` skein writes its answers into, as `SKEIN_STATE` names
    /// it in that box. A name that is not a plain name gets one of its own that no box has.
    fn state(&self, box_name: &str) -> PathBuf {
        let plain = !box_name.is_empty()
            && box_name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-');
        self.fleet
            .join("home/boxes")
            .join(if plain { box_name } else { "not-a-box" })
    }

    /// skein's answer to `box_name`'s write request `id`, as `mailbox::write_answer` names it in the
    /// box's read-only inbox, replacing any other answer to that request.
    fn answer(&self, box_name: &str, id: &str, state: &str) {
        let inbox = self.state(box_name).join("inbox");
        fs::create_dir_all(&inbox).unwrap();
        for e in fs::read_dir(&inbox).unwrap().flatten() {
            if e.file_name()
                .to_string_lossy()
                .starts_with(&format!("answer.write.{id}."))
            {
                fs::remove_file(e.path()).unwrap();
            }
        }
        fs::write(inbox.join(format!("answer.write.{id}.{state}.json")), "{}").unwrap();
    }

    fn json_in(dir: &PathBuf) -> Vec<serde_json::Value> {
        let Ok(entries) = fs::read_dir(dir) else {
            return vec![];
        };
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| fs::read_to_string(e.path()).ok())
            .filter_map(|s| serde_json::from_str(&s).ok())
            .collect()
    }

    /// What one box filed, read from **that box's own outbox** — which is the only thing that
    /// says it is that box's, and on this queue decides which box a write token would land in.
    fn filed_under(&self, box_name: &str) -> Vec<serde_json::Value> {
        Box_::json_in(&self.outbox().join(box_name))
    }

    /// Every request in every box's outbox. Deliberately **not** the outbox root: a file written
    /// loose there belongs to no box, and a grant needs a box to be granted to.
    fn queued(&self) -> Vec<serde_json::Value> {
        let Ok(dirs) = fs::read_dir(self.outbox()) else {
            return vec![];
        };
        dirs.flatten()
            .filter(|e| e.path().is_dir())
            .flat_map(|e| Box_::json_in(&e.path()))
            .collect()
    }

    /// Anything sitting loose in the outbox root, or anywhere in the old drop-boxes, which no box
    /// with an outbox may write.
    fn loose(&self) -> Vec<serde_json::Value> {
        let mut out = Box_::json_in(&self.outbox());
        out.extend(Box_::json_in(&self.queue()));
        if let Ok(dirs) = fs::read_dir(self.queue()) {
            for d in dirs.flatten() {
                out.extend(Box_::json_in(&d.path()));
            }
        }
        out
    }
}

#[test]
fn the_write_token_reaches_exactly_the_repository_it_was_minted_for() {
    let b = Box_::new("scoped");
    b.place_token("acme/thing", "APP-TOKEN-FOR-THING");

    let own = b.credential("github.com", "acme/thing.git");
    assert!(
        own.contains("password=APP-TOKEN-FOR-THING"),
        "the box's own repo must get its write token: {own}"
    );

    // The whole point. A helper that leaked this to a second repository would have rebuilt the
    // 460-repo reach one token at a time.
    let other = b.credential("github.com", "someone-else/private.git");
    assert!(
        !other.contains("APP-TOKEN-FOR-THING"),
        "the write token escaped to a repo it was not minted for: {other}"
    );
}

/// **A repository is one however its name is spelled** (SKEIN-2142), as GitHub reads it: its write
/// token, its owner's read token and the reason for a missing one are found for a checkout that
/// spells it in another case. What would make it fail: any of the three looked up by its exact name.
#[test]
fn a_repositorys_token_is_found_in_whatever_case_its_name_is_spelled() {
    let b = Box_::new("case");
    b.place_token("acme/Tools", "WRITE-TOOLS");
    b.place_read("Acme", "READ-ACME");
    let own = b.credential("github.com", "Acme/tools.git");
    assert!(own.contains("password=WRITE-TOOLS"), "{own}");
    let read = b.credential("github.com", "ACME/other.git");
    assert!(read.contains("password=READ-ACME"), "{read}");
    let near = b.credential("github.com", "acme/tools-more.git");
    assert!(near.contains("password=READ-ACME"), "{near}");
    let why = b.tokens.join("why");
    fs::create_dir_all(&why).unwrap();
    fs::write(why.join("beta%2FKit"), "no token covers it\n").unwrap();
    let (_, said) = b.credential_said("github.com", "Beta/kit.git");
    assert!(said.contains("no token covers it"), "{said}");
}

#[test]
fn a_repo_with_no_token_gets_nothing_rather_than_a_token_that_cannot_work() {
    // Silence is the correct answer, and it is load-bearing. Answering with some other repo's token
    // would turn a clone that would have succeeded without one — every public repo on GitHub — into
    // a 403. With no answer, git falls through to whatever the network answers a request carrying no
    // credential, which is a strictly wider set than this helper offers (SKEIN-548) — so what is
    // asserted below is the helper's silence, not a boundary that follows from it.
    let b = Box_::new("readonly");
    b.place_token("acme/thing", "APP-TOKEN-FOR-THING");
    assert_eq!(
        b.credential("github.com", "some/public-repo.git"),
        "",
        "a repo with no token must get no credential at all"
    );
}

/// **A GitHub repository with no token here is named on stderr, with the fix, and nothing else is
/// said** (SKEIN-1339). git asks only after GitHub refused a request with no credential, and its own
/// "could not read Username" named neither cause nor fix — 33 of them in a month, 14 fetching a
/// submodule from another repository.
///
/// What would make each assertion fail: the line dropped (stderr empty); the helper answering with
/// some other token (stdout not empty); the line naming a repository or token other than the one
/// git asked about (`acme`, either token); the line said for a repository it does have a token
/// for, or for a host that is not GitHub.
#[test]
fn a_github_repo_with_no_token_is_named_on_stderr_and_nothing_else_is() {
    let b = Box_::new("named");
    b.place_token("acme/thing", "APP-TOKEN-FOR-THING");
    b.place_read("acme", "READ-ACME");

    let (out, err) = b.credential_said("github.com", "other-org/sub.git");
    assert_eq!(out, "", "a repo with no token must still get no credential");
    assert_eq!(
        err,
        "skein: this box has no GitHub token for other-org/sub, so git and gh cannot sign in to it. \
         To fetch it, ask the owner with skein_request_write and reading_only true; to push to it as \
         well, leave reading_only out. The token comes when the owner allows it. Adding other-org/sub \
         as a repo in the cockpit, or ticking it on a token, does not give this box access.\n"
    );
    assert!(
        !err.contains("acme") && !err.contains("APP-TOKEN") && !err.contains("READ-ACME"),
        "{err}"
    );

    assert_eq!(b.credential_said("github.com", "acme/thing.git").1, "");
    assert_eq!(b.credential_said("github.com", "acme/other.git").1, "");
    assert_eq!(b.credential_said("gitlab.com", "a/b.git").1, "");
}

/// **A box whose own repository has no GitHub identity is told that, and not to add or tick a token**
/// (SKEIN-2031): the host's line says whose choice it is and where it is made. What would make it
/// fail: the helper not reading `identity`, or saying its usual step, or a grant's, beside it; or the
/// line said where a token answered.
#[test]
fn a_box_with_no_identity_is_told_whose_choice_that_is() {
    let b = Box_::new("noidentity");
    let line = "the owner set this box's own repository, acme/thing, to No identity.";
    fs::write(b.tokens.join("identity"), format!("{line}\n")).unwrap();
    fs::create_dir_all(b.tokens.join("why")).unwrap();
    fs::write(b.tokens.join("why/acme%2Fthing"), "no token\n").unwrap();
    let (out, err) = b.credential_said("github.com", "acme/thing.git");
    assert_eq!(out, "");
    assert_eq!(
        err,
        format!("skein: this box has no GitHub token for acme/thing: {line}\n")
    );
    b.place_token("acme/held", "APP-TOKEN-FOR-HELD");
    assert_eq!(b.credential_said("github.com", "acme/held.git").1, "");
}

/// **A box granted a repository the host could not mint for is told the grant exists and what the
/// person must do**, in place of the line that sends it to ask for access it already has — and
/// still told it when a read token answers, because a push with that is refused all the same.
#[test]
fn a_grant_with_no_token_says_so_instead_of_sending_the_box_to_ask_again() {
    let b = Box_::new("granted-no-token");
    let why = b.tokens.join("why");
    fs::create_dir_all(&why).unwrap();
    fs::write(
        why.join("acme%2Fsibling"),
        "no GitHub App is set up, and no stored token covers it\n",
    )
    .unwrap();
    let said = "skein: this box was granted write access to acme/sibling, but skein has no token \
                to give it: no GitHub App is set up, and no stored token covers it. Asking for \
                access again will not help; ask the person to tick acme/sibling on a token of \
                the identity this box acts as, or add one, in the cockpit under Settings → \
                GitHub identities.\n";

    let (out, err) = b.credential_said("github.com", "acme/sibling.git");
    assert_eq!(out, "");
    assert_eq!(err, said);

    b.place_read("acme", "READ-ACME");
    let (out, err) = b.credential_said("github.com", "acme/sibling.git");
    assert!(out.contains("password=READ-ACME"), "{out}");
    assert_eq!(err, said);

    b.place_token("acme/sibling", "APP-TOKEN-FOR-SIBLING");
    let (out, err) = b.credential_said("github.com", "acme/sibling.git");
    assert!(out.contains("password=APP-TOKEN-FOR-SIBLING"), "{out}");
    assert_eq!(
        err, "",
        "a repo with its token in place was still explained"
    );
}

/// **A repository granted for reading only is answered with its own token**, before a wider one that
/// may not reach it, and with none in place the box is told that it was granted it and why it has
/// none (SKEIN-2153).
///
/// What would make it fail: the helper not looking for that file (the owner's token, or nothing);
/// a token to push with passed over for it; the host's reason not read, so the box is told to ask
/// for what it was given.
#[test]
fn a_repo_granted_for_reading_only_is_answered_with_its_own_token() {
    let b = Box_::new("readgrant");
    b.place_read("acme", "READ-ACME");
    b.place_read("acme%2Flib", "READ-LIB-ALONE");
    let (out, err) = b.credential_said("github.com", "acme/lib.git");
    assert!(out.contains("password=READ-LIB-ALONE"), "{out}");
    assert_eq!(err, "");
    let other = b.credential("github.com", "acme/other.git");
    assert!(other.contains("password=READ-ACME"), "{other}");
    b.place_token("acme/lib", "PUSH-LIB");
    let push = b.credential("github.com", "acme/lib.git");
    assert!(push.contains("password=PUSH-LIB"), "{push}");

    let b = Box_::new("readgrant-none");
    let why = b.tokens.join("why/read");
    fs::create_dir_all(&why).unwrap();
    fs::write(
        why.join("acme%2Flib"),
        "The one token for it can push to it.\n",
    )
    .unwrap();
    let (out, err) = b.credential_said("github.com", "acme/lib.git");
    assert_eq!(out, "");
    assert_eq!(
        err,
        "skein: this box was granted acme/lib for reading only, but skein has no token to give it: \
         The one token for it can push to it. Asking for access again will not help.\n"
    );
}

/// **An ask to push after a grant for reading only is filed, once**; the grant neither answers it nor
/// leaves the box asking at every push. An ask to read is filed under a name of its own, and a
/// grant to push answers it (SKEIN-2153).
///
/// What would make it fail: a live reading grant counted as "already asked" by a push (nothing is
/// filed); the second push filing again; an ask to read filed under `repo`, which the skein before
/// this one shows and grants as one to push; asking to read what the box may push to.
#[test]
fn a_push_after_a_grant_for_reading_only_files_one_ask() {
    let b = Box_::new("ask-reading");
    let (code, out) = b.ask_scoped("web-main", &["--read", "acme/thing", "the submodule"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("asked to read acme/thing"), "{out}");
    let filed = b.filed_under("web-main");
    assert_eq!(filed.len(), 1, "{filed:?}");
    assert_eq!(filed[0]["body"]["reads"], "acme/thing");
    assert_eq!(filed[0]["body"]["reason"], "the submodule");
    assert!(filed[0]["body"].get("repo").is_none(), "{filed:?}");
    let id = filed[0]["id"].as_str().unwrap();

    // Asked again while it waits, and once it is granted and its token is there: nothing more.
    let reading = |b: &Box_| b.ask_scoped("web-main", &["--read", "acme/thing"]);
    assert!(reading(&b).1.contains("already asked to read"));
    b.answer("web-main", id, "granted");
    b.place_read("acme%2Fthing", "READ-THING");
    assert!(reading(&b).1.contains("already asked to read"));
    assert_eq!(b.filed_under("web-main").len(), 1);

    let push = |b: &Box_| b.ask_scoped("web-main", &["acme/thing", "pushing main"]);
    let (code, out) = push(&b);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("was granted for reading only"), "{out}");
    assert!(out.contains("asked to write acme/thing"), "{out}");
    let (_, out) = push(&b);
    assert!(out.contains("already asked to write acme/thing"), "{out}");
    let filed = b.filed_under("web-main");
    assert_eq!(filed.len(), 2, "{filed:?}");
    assert!(
        filed.iter().any(|r| r["body"]["repo"] == "acme/thing"),
        "{filed:?}"
    );

    // A box that may push there has nothing to ask for.
    let b = Box_::new("ask-reading-pushes");
    granted_ask(&b, "20261115-100000-1");
    b.place_token("acme/thing", "APP-TOKEN-FOR-THING");
    assert!(reading(&b).1.contains("already asked"));
    assert_eq!(b.filed_under("web-main").len(), 1);
}

#[test]
fn a_read_token_covers_its_owner_and_stops_there() {
    // The App's installation list is the control: one read token per owner, so an org the App is
    // not installed on gets no token from this helper, and nothing forges a link between them.
    // (Gets no token, not "is not readable" — SKEIN-548.)
    let b = Box_::new("readowner");
    b.place_read("acme", "READ-ACME");

    let mine = b.credential("github.com", "acme/anything.git");
    assert!(mine.contains("password=READ-ACME"), "{mine}");
    assert_eq!(
        b.credential("github.com", "other-org/thing.git"),
        "",
        "an owner with no installation must not borrow another owner's read token"
    );
}

#[test]
fn write_beats_read_for_the_one_repo_a_box_owns() {
    // Both files exist for a box whose own repo is under an installed owner. Handing over the
    // read-only one would make every push fail with a credential that looked perfectly valid.
    let b = Box_::new("precedence");
    b.place_read("acme", "READ-ACME");
    b.place_token("acme/thing", "WRITE-THING");

    let own = b.credential("github.com", "acme/thing.git");
    assert!(own.contains("password=WRITE-THING"), "{own}");
    // And a sibling repo of the same owner still gets read, not the write token.
    let sibling = b.credential("github.com", "acme/other.git");
    assert!(sibling.contains("password=READ-ACME"), "{sibling}");
}

#[test]
fn nothing_is_answered_when_the_host_has_placed_nothing() {
    // A box in its first seconds, before the refresher has run. It must be handed nothing rather
    // than anything the sandbox happens to be holding.
    let b = Box_::new("empty");
    assert_eq!(b.credential("github.com", "any/repo.git"), "");
}

#[test]
fn a_repository_name_shaped_like_a_path_gets_no_credential() {
    // The path git sends becomes a filename. `..` in it must not address a token outside the box's
    // own directory — and the helper answers with nothing rather than with the wrong token.
    let b = Box_::new("traversal");
    b.place_token("acme/thing", "APP-TOKEN-FOR-THING");
    for path in ["../../etc/passwd", "a/../../b.git", "-flag/x.git"] {
        let got = b.credential("github.com", path);
        assert!(
            !got.contains("APP-TOKEN"),
            "{path:?} reached a token it must not: {got}"
        );
    }
}

#[test]
fn a_host_that_is_not_github_is_left_entirely_alone() {
    // git chains helpers. Answering for a host these credentials mean nothing to would replace
    // whatever the box legitimately has for it.
    let b = Box_::new("otherhost");
    assert_eq!(b.credential("gitlab.com", "a/b.git"), "");
    assert_eq!(b.credential("git.internal", "a/b.git"), "");
}

#[test]
fn asking_to_write_another_repo_files_one_request_however_often_it_is_asked() {
    let b = Box_::new("ask");
    let (code, out) = b.ask("web-main", &["acme/thing", "fix", "the", "shared", "type"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("pending approval"), "{out}");

    let queued = b.filed_under("web-main");
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0]["schema"], 1);
    assert_eq!(queued[0]["kind"], "write");
    assert_eq!(queued[0]["body"]["repo"], "acme/thing");
    assert_eq!(
        queued[0]["body"]["reason"], "fix the shared type",
        "the reason is what the approver reads: {queued:?}"
    );
    // Nothing the box could claim of itself: no state, no box, no decision.
    for field in ["state", "box", "decided"] {
        assert!(
            queued[0].get(field).is_none() && queued[0]["body"].get(field).is_none(),
            "{field}: {queued:?}"
        );
    }

    // A stuck agent retrying a push must not grow the queue by one decision per attempt.
    let (code, out) = b.ask("web-main", &["acme/thing", "again"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("already asked"), "{out}");
    assert_eq!(b.queued().len(), 1, "a second ask filed a second request");
}

/// **One repository in two spellings is one ask, and its token is found in either** (SKEIN-2167).
///
/// What would make it fail: the asked name compared by exact case (a second card for the owner), or
/// the token looked for by the exact name asked (a live grant is called ended and asked for again).
#[test]
fn a_repository_asked_for_in_another_case_is_the_same_ask() {
    let b = Box_::new("ask-case");
    b.ask("web-main", &["acme/thing"]);
    let (code, out) = b.ask("web-main", &["Acme/Thing"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("already asked"), "{out}");
    assert_eq!(b.queued().len(), 1, "a second card for one repository");

    let b = Box_::new("ask-case-granted");
    granted_ask(&b, "20261115-100000-1");
    b.place_token("Acme/Thing", "TOKEN");
    let (code, out) = b.ask_scoped("web-main", &["acme/thing"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("is granted"), "{out}");
    assert_eq!(b.filed_under("web-main").len(), 1, "{out}");
}

/// File `web-main`'s request `id` for `acme/thing` in its outbox, as a box files one, and give it
/// skein's answer `state` in the box's inbox. The envelope says `granted` of itself too, as a box
/// can write; nothing may read that.
fn answered_ask(b: &Box_, id: &str, state: &str) {
    let dir = b.outbox().join("web-main");
    fs::create_dir_all(&dir).unwrap();
    let body = serde_json::json!({
        "schema": 1, "id": id, "kind": "write", "at": "2026-11-15T10:00:00Z", "state": "granted",
        "body": {"repo": "acme/thing", "reason": "pushing main", "state": "granted"},
    });
    fs::write(dir.join(format!("{id}.json")), body.to_string()).unwrap();
    b.answer("web-main", id, state);
}

/// [`answered_ask`], answered `granted`: and nothing answers again when that grant runs out
/// (SKEIN-1495).
fn granted_ask(b: &Box_, id: &str) {
    answered_ask(b, id, "granted");
}

/// **A box whose grant has ended asks again; a box whose grant is live does not** (SKEIN-1495).
///
/// skein's answer to a granted request says `granted` until the owner revokes it, so counting it as
/// "already asked" left a box with an expired or revoked grant unable to file anything — and the old
/// request cannot be answered twice. The grant is live in the box exactly when the host keeps a
/// token file for the repository there, or the line saying why a live grant has none.
///
/// What would make it fail: the verb counting `granted` whatever the token directory holds
/// (the first ask files nothing, "already asked"); it ignoring the token file (the second ask
/// files again); it ignoring the reason file (the third files again); or it not saying the old
/// grant ended (the line is missing).
#[test]
fn a_granted_ask_whose_grant_has_ended_is_asked_again_and_a_live_one_is_not() {
    let b = Box_::new("ask-again");
    granted_ask(&b, "20261115-100000-1");

    // No token and no reason here: the grant has ended, so a fresh request is filed.
    let (code, out) = b.ask_scoped("web-main", &["acme/thing", "pushing main"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(
            "request 20261115-100000-1 for acme/thing was granted, but that grant has ended"
        ),
        "{out}"
    );
    assert!(out.contains("pending approval"), "{out}");
    let filed = b.filed_under("web-main");
    let fresh: Vec<_> = filed
        .iter()
        .filter(|r| r["id"] != "20261115-100000-1")
        .collect();
    assert_eq!(fresh.len(), 1, "{filed:?}");
    assert_eq!(fresh[0]["body"]["repo"], "acme/thing");

    // A second box with a live token for it: the granted ask still counts, nothing is filed.
    let live = Box_::new("ask-live");
    granted_ask(&live, "20261115-100000-1");
    live.place_token("acme/thing", "APP-TOKEN-FOR-THING");
    let (code, out) = live.ask_scoped("web-main", &["acme/thing", "pushing main"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("already asked to write acme/thing — request 20261115-100000-1 is granted"),
        "{out}"
    );
    assert_eq!(
        live.filed_under("web-main").len(),
        1,
        "a live grant filed a second request"
    );

    // A live grant the host could not mint for: the reason file is there, the token is not.
    // Asking again is the same decision (the helper says so), so nothing is filed.
    let why = Box_::new("ask-why");
    granted_ask(&why, "20261115-100000-1");
    let dir = why.tokens.join("why");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("acme%2Fthing"), "no stored token covers it\n").unwrap();
    let (code, out) = why.ask_scoped("web-main", &["acme/thing", "pushing main"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("already asked"), "{out}");
    assert_eq!(
        why.filed_under("web-main").len(),
        1,
        "a live grant with no token filed again"
    );
}

/// **A box's own envelope cannot stop a real ask by saying it was granted** (SKEIN-1517, slice 8).
///
/// The box writes its outbox, so every byte of an envelope is its own word, a `state` included.
/// skein's answer is in the box's read-only inbox, and that is the only thing the verb's
/// "already asked" reads. Here the envelope says `granted`, at the top and in its body, and skein
/// answered it `denied`: a push retried after that must file a fresh request, or the owner is never
/// asked again. And while skein has not answered at all, the ask is open and collapses, whatever
/// the envelope says. From an unscoped box, where a `granted` ask counts with no token to check,
/// so a verb believing the envelope would say "already asked".
///
/// What would make it fail: the verb reading `state` from the request file rather than the
/// inbox: the denied ask then reads `granted` and files nothing.
#[test]
fn an_envelope_saying_granted_does_not_stop_a_real_ask() {
    let b = Box_::new("self-granted");
    answered_ask(&b, "w-0000aaaa", "denied");
    let (code, out) = b.ask("web-main", &["acme/thing", "pushing main"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("pending approval") && !out.contains("already asked"),
        "an envelope that called itself granted stopped a real ask: {out}"
    );
    let fresh: Vec<_> = b
        .filed_under("web-main")
        .into_iter()
        .filter(|r| r["id"] != "w-0000aaaa")
        .collect();
    assert_eq!(fresh.len(), 1, "{out}");
    assert_eq!(fresh[0]["body"]["repo"], "acme/thing");

    // The control: unanswered, the same envelope is an open ask, and a retry collapses onto it.
    let open = Box_::new("self-granted-open");
    answered_ask(&open, "w-0000bbbb", "granted");
    fs::remove_file(
        open.state("web-main")
            .join("inbox/answer.write.w-0000bbbb.granted.json"),
    )
    .unwrap();
    let (code, out) = open.ask("web-main", &["acme/thing", "pushing main"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("already asked to write acme/thing — request w-0000bbbb is waiting"),
        "{out}"
    );
    assert_eq!(open.filed_under("web-main").len(), 1, "{out}");
}

/// **One pending ask per box and repo still holds beside an ended grant** (SKEIN-1495): the fresh
/// request an ended grant lets through is itself the ask a retrying push collapses onto.
///
/// What would make it fail: the ended-grant branch filing on every call rather than only falling
/// through to the pending check (the second ask here would file a third request).
#[test]
fn a_fresh_ask_after_an_ended_grant_still_dedupes_while_it_is_pending() {
    let b = Box_::new("ask-again-dedupe");
    granted_ask(&b, "20261115-100000-1");
    let (code, out) = b.ask_scoped("web-main", &["acme/thing", "pushing main"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(b.filed_under("web-main").len(), 2, "{out}");

    let (code, out) = b.ask_scoped("web-main", &["acme/thing", "pushing main"]);
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("already asked") && out.contains("is waiting"),
        "{out}"
    );
    assert_eq!(
        b.filed_under("web-main").len(),
        2,
        "a retry after the fresh ask grew the queue"
    );
}

#[test]
fn a_repository_name_that_could_address_something_else_never_reaches_the_queue() {
    let b = Box_::new("badname");
    for bad in [
        "../../.skein/fleet-agent.token",
        "a/b/c",
        "-flag/x",
        "nameonly",
        "acme/..",
        "acme/a..b",
        "acme/",
        "/thing",
        "acme/th ing",
    ] {
        let (code, out) = b.ask("web-main", &[bad]);
        assert_eq!(code, 3, "{bad:?} was not refused: {out}");
    }
    assert!(b.queued().is_empty(), "{:?}", b.queued());
}

/// **A box of a repo that lives only on this machine is told, in plain words, that it already
/// pushes to its own repo** (SKEIN-1674), and files nothing for it; a repository on GitHub it names
/// as `owner/name` is filed as any box's is.
///
/// Its own repo has no GitHub name, so what it names for it is the repo's id or the master copy's
/// path. The control is the same name from a box with a remote, which is refused as a name.
/// Planted and watched to fail it: the verb without its `SKEIN_BOX_MASTER` check (the id reads
/// "not a repository name"), and the check made to refuse every name (`acme/thing` is not filed).
#[test]
fn a_machine_only_box_is_told_it_already_pushes_to_its_own_repo_and_asks_for_others() {
    let b = Box_::new("machineonly");
    let master = b.fleet.join("home/.skein/repos/notes/master");
    let master = master.to_string_lossy();
    for own in ["notes", master.as_ref(), "origin"] {
        let (code, out) = b.ask_machine_only("notes-main", &master, &[own, "push my work"]);
        assert_eq!(code, 3, "{own:?} was not refused: {out}");
        assert!(
            out.contains("this box's repo lives only on this machine")
                && out.contains("the box already pushes to it")
                && out.contains(master.as_ref()),
            "{own:?} was refused in other words: {out}"
        );
    }
    assert!(b.queued().is_empty(), "{:?}", b.queued());

    let (code, out) = b.ask("web-main", &["notes"]);
    assert_eq!(code, 3, "{out}");
    assert!(
        out.contains("is not a repository name") && !out.contains("only on this machine"),
        "a box with a remote was told about a master copy: {out}"
    );

    let (code, out) = b.ask_machine_only("notes-main", &master, &["acme/thing", "a fix"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("pending approval"), "{out}");
    let filed = b.filed_under("notes-main");
    assert_eq!(filed.len(), 1, "{filed:?}");
    assert_eq!(filed[0]["body"]["repo"], "acme/thing");
}

/// **A write request is filed in its own box's directory**, and on this queue that decides more
/// than attribution.
///
/// `gitgate::decide` builds the grant from the request's box as well as its repo, and the refresher
/// writes the minted installation token into the box the grant names. docs/decisions/the-approving-side-keeps-the-bytes.md orders the
/// three steps for this — bind the artifact, make the request path per box, *then* unmask the queue
/// — and the middle one was skipped.
#[test]
fn a_write_request_is_filed_in_its_own_boxs_drop_box() {
    let b = Box_::new("perbox");
    let (code, said) = b.ask("web-main", &["someone-else/private", "why"]);
    assert_eq!(code, 0, "{said}");

    let mine = b.filed_under("web-main");
    assert_eq!(mine.len(), 1, "the request is in this box's own outbox");
    assert_eq!(mine[0]["body"]["repo"], "someone-else/private");
    assert!(
        b.loose().is_empty(),
        "nothing may be written loose in the outbox root, where it would belong to no box, or in \
         the old drop-box: {:?}",
        b.loose()
    );
}

/// **A box started before it had an outbox is refused a write request, and told why**
/// (SKEIN-1517).
///
/// skein reads write requests from the outbox alone, so filing one in the old queue would leave it
/// waiting forever. The refusal is "could not file" (4), the git shim's cue to send the agent to
/// `skein_ask_person`, and it names the way out. The old queue root is left **writable**, so a
/// verb that still fell back to it would file there and fail this.
#[test]
fn a_box_with_no_outbox_is_refused_a_write_request_and_told_why() {
    let b = Box_::new("oldbox");
    fs::remove_dir_all(b.outbox().join("web-main")).unwrap();
    fs::create_dir_all(b.queue()).unwrap();
    let (code, said) = b.ask("web-main", &["someone-else/private", "why"]);
    assert_eq!(code, 4, "{said}");
    assert!(
        said.contains("web-main has no outbox") && said.contains("Restarting the box"),
        "the refusal does not say why, or what ends it: {said}"
    );
    assert!(
        b.loose().is_empty() && b.queued().is_empty(),
        "a box with no outbox filed somewhere skein does not read: {:?}",
        b.loose()
    );
}

/// **A box cannot ask for write access in another box's name**, and the reason is the mount.
///
/// This is the request whose approval hands out a credential. A box able to file under a
/// neighbour's name could have an owner approve what reads as that neighbour's ask and watch a live
/// GitHub write token be placed in it — a box it can then drive over the cross-box messaging the
/// fleet keeps deliberately.
///
/// The mount is stood in for by mode bits: `web-main`'s outbox is writable, `api-main`'s is not,
/// and the old queue root is left **writable** on purpose — with it read-only a verb that fell
/// back to it would fail for the wrong reason and this would pass while proving nothing.
#[test]
fn a_box_cannot_ask_for_write_access_in_another_boxs_name() {
    // Mode bits are how the box's mount namespace is stood in for here, and root ignores them.
    if !mode_bits_bind() {
        return skip("needs a user that mode bits bind");
    }
    use std::os::unix::fs::PermissionsExt;
    let b = Box_::new("impersonate");
    fs::create_dir_all(b.queue()).unwrap();
    fs::set_permissions(
        b.outbox().join("api-main"),
        fs::Permissions::from_mode(0o555),
    )
    .unwrap();

    // Both spellings of the lie: the argument the caller typed, and the environment variable the
    // box owns. Neither is trusted, so neither works.
    let typed = b.ask("api-main", &["someone-else/private", "why"]);
    let exported = b.ask_as("", Some("api-main"), &["someone-else/other", "why"]);
    let _ = fs::set_permissions(
        b.outbox().join("api-main"),
        fs::Permissions::from_mode(0o755),
    );

    assert!(
        b.filed_under("api-main").is_empty(),
        "a write request was filed in another box's name — a grant made on it would put that box's \
         token in the wrong box: {:?}",
        b.filed_under("api-main")
    );
    assert!(
        b.loose().is_empty(),
        "a request was written loose in the outbox root or the old queue: {:?}",
        b.loose()
    );
    for (which, (code, said)) in [("typed", typed), ("exported", exported)] {
        assert_eq!(code, 4, "the {which} name was not refused: {said}");
        assert!(said.contains("could not be recorded"), "{which}: {said}");
    }
}

/// The environment does not decide which box asked for write access.
///
/// `$SKEIN_BOX` is an environment variable of a process the box owns, so the box can set it to any
/// name. The git shim's baked-in argument is the better hint, written at generation time outside
/// the namespace, and the directory the request lands in is what actually decides.
#[test]
fn the_environment_does_not_decide_which_box_asked_for_write_access() {
    let b = Box_::new("envbox");
    let (code, said) = b.ask_as("web-main", Some("api"), &["someone-else/private", "why"]);
    assert_eq!(code, 0, "{said}");
    assert_eq!(
        b.filed_under("web-main").len(),
        1,
        "the verb's own argument names the box, not the box's environment"
    );
    assert!(
        b.filed_under("api").is_empty(),
        "$SKEIN_BOX chose which box would receive the token"
    );
}

/// A box name that is not a name is refused before it becomes a path.
#[test]
fn a_box_name_that_is_not_a_name_never_becomes_a_write_queue_directory() {
    let b = Box_::new("badbox");
    for bad in ["../../.skein", "a/b", "-flag", "a;touch /tmp/x", ".."] {
        let (code, said) = b.ask(bad, &["someone-else/private", "why"]);
        assert_eq!(code, 4, "{bad:?} was accepted as a box name: {said}");
        assert!(said.contains("is not a box name"), "{bad:?}: {said}");
    }
    assert!(b.queued().is_empty(), "{:?}", b.queued());
    assert!(b.loose().is_empty(), "{:?}", b.loose());
    assert!(
        !b.fleet.join(".skein/gitgate/.skein").exists(),
        "a box name climbed out of the queue"
    );
}

#[test]
fn a_missing_argument_says_so_instead_of_aborting_the_shell_it_ran_in() {
    // `box-session.sh` runs under `set -u`, so an unguarded `$2` would abort with a bash error about
    // an unbound variable — from a command an agent typed, in the middle of its own work.
    let b = Box_::new("usage");
    let (code, out) = b.ask("web-main", &[]);
    assert_eq!(code, 4, "{out}");
    assert!(out.contains("usage:"), "{out}");
    assert!(
        !out.contains("unbound variable"),
        "the shell aborted instead of explaining: {out}"
    );
}

// That a box cannot read the fleet agent's token, or anything else under `.skein/private/`, is
// asserted against a real namespace in
// `tests/isolation_bwrap/private.rs::a_box_cannot_read_what_skein_keeps_under_private` (ISO-2).

/// **A token the host is replacing is looked at twice before it is believed gone**
/// (SKEIN-1553). On the shared mount a file being renamed into place can briefly fail to open. The
/// fake `sleep` places the file during the wait, as the rename finishing would.
///
/// What would make it fail: the helper's second `cat` removed (no token, so the push would fail or
/// the agent ask for access it has). The verb's own second look is
/// `fleet::boxrequest`'s `a_file_that_arrives_during_the_second_look_is_found`.
#[test]
fn a_token_that_arrives_during_the_second_look_is_found() {
    let b = Box_::new("settled-token");
    let token = b.tokens.join("acme%2Fthing");
    b.arrives_during_the_wait(&token, "APP-TOKEN-FOR-THING");
    let said = b.credential("github.com", "acme/thing.git");
    assert!(
        said.contains("password=APP-TOKEN-FOR-THING"),
        "a token placed between two looks was passed over: {said:?}"
    );
}

/// **A box's request, filed through the real verb, is granted by a pair the owner allowed for
/// another box of its repository** — and only that one (SKEIN-1634). The owner grants `web-main`'s
/// ask for `acme/thing` "always for this pair of repos"; then `web-two`, of the same repository,
/// asks through `skein box-request write` as its git shim does, and the host's pass answers
/// it: granted, told so in its own inbox, and a grant on record for it. `api-main`'s ask for the
/// same repository waits for its owner.
///
/// What would make it fail: the pass not reading the queue the verb writes (`web-two` waits);
/// the pair keyed by the target alone (`api-main` is granted) or not recorded at all; the grant
/// made without `gitgate::decide` (nothing in the inbox).
#[test]
fn a_pair_grant_answers_the_next_box_of_that_repo_as_it_asks() {
    let _lock = common::env_lock();
    let b = Box_::new("pair");
    let home = b.fleet.join("home");
    let mut env = common::env_pins();
    env.set("SKEIN_HOME", &home);
    env.set("SKEIN_FLEET_ROOT", &b.fleet);
    fs::create_dir_all(&home).unwrap();
    fs::write(
        home.join("repos.json"),
        r#"[{"id":"web","source":"https://github.com/acme/web.git","store":"/nonexistent","agent":"claude","identity":"me"},
            {"id":"api","source":"https://github.com/acme/api.git","store":"/nonexistent","agent":"claude","identity":"me"}]"#,
    )
    .unwrap();
    fs::write(
        home.join("identities.json"),
        r#"{"identities":[{"id":"me","name":"Personal","credentials":[]}]}"#,
    )
    .unwrap();
    skein::gitgate::store_repo_token("acme/thing", "skein-test-pat").expect("a stored token");

    let (code, out) = b.ask("web-main", &["acme/thing", "the", "shared", "type"]);
    assert_eq!(code, 0, "{out}");
    let first = &b.filed_under("web-main")[0];
    let rendered = skein::gitgate::Request {
        id: first["id"].as_str().unwrap().into(),
        box_name: "web-main".into(),
        repo: "acme/thing".into(),
        state: "pending".into(),
        ..Default::default()
    };
    skein::gitgate::decide_for_pair(&rendered).expect("granted for the pair");

    for who in ["web-two", "api-main"] {
        let (code, out) = b.ask(who, &["acme/thing", "the", "same", "type"]);
        assert_eq!(code, 0, "{out}");
    }
    let granted = skein::gitgate::answer_by_pairs();
    assert_eq!(
        granted.iter().map(|(b, _)| b.as_str()).collect::<Vec<_>>(),
        ["web-two"],
        "{granted:?}"
    );
    let two = b.filed_under("web-two")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let told: Vec<String> = fs::read_dir(home.join("boxes/web-two/inbox"))
        .unwrap()
        .flatten()
        .map(|e| {
            let m: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(e.path()).unwrap()).unwrap();
            told_by_fields(&m)
        })
        .collect();
    assert_eq!(
        told,
        [format!(
            "write request {two} \"write access to acme/thing\", granted"
        )]
    );
    let held: Vec<(String, String)> = skein::gitgate::grants()
        .into_iter()
        .map(|g| (g.box_name, g.expires))
        .collect();
    assert_eq!(
        held,
        [
            ("web-main".to_string(), String::new()),
            ("web-two".to_string(), String::new()),
        ]
    );
    let api = b.filed_under("api-main")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        !skein::gitgate::decision_path("api-main", &api)
            .unwrap()
            .exists(),
        "api-main's ask was answered"
    );
}

/// The `git` that box `name` runs when its start finds `git` on `path`: the shim the start writes
/// into the box's `bin`, with what the start binds at `git.real` linked there, as bwrap mounts it.
fn git_of_a_box(boxes: &Path, name: &str, path: &Path) -> PathBuf {
    use skein::fleet::boxstart::{command_binds, CommandsOf, Held};
    use std::os::fd::{FromRawFd, OwnedFd};
    let root = boxes.join(name);
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let words = command_binds(&CommandsOf {
        box_name: name,
        root: root.to_str().unwrap(),
        bin: &Held::open_path(&bin).unwrap(),
        fleet_root: boxes.to_str().unwrap(),
        fleet_name: "a-fleet",
        own_repo: "",
        path: path.to_str().unwrap(),
        agent_sock: None,
        docker: None,
    })
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    let [bind, runs, at, from_fd, shim, _over] = words.as_slice() else {
        panic!("{name}: not one command, bound with its shim: {words:?}");
    };
    assert_eq!([bind.as_str(), from_fd], ["--ro-bind", "--ro-bind-fd"]);
    // SAFETY: a descriptor left open for bwrap, owned by nothing here.
    drop(unsafe { OwnedFd::from_raw_fd(shim.parse().unwrap()) });
    fs::remove_file(at).unwrap();
    std::os::unix::fs::symlink(runs, at).unwrap();
    bin.join("git")
}

/// **A box started inside a box says once that GitHub cannot be reached** (SKEIN-965): the `git` its start
/// finds is the outer box's shim, and its own shim runs the git behind that one. The outer box's
/// name for that git is one its shim has to quote. A box inside the inner one says it once too.
///
/// The git and the `curl` that asks whether GitHub answers are both `false`, so every call fails and
/// every shim that ran it finds that GitHub does not answer.
///
/// What makes it fail: a start that puts its shim over the outer box's; one that cannot read a
/// quoted name.
#[test]
fn a_box_started_inside_a_box_says_once_that_github_cannot_be_reached() {
    let b = Box_::new("stacked");
    let blocked = b.root.join("blocked");
    fs::create_dir_all(&blocked).unwrap();
    let no = ["/usr/bin/false", "/bin/false"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .expect("a `false`");
    for name in ["git", "curl"] {
        std::os::unix::fs::symlink(no, blocked.join(name)).unwrap();
    }
    let boxes = b.root.join("the boxes");
    let mut path = blocked.clone();
    for name in ["outer", "inner", "innermost"] {
        let git = git_of_a_box(&boxes, name, &path);
        let out = Command::new("sh")
            .arg(&git)
            .args(["ls-remote", "https://github.com/acme/thing.git"])
            .env("PATH", format!("{}:/usr/bin:/bin", blocked.display()))
            .env("SKEIN_GIT_TOKENS", &b.tokens)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{name}: git did not fail: {said}");
        assert_eq!(
            said.matches("GitHub cannot be reached from the sandbox")
                .count(),
            1,
            "{name}: one blocked call, said other than once: {said}"
        );
        path = git.parent().unwrap().to_path_buf();
    }
}

/// **The `git` in a box says that GitHub is blocked only once that is known**: the box goes to GitHub
/// direct, the sandbox's proxy gets there or refuses to, and direct still fails after it. Anything
/// else is GitHub not answering, which is worth another try before the owner is asked.
///
/// The git always fails, and the `curl` answers a request through the proxy as each case says, and a
/// direct one with a failed connection, but for one case where it is back by the second try.
///
/// What makes it fail: the wall said of any failed connection, or never; the proxy's own 502 taken
/// for GitHub; the proxy asked for a box that already goes through one; or no second look.
#[test]
fn a_boxs_git_says_github_is_blocked_only_when_that_is_known() {
    let b = Box_::new("walled");
    let bin = b.root.join("stand-ins");
    fs::create_dir_all(&bin).unwrap();
    crate::common::write_executable(bin.join("git"), "#!/bin/sh\nexit 128\n");
    crate::common::write_executable(
        bin.join("curl"),
        "#!/bin/sh\ncase \" $* \" in *' -x '*) printf %s \"$PROXY_SAYS\"; exit ;; esac\n\
         echo x >> \"$TRIED\"\n[ \"$(grep -c x \"$TRIED\")\" = \"$BACK_AT\" ] || exit 7\n",
    );
    let git = git_of_a_box(&b.root.join("boxes"), "walled-main", &bin);
    let direct = "localhost,github.com,api.github.com";
    let wall = "GitHub is blocked by the sandbox's network policy";
    let lost = "GitHub cannot be reached from the sandbox just now. Try again in a minute";
    for (n, (what, no_proxy, proxy_says, back_at, want)) in [
        ("GitHub answers the proxy", direct, "200 401", "", wall),
        ("the proxy refuses", direct, "403 000", "", wall),
        ("nothing answers", direct, "000 000", "", lost),
        ("the proxy cannot either", direct, "000 502", "", lost),
        ("behind the broker", "localhost", "200 401", "", lost),
        ("back a moment later", direct, "200 401", "2", ""),
    ]
    .into_iter()
    .enumerate()
    {
        let out = Command::new("sh")
            .arg(&git)
            .args(["fetch"])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("SKEIN_GIT_TOKENS", &b.tokens)
            .env("HTTPS_PROXY", "http://127.0.0.1:1")
            .env("NO_PROXY", no_proxy)
            .env("PROXY_SAYS", proxy_says)
            .env("TRIED", b.root.join(format!("tried-{n}")))
            .env("BACK_AT", back_at)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(128), "{what}: {said}");
        for line in [wall, lost] {
            assert_eq!(said.contains(line), line == want, "{what}: {said}");
        }
    }
}

/// A box's `git` shim over the real git, and repositories to push from. A push over ssh lands in one
/// bare repository on this disk, whatever URL it was for, and that URL's repository is written down:
/// where git took the push, beside what the shim asked for.
struct Pushes {
    b: Box_,
    real: PathBuf,
    shim: PathBuf,
    asked: PathBuf,
    ran: PathBuf,
    went: PathBuf,
    ssh: PathBuf,
}

impl Pushes {
    fn new(what: &str) -> Pushes {
        let b = Box_::new(what);
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .map(|d| d.join("git"))
            // In a box the first `git` is skein's own shim, which would file these pushes as asks of
            // the box the test runs in; the git behind it is the one it names.
            .find_map(|p| {
                let bytes = fs::read(&p).ok()?;
                if !bytes.starts_with(b"#!") {
                    return Some(p);
                }
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .find_map(|l| l.strip_prefix("skein_git="))
                    .map(|l| PathBuf::from(l.trim_matches(['\'', '"'])))
            })
            .expect("git");
        let boxes = b.root.join("boxes");
        // What the shim files its ask through, there before the start that names it: it writes down
        // the words it was given.
        let asked = b.root.join("asked");
        let files = boxes.join(".skein/skein");
        fs::create_dir_all(files.parent().unwrap()).unwrap();
        crate::common::write_executable(
            &files,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n",
                asked.display()
            ),
        );
        let only_git = b.root.join("only-git");
        fs::create_dir_all(&only_git).unwrap();
        // The git behind the shim writes down each command it is run with.
        let ran = b.root.join("ran");
        crate::common::write_executable(
            only_git.join("git"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexec '{}' \"$@\"\n",
                ran.display(),
                real.display()
            ),
        );
        let shim = git_of_a_box(&boxes, "web-main", &only_git);

        let bare = b.root.join("pushed.git");
        let went = b.root.join("went");
        let ssh = b.root.join("ssh");
        // Its last word is the command for the other side: `git-receive-pack '<owner>/<name>.git'`.
        crate::common::write_executable(
            &ssh,
            format!(
                "#!/bin/sh\nfor last; do :; done\nprintf '%s\\n' \"$last\" >> '{}'\nexec '{}' receive-pack '{}'\n",
                went.display(),
                real.display(),
                bare.display()
            ),
        );
        let p = Pushes {
            b,
            real,
            shim,
            asked,
            ran,
            went,
            ssh,
        };
        p.git(&p.b.root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
        p.git(&bare, &["config", "receive.advertisePushOptions", "true"]);
        p
    }

    /// Run the real git, to set something up.
    fn git(&self, dir: &Path, args: &[&str]) {
        let out = Command::new(&self.real)
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// A repository with one commit on `branch`, each of whose `remotes` is GitHub's
    /// `acme/<branch>-<remote>`.
    fn repo(&self, name: &str, branch: &str, remotes: &[&str]) -> PathBuf {
        let dir = self.b.root.join(name);
        fs::create_dir_all(&dir).unwrap();
        self.git(&dir, &["init", "-q", "-b", branch]);
        for (k, v) in [
            ("user.name", "t"),
            ("user.email", "t@example.com"),
            ("push.default", "current"),
        ] {
            self.git(&dir, &["config", k, v]);
        }
        self.git(&dir, &["commit", "-q", "--allow-empty", "-m", "one"]);
        for remote in remotes {
            let url = format!("git@github.com:acme/{branch}-{remote}.git");
            self.git(&dir, &["remote", "add", remote, &url]);
        }
        dir
    }

    /// Run the box's `git` in `dir`: the asks it filed, the repositories git pushed to, whether it
    /// succeeded, and what it said.
    fn run(&self, dir: &Path, args: &[&str]) -> (Vec<String>, Vec<String>, bool, String) {
        self.run_with(dir, args, &[])
    }

    /// [`Pushes::run`] in a box whose environment has `env` too, and no other proxy.
    fn run_with(
        &self,
        dir: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> (Vec<String>, Vec<String>, bool, String) {
        for f in [&self.asked, &self.ran, &self.went] {
            let _ = fs::remove_file(f);
        }
        let out = Command::new("sh")
            .arg(&self.shim)
            .args(args)
            .current_dir(dir)
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .env_remove("http_proxy")
            .env_remove("HTTPS_PROXY")
            .env_remove("https_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .envs(env.iter().copied())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_SSH", &self.ssh)
            .env("GIT_SSH_VARIANT", "ssh")
            .env_remove("GIT_SSH_COMMAND")
            .env("SKEIN_GIT_TOKENS", &self.b.tokens)
            .env("SKEIN_GITHUB_REACH_URL", "http://127.0.0.1:1/")
            .env_remove("SKEIN_GIT_ASKED")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let lines = |f: &Path, before: &str, after: &str| -> Vec<String> {
            fs::read_to_string(f)
                .unwrap_or_default()
                .lines()
                .map(|l| {
                    l.strip_prefix(before)
                        .and_then(|l| l.strip_suffix(after))
                        .unwrap_or_else(|| panic!("git {args:?}: unexpected {l:?}"))
                        .to_string()
                })
                .collect()
        };
        (
            lines(&self.asked, "box-request write web-main ", ""),
            lines(&self.went, "git-receive-pack '", ".git'"),
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Run each push in its directory and check that it files one ask, `want`, and that git did
    /// push to the repository the ask names. Every case that does not is told, not only the first.
    fn each_asks(&self, cases: &[(&Path, &[&str], &str)]) {
        let mut wrong = String::new();
        for (dir, args, want) in cases {
            // Each has something to push. With nothing to push the other side is gone at once, and
            // git, writing it a push option, is now and then ended by the closed pipe.
            let heads = self.b.root.join("pushed.git/refs/heads");
            fs::remove_dir_all(&heads).unwrap();
            fs::create_dir(&heads).unwrap();
            let (asked, went, ok, said) = self.run(dir, args);
            let repo = want.split(' ').next().unwrap();
            // An `ssh://` URL hands the other side its path with the slash in front.
            let there = went.iter().any(|w| w.trim_start_matches('/') == repo);
            if asked != [*want] || !there || !ok {
                wrong += &format!(
                    "\ngit {args:?}: wanted {want:?}, asked {asked:?}, pushed to {went:?}, \
                     succeeded {ok}: {said}"
                );
            }
        }
        assert!(wrong.is_empty(), "{wrong}");
    }
}

/// **A push to a repository this box holds a token for files no ask, in whatever case its address
/// spells the name** (SKEIN-2142). What would make it fail: the shim looking for the token by the
/// address's own spelling (`acme/main-Tools` is asked for, which the box has).
#[test]
fn a_push_to_a_repository_with_a_token_asks_nothing_in_any_case() {
    let p = Pushes::new("case");
    let dir = p.repo("case", "main", &["Tools", "other"]);
    p.b.place_token("Acme/main-tools", "WRITE");
    let (asked, went, ok, said) = p.run(&dir, &["push", "Tools"]);
    assert_eq!((asked, ok), (Vec::new(), true), "{went:?} {said}");
    p.each_asks(&[(&dir, &["push", "other"], "acme/main-other pushing main")]);
}

/// **Whether GitHub can be reached is asked the way git goes** (SKEIN-2142): a box whose way is a proxy
/// that answers is not told that GitHub cannot be reached because nothing answers without it. What would
/// make it fail: the probe leaving the proxy out (`--noproxy`).
#[test]
fn a_box_whose_proxy_answers_is_not_told_that_github_cannot_be_reached() {
    use std::io::{Read, Write};
    let p = Pushes::new("way");
    let dir = p.repo("way", "main", &[]);
    let blocked = "GitHub cannot be reached from the sandbox";
    let args = ["fetch", "https://127.0.0.1:1/nope.git"];
    let (_, _, ok, said) = p.run(&dir, &args);
    assert!(!ok && said.contains(blocked), "the premise: {said}");
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", proxy.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in proxy.incoming().flatten() {
            let _ = s.read(&mut [0u8; 4096]);
            let _ = s.write_all(b"HTTP/1.1 401 No\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let (_, _, ok, said) = p.run_with(&dir, &args, &[("http_proxy", &at)]);
    assert!(!ok && !said.contains(blocked), "{said}");
}

/// **A push is asked about in the repository it pushes, however git is told which one**
/// (SKEIN-2069): the shim of a box standing in one repository, given `-C`, `--git-dir` or `-c`
/// before the verb, files the ask for the other one's remote and names its branch. A push option's
/// own value is not taken for the remote.
///
/// What makes it fail: the shim asking the real git for the branch, the remote or its URL without
/// the options before the verb (the ask names the repository it stands in); `--git-dir`'s value read
/// as the verb (none is filed); `-o`'s value read as the remote (none is filed).
#[test]
fn a_push_to_a_repository_elsewhere_asks_for_that_one() {
    let p = Pushes::new("elsewhere");
    let here = p.repo("here", "main", &["origin", "fork"]);
    // A path with a space, which the shim has to hand on whole.
    let there = p.repo("over there", "topic", &["origin", "fork"]);
    // Its branch follows `fork`, which only the repository itself can say.
    p.git(&there, &["config", "branch.topic.remote", "fork"]);
    let at = there.to_str().unwrap();
    let git_dir = there.join(".git");
    let git_dir = git_dir.to_str().unwrap();
    p.each_asks(&[
        (&here, &["push"], "acme/main-origin pushing main"),
        (&here, &["-C", at, "push"], "acme/topic-fork pushing topic"),
        (
            &here,
            &["-C", at, "push", "origin"],
            "acme/topic-origin pushing topic",
        ),
        (
            &here,
            &["--git-dir", git_dir, "push"],
            "acme/topic-fork pushing topic",
        ),
        (
            &here,
            &["-c", "branch.main.remote=fork", "push"],
            "acme/main-fork pushing main",
        ),
        (
            &here,
            &["push", "-o", "ci.skip", "fork", "HEAD:refs/heads/x"],
            "acme/main-fork pushing main",
        ),
    ]);
}

/// **The ask names the repository git pushes to, whichever setting or option decides it**
/// (SKEIN-2091): `branch.<name>.pushRemote`, `remote.pushDefault`, a remote's `pushurl`,
/// `url.<base>.pushInsteadOf`, `push --repo`, and the one remote there is when it is not `origin`.
///
/// What makes it fail: any one of them not read, or read in another order than git does; the fetch
/// URL read for the push URL; a push to two URLs asked for by the one this box may write.
#[test]
fn a_push_asks_for_the_repository_git_pushes_to() {
    let p = Pushes::new("pushwhere");
    p.b.place_token("acme/held", "skein-test-write-held");
    let two = p.repo("two", "main", &["origin", "fork"]);
    let only = p.repo("only", "solo", &["upstream"]);
    let detached = p.repo("detached", "gone", &["origin", "fork"]);
    p.git(&detached, &["tag", "v1"]);
    p.git(&detached, &["checkout", "-q", "--detach"]);
    let to_fork = "acme/main-fork pushing main";
    let to_origin = "acme/main-origin pushing main";
    let rewritten = "url.ssh://git@github.com/acme/.pushInsteadOf=https://example.com/";
    p.each_asks(&[
        (
            &two,
            &["-c", "branch.main.pushRemote=fork", "push"],
            to_fork,
        ),
        (&two, &["-c", "remote.pushDefault=fork", "push"], to_fork),
        (
            &two,
            &[
                "-c",
                "branch.main.remote=origin",
                "-c",
                "remote.pushDefault=fork",
                "push",
            ],
            to_fork,
        ),
        (
            &two,
            &[
                "-c",
                "remote.pushDefault=origin",
                "-c",
                "branch.main.pushRemote=fork",
                "push",
            ],
            to_fork,
        ),
        (
            &detached,
            &["-c", "remote.pushDefault=fork", "push", "--tags"],
            "acme/gone-fork pushing HEAD",
        ),
        (&only, &["push"], "acme/solo-upstream pushing solo"),
        (
            &two,
            &[
                "-c",
                "remote.origin.pushurl=git@github.com:acme/elsewhere.git",
                "push",
                "origin",
            ],
            "acme/elsewhere pushing main",
        ),
        (
            &two,
            &[
                "-c",
                "remote.origin.pushurl=git@github.com:acme/held.git",
                "-c",
                "remote.origin.pushurl=git@github.com:acme/second.git",
                "push",
            ],
            "acme/second pushing main",
        ),
        (
            &two,
            &[
                "-c",
                rewritten,
                "-c",
                "remote.far.url=https://example.com/named.git",
                "push",
                "far",
            ],
            "acme/named pushing main",
        ),
        (
            &two,
            &[
                "-c",
                rewritten,
                "push",
                "https://example.com/url.git",
                "HEAD",
            ],
            "acme/url pushing main",
        ),
        (&two, &["push", "--repo=fork"], to_fork),
        (&two, &["push", "--repo", "fork"], to_fork),
        (
            &two,
            &["-c", "branch.main.pushRemote=origin", "push", "--repo=fork"],
            to_fork,
        ),
        (&two, &["push", "--repo=fork", "origin", "HEAD"], to_origin),
        (
            &two,
            &["push", "--recurse-submodules", "no", "fork", "HEAD"],
            to_fork,
        ),
    ]);

    // An https URL as it stands. Nothing listens at the proxy, so git gets no further than trying.
    let (asked, _, ok, said) = p.run(
        &two,
        &[
            "-c",
            "http.proxy=http://127.0.0.1:1",
            "push",
            "https://github.com/acme/plain.git",
            "HEAD",
        ],
    );
    assert_eq!(asked, ["acme/plain pushing main"], "{said}");
    assert!(!ok, "a push through a proxy that is not there succeeded");

    // One the box holds the token for, and nothing else: no ask, and the push.
    let held = ["push", "git@github.com:acme/held.git", "HEAD"];
    let (asked, went, ok, said) = p.run(&two, &held);
    assert!(asked.is_empty() && ok, "asked {asked:?}: {said}");
    assert_eq!(went, ["acme/held"], "{said}");
}

/// **A push that only says what it would do asks for nothing** (SKEIN-2103): git runs it as it was
/// given, and the other side keeps what it had. Git reads an option of a push wherever it stands,
/// so the option is found after the remote, in a word it shares, and shortened.
///
/// What makes it fail: the dry run asked for like a push; an option after the remote not read; a
/// push option's own value, or a word after `--`, or a dry run taken back, read as a dry run.
#[test]
fn a_dry_run_push_files_no_ask() {
    let p = Pushes::new("dryrun");
    let here = p.repo("here", "main", &["origin", "fork"]);
    let mut wrong = String::new();
    for args in [
        &["push", "--dry-run"][..],
        &["push", "-n", "fork"],
        &["push", "origin", "HEAD", "--dry-run"],
        &["push", "origin", "-fnv", "HEAD"],
        &["push", "--dry", "-o", "x", "origin"],
        &["push", "-no", "x", "origin"],
        &["push", "--no-dry-run", "-n", "origin"],
    ] {
        // How it exits is git's: one with a push option is now and then ended by the pipe the other
        // side closed first.
        let (asked, went, _, said) = p.run(&here, args);
        let ran = fs::read_to_string(&p.ran).unwrap_or_default();
        if !asked.is_empty() || went.len() != 1 || ran.trim_end() != args.join(" ") {
            wrong +=
                &format!("\ngit {args:?}: asked {asked:?}, tried {went:?}, ran {ran:?}: {said}");
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
    let kept = fs::read_dir(p.b.root.join("pushed.git/refs/heads"))
        .unwrap()
        .count();
    assert_eq!(kept, 0, "a dry run pushed");

    let to_fork = "acme/main-fork pushing main";
    p.each_asks(&[
        (&here, &["push", "-o", "-n", "fork"], to_fork),
        (&here, &["push", "-on", "fork"], to_fork),
        (
            &here,
            &["push", "--dry-run", "--no-dry-run", "fork"],
            to_fork,
        ),
        (&here, &["push", "--", "fork", "HEAD"], to_fork),
        (&here, &["push", "fork", "HEAD", "-o", "origin"], to_fork),
    ]);
}

/// **A push by an alias, or to GitHub's ssh on port 443, asks like any other** (SKEIN-2103), and an
/// everyday command is still git run once and nothing before it.
///
/// What makes it fail: the alias not read, or read without the options before it, only one deep, or
/// without the words given after it, or one with a quoted space split at that space;
/// `ssh.github.com` not known for GitHub, or the port in an address read as the owner; git's
/// configuration read for a command of its own.
#[test]
fn a_push_by_alias_or_over_port_443_asks_too() {
    let p = Pushes::new("alias");
    let here = p.repo("here", "main", &["origin", "fork"]);
    let there = p.repo("over there", "topic", &["origin", "fork"]);
    for (name, is) in [
        ("p", "push"),
        ("pf", "push --quiet fork"),
        ("deep", "pf HEAD"),
        ("try", "push --dry-run"),
        ("st", "status"),
        ("shell", "!true push origin"),
        ("quoted", "push -o \"a b\" fork"),
        ("lg", "log --format='%h %s'"),
    ] {
        p.git(&here, &["config", &format!("alias.{name}"), is]);
    }
    p.git(&there, &["config", "alias.away", "push fork"]);
    let at = there.to_str().unwrap();
    let to_origin = "acme/main-origin pushing main";
    let to_fork = "acme/main-fork pushing main";
    p.each_asks(&[
        (&here, &["p"], to_origin),
        (&here, &["p", "fork", "HEAD"], to_fork),
        (&here, &["pf"], to_fork),
        (&here, &["deep"], to_fork),
        (&here, &["quoted"], to_fork),
        (&here, &["quoted", "HEAD"], to_fork),
        (&here, &["-C", at, "away"], "acme/topic-fork pushing topic"),
        (&here, &["-c", "alias.now=push fork", "now"], to_fork),
        (
            &here,
            &["push", "ssh://git@ssh.github.com:443/acme/late.git", "HEAD"],
            "acme/late pushing main",
        ),
        (
            &here,
            &["push", "ssh://git@github.com:22/acme/port.git", "HEAD"],
            "acme/port pushing main",
        ),
        (
            &here,
            &["push", "git@ssh.github.com:acme/scp.git", "HEAD"],
            "acme/scp pushing main",
        ),
    ]);

    let mut wrong = String::new();
    for (args, before) in [
        (&["status"][..], 0),
        (&["log", "-1"], 0),
        (&["-C", at, "commit", "--dry-run"], 0),
        (&["try"], 1),
        (&["st"], 1),
        (&["shell"], 1),
        (&["lg"], 1),
        (&["lfs", "version"], 0),
        (&["subtree", "split", "-P", "none"], 0),
        (&["nothing-of-this-name"], 1),
    ] {
        let (asked, _, _, said) = p.run(&here, args);
        let ran = fs::read_to_string(&p.ran).unwrap_or_default();
        let ran: Vec<&str> = ran.lines().collect();
        if !asked.is_empty() || ran.len() != before + 1 || ran[before] != args.join(" ") {
            wrong += &format!("\ngit {args:?}: asked {asked:?}, ran {ran:?}: {said}");
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// **`git subtree push` asks like the push it makes** (SKEIN-2110), once.
///
/// What makes it fail: `subtree` left to git, which pushes past the shim; an option's own value read
/// as the repository; an ask for one that lacks a word and so pushes nothing.
#[test]
fn a_subtree_push_asks_too() {
    let p = Pushes::new("subtree");
    let here = p.repo("here", "main", &["origin", "fork"]);
    let there = p.repo("over there", "topic", &["origin", "fork"]);
    for dir in [&here, &there] {
        fs::create_dir(dir.join("part")).unwrap();
        fs::write(dir.join("part/file"), "x").unwrap();
        p.git(dir, &["add", "part"]);
        p.git(dir, &["commit", "-q", "-m", "two"]);
    }
    let at = there.to_str().unwrap();
    let to_fork = "acme/main-fork pushing main";
    p.each_asks(&[
        (
            &here,
            &["subtree", "push", "--prefix=part", "fork", "main"],
            to_fork,
        ),
        (
            &here,
            &["subtree", "-P", "part", "push", "fork", "main"],
            to_fork,
        ),
        (
            &here,
            &["-C", at, "subtree", "push", "-P", "part", "fork", "x"],
            "acme/topic-fork pushing topic",
        ),
    ]);
    for args in [
        &["subtree", "push", "-P", "part", "fork"][..],
        &["subtree", "push", "-h"],
    ] {
        let (asked, went, _, said) = p.run(&here, args);
        assert!(asked.is_empty() && went.is_empty(), "git {args:?}: {said}");
    }
}

/// **A command that may push where skein cannot tell is run, and when it fails says that and how to
/// ask, in one line** (SKEIN-2110): an alias that is a shell command naming `push`, which is run only
/// as git runs it, and `git lfs push`. Nothing is filed for it.
///
/// What makes it fail: the line not said, or said of a command that worked or that names no push; an
/// ask filed on a guess.
#[test]
fn a_push_skein_cannot_read_says_how_to_ask() {
    let p = Pushes::new("unsure");
    let here = p.repo("here", "main", &["origin"]);
    for (name, is) in [
        ("fails", "!echo ran >> ran-it; git push nowhere HEAD"),
        ("works", "!git push origin HEAD"),
        ("other", "!false"),
    ] {
        p.git(&here, &["config", &format!("alias.{name}"), is]);
    }
    let mut wrong = String::new();
    for (args, ok, says) in [
        (&["fails"][..], false, 1),
        (&["works"], true, 0),
        (&["other"], false, 0),
        // Whether git-lfs is installed or not, this fails.
        (&["lfs", "push", "nowhere", "main"], false, 1),
    ] {
        let (asked, _, worked, said) = p.run(&here, args);
        let line = format!(
            "skein: `git {}` may push, and skein cannot tell where to",
            args[0]
        );
        let told = said.lines().filter(|l| l.starts_with(&line));
        let told = told
            .filter(|l| l.ends_with("with skein_request_write."))
            .count();
        if !asked.is_empty() || worked != ok || told != says {
            wrong += &format!("\ngit {args:?}: asked {asked:?}, succeeded {worked}: {said}");
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
    assert_eq!(fs::read_to_string(here.join("ran-it")).unwrap(), "ran\n");
}

/// **A command that only names `push` is git's, run once as it was given, and files no ask**
/// (SKEIN-2091): git shows a page, a version or a path, and pushes nothing.
///
/// What makes it fail: `push` read as the verb after an option that has git print and stop
/// (git is asked where the push goes first), or push's own `--help` or `-h` read as one more option
/// of a push (an ask is filed).
#[test]
fn asking_git_about_push_files_no_ask() {
    let p = Pushes::new("nopush");
    let here = p.repo("here", "main", &["origin"]);
    // There to be asked for: the same repository's push files one.
    p.each_asks(&[(&here, &["push"], "acme/main-origin pushing main")]);
    let mut wrong = String::new();
    for args in [
        &["--help", "push"][..],
        &["-h", "push"],
        &["--version", "push"],
        &["-v", "push"],
        &["--exec-path", "push"],
        &["push", "--help"],
        &["push", "-h"],
    ] {
        let (asked, went, _, said) = p.run(&here, args);
        let ran = fs::read_to_string(&p.ran).unwrap_or_default();
        if !asked.is_empty() || !went.is_empty() || ran.trim_end() != args.join(" ") {
            wrong += &format!(
                "\ngit {args:?}: asked {asked:?}, pushed to {went:?}, ran {ran:?}: {said}"
            );
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// The sentence an inbox answer says, once its fields are checked to say the same (as
/// `mailbox::told` does for the unit tests): the box reads only the fields.
fn told_by_fields(m: &serde_json::Value) -> String {
    let fields: skein::mailbox::Answers = serde_json::from_value(m["answers"].clone())
        .unwrap_or_else(|e| panic!("an answer with no fields ({e}): {m}"));
    let body = m["body"].as_str().unwrap_or_default().to_string();
    assert_eq!(
        skein::request::sentence(&fields),
        body,
        "the fields say something else: {m}"
    );
    body
}
