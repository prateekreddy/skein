//! A git run skein makes fleet-side: never a terminal, HTTPS and never SSH, the credential the
//! fleet holds for that repository, and a refusal said in skein's terms.

use super::*;

/// The environment variable [`FLEET_CREDENTIAL_HELPER`] reads the token out of.
///
/// A name of skein's own, so it cannot collide with anything git or the fleet already sets. The
/// helper below has to spell it a second time — `concat!` takes literals — and renaming one without
/// the other leaves git asking for a variable nothing sets, which is a helper that answers with an
/// EMPTY password rather than one that fails. That is why
/// [`tests::the_token_sent_is_the_one_filed_under_that_repository`] asserts on the stored token's
/// own characters coming back out of real git, and not merely on a `password=` line being there.
const FLEET_TOKEN_VAR: &str = "SKEIN_FLEET_GIT_TOKEN";

/// A `credential.helper` that answers from [`FLEET_TOKEN_VAR`] and from nothing else.
///
/// **The token reaches git through the environment and never through argv or a URL**, which is
/// docs/decisions/skein-and-its-boxes-share-one-uid.md's rule about secrets and the reason this is a helper rather than the one-liner that rewrites
/// `https://github.com/…` into `https://<token>@github.com/…`. A rewritten URL is in
/// `/proc/<pid>/cmdline`, in git's own error messages, and in the `origin` of anything cloned from
/// it; an environment variable is readable only by the same uid.
///
/// `git` runs a `!`-prefixed helper through `sh` with the operation appended, so `$1` here is
/// `get`, `store` or `erase`. Only `get` is answered: `store` and `erase` are git offering to
/// remember or forget a credential skein already keeps on disk, and a helper that acted on them
/// would be a second, unmanaged copy of the token.
const FLEET_CREDENTIAL_HELPER: &str = concat!(
    "!f() { test \"$1\" = get && ",
    "printf 'username=x-access-token\\npassword=%s\\n' \"$SKEIN_FLEET_GIT_TOKEN\"; }; f"
);

/// The file one stored credential's token lives in — `~/.skein/private/github-pats/<id>`.
///
/// The same path `gitgate::credential_token_path` writes and reads, spelled again here because that
/// one is private to its module. The duplication is deliberate and is covered rather than assumed:
/// this path is quoted at a person in [`git_refusal`], so naming the wrong directory would send
/// them to look somewhere skein never reads, and
/// [`tests::the_token_sent_is_the_one_filed_under_that_repository`] writes through this function
/// and reads back through [`crate::gitgate::credential_for`], so the two cannot drift apart in
/// silence.
fn stored_credential_path(id: &str) -> PathBuf {
    crate::config::private_dir().join("github-pats").join(id)
}

/// The file that says which repositories each stored credential is ticked for —
/// `~/.skein/identities.json` (SKEIN-1599; `github-pats.json` before it).
fn stored_credentials_path() -> PathBuf {
    // state-paths: named to the person; `state::identities` reads and writes it
    crate::state::home::identities(&crate::config::skein_home())
}

/// The fleet's optional read-only PAT — `~/.skein/private/github-read-token`, as
/// [`crate::gitgate::read_pat`] reads it.
fn read_credential_path() -> PathBuf {
    crate::config::private_dir().join("github-read-token")
}

/// What skein found to authenticate one **fleet-side** git run with, and where it looked.
///
/// Fleet-side means outside every box. `src/box-session.sh` wires a box's git up completely — a
/// `SKEIN_GIT_TOKENS` directory, `credential.useHttpPath`, a `credential.helper` — and none of
/// [`clone_mirror`] or [`fetch_mirror`] is inside a box, so none of that
/// reached them. Carried from [`fleet_git`] to [`git_refusal`] so a failure can name the
/// credential that was tried, or the files that were read looking for one, instead of passing
/// git's own words through.
pub(super) struct FleetGit {
    /// `owner/name`, when the remote is a GitHub repository a stored credential can be keyed to.
    /// `None` for anything else — a directory, a remote on some other host — which no stored PAT
    /// covers and which it would therefore be wrong to blame a missing PAT for.
    slug: Option<String>,
    /// Where the token handed to git came from, if one was — a stored file's path, or the name of
    /// the source that is not a file (`$GH_TOKEN`, the host's `gh` login).
    sent: Option<String>,
    /// This git is the clone that adds the repo, so there is no card yet to store a token on: a
    /// refusal points at Settings → GitHub identities, where a token is entered, and back to Add
    /// (SKEIN-1231; the add dialog has no token field, SKEIN-1768).
    adding: bool,
    /// The token sent is the one the person chose in the add dialog — pasted, or shared from another
    /// repo — rather than one skein resolved for itself.
    given: bool,
}

/// Wire up a git command skein runs fleet-side: never a terminal, and the credential the fleet
/// already holds.
///
/// **`GIT_TERMINAL_PROMPT=0` is the half that matters, and it matters most when no credential is
/// found at all** (SKEIN-951, SKEIN-954). All three call sites were a bare `Command::new("git")` —
/// no credential environment, no helper, and nothing stopping git from reaching its last resort,
/// which is to ask the terminal. On 2026-09-19 that stopped a `skein start` dead for twenty minutes at
/// `Username for 'https://github.com':`, the git process asleep inside `git remote-https` waiting on
/// a tty nobody was watching, with no way for the owner to tell what was being asked for.
///
/// Failing here is survivable and hanging is not, which is why the prompt is the bug rather than the
/// missing token: a box's start prints a warning and brings the box up from the mirror it
/// already has when [`fetch_mirror`] returns `Err`. Refusing turns a dead fleet into a line of text.
///
/// **The credential is chosen by the repository it covers, not by being first in the file** — and
/// by the same resolver every GitHub API call about this repository uses,
/// [`crate::gitgate::credential_for_repo`] (SKEIN-953), so the mirror, the queue and the verdict of
/// one repository cannot disagree about which token reaches it. `identities.json` records the
/// `owner/name` each stored token is good for, and that one comes first; then `$GH_TOKEN`, then the
/// read-only PAT, then the host's `gh` login. A fetch is a read, so the read token may answer it.
/// It is a fallback and not the preference: it is broad by design, so it may well not have been
/// granted the private repository in question, while a per-repo token covers exactly the
/// repository being fetched or it would not be filed under it.
///
/// Nothing is sent to a remote skein cannot key a credential to — see [`FleetGit::slug`]. A token
/// belonging to a person is not something to offer a host on the strength of a URL skein did not
/// recognise.
pub(super) fn fleet_git(command: &mut Command, repo: &Repo) -> FleetGit {
    wire(command, repo, None)
}

/// [`fleet_git`] for the clone that adds a repo, which is the one fleet-side git that may be
/// handed a token skein has not stored yet.
///
/// **The token chosen in the add dialog is the one the clone uses** (SKEIN-1231). A pasted one was
/// stored only after the add succeeded, so the clone of a private repository went out with nothing
/// — a new repository has no stored token to be resolved — was refused, and the token was thrown
/// away with the failed add. No add of a private repository could ever succeed.
///
/// Given here rather than stored first so that a token which cannot reach the repository is never
/// saved: [`add_repo_with_token`] stores it only once this clone has succeeded with it. The same
/// holds for a token shared from another repo. `given` is that token and the words that name it to
/// the person ("the token you pasted"); `None` resolves exactly as [`fleet_git`] does, and differs
/// only in how a refusal is worded.
pub(super) fn fleet_git_at_add(
    command: &mut Command,
    repo: &Repo,
    given: Option<(&crate::secret::Secret, &str)>,
) -> FleetGit {
    wire(command, repo, Some(given))
}

/// The wiring both of the above share. `at_add` is `None` for every fleet-side git but the add's
/// clone, and `Some(given)` for that one.
fn wire(
    command: &mut Command,
    repo: &Repo,
    at_add: Option<Option<(&crate::secret::Secret, &str)>>,
) -> FleetGit {
    let adding = at_add.is_some();
    let given = at_add.flatten();
    // First, and unconditionally. Every path below can decide there is no credential to send; none
    // of them may decide that git is allowed to ask a terminal instead.
    command.env("GIT_TERMINAL_PROMPT", "0");
    // HTTPS, and never SSH (SKEIN-1671, `docs/decisions/https-only.md`): git refuses the ssh
    // transport outright, so no fetch reaches for the host's ssh-agent or a key, and a GitHub SSH
    // address is rewritten to HTTPS, where the repo's token is what answers. `file` is a repo that
    // lives only on this machine, fetched from its master copy.
    command.env("GIT_ALLOW_PROTOCOL", "https:http:file");
    only_https(command, false);
    // That repo's boxes write the master copy, so git's half of the transport that runs in it runs
    // with nothing else to read (`boxgit`).
    if repo.machine_only {
        let far = crate::boxgit::far_side(&master_path(&repo.id), "upload-pack", &[], false);
        command.args(["-c", &format!("remote.origin.uploadpack={far}")]);
    }
    let Some(slug) = crate::gitgate::repo_slug(repo) else {
        return FleetGit {
            slug: None,
            sent: None,
            adding,
            given: false,
        };
    };
    if let Some((token, named)) = given {
        command.env(FLEET_TOKEN_VAR, token.expose());
        only_https(command, true);
        return FleetGit {
            slug: Some(slug),
            sent: Some(named.to_string()),
            adding,
            given: true,
        };
    }
    let (source, token) = crate::gitgate::credential_for_repo(&slug, crate::gitgate::Need::Read);
    let found = token.map(|token| {
        let from = match source {
            // The file is named, because a refusal sends a person to it. Looked up again for the
            // id rather than returned by the resolver, which answers for every caller and has no
            // business carrying a path only this one prints.
            crate::gitgate::GhToken::WritePat => format!(
                "the token stored at {}",
                crate::gitgate::credential_for(&slug)
                    .map(|(c, _)| stored_credential_path(&c.id))
                    .unwrap_or_else(stored_credentials_path)
                    .display()
            ),
            crate::gitgate::GhToken::ReadToken => {
                format!(
                    "the read-only token stored at {}",
                    read_credential_path().display()
                )
            }
            other => other.label().to_string(),
        };
        (from, token)
    });
    let Some((path, token)) = found else {
        return FleetGit {
            slug: Some(slug),
            sent: None,
            adding,
            given: false,
        };
    };
    command.env(FLEET_TOKEN_VAR, token.expose());
    only_https(command, true);
    FleetGit {
        slug: Some(slug),
        sent: Some(path),
        adding,
        given: false,
    }
}

/// The config every fleet-side git runs with, through `GIT_CONFIG_COUNT`: a GitHub SSH address
/// rewritten to HTTPS, as every box's gitconfig rewrites it (`fleet::boxgithub`), and — when a
/// token was found — [`FLEET_CREDENTIAL_HELPER`] as the only helper git asks.
///
/// One list, set whole each time, because `GIT_CONFIG_COUNT` is one number: a second writer that
/// set its own count would drop the first one's entries.
fn only_https(command: &mut Command, with_helper: bool) {
    let mut config: Vec<(&str, &str)> = vec![
        ("url.https://github.com/.insteadOf", "git@github.com:"),
        ("url.https://github.com/.insteadOf", "ssh://git@github.com/"),
    ];
    // `credential.helper` is a LIST, and the empty value is how git is told to forget the entries it
    // has accumulated from the fleet's own config files. Without the reset a helper configured there
    // — `store` pointing at a file with a stale token, say — is asked first and answers first, and
    // skein's token is never reached. With it, the only helper is the one after it.
    if with_helper {
        config.push(("credential.helper", ""));
        config.push(("credential.helper", FLEET_CREDENTIAL_HELPER));
    }
    command.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (i, (key, value)) in config.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{i}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{i}"), value);
    }
}

/// How long a clone or a fetch may say nothing before it is taken for stalled.
const STALLED: Duration = Duration::from_secs(300);

/// **Run a clone or a fetch for as long as it goes on moving** (SKEIN-2075): `command` was given
/// `--progress`, so git says how far it is about once a second while objects arrive, and one that
/// has said nothing for [`STALLED`] is stopped. How long it takes is the repository's size and the
/// line's speed, so it has no bound of its own. The progress is taken out of the `stderr` answered,
/// which is what a refusal quotes.
pub(super) fn transfer(command: &mut Command, label: &str) -> Result<std::process::Output, String> {
    let mut out = output_while_heard(command, STALLED).map_err(|why| format!("{label}: {why}"))?;
    out.stderr = without_progress(&String::from_utf8_lossy(&out.stderr)).into_bytes();
    Ok(out)
}

/// `said`, git's stderr, without the lines that say how far it is, its own and the remote's, or
/// which directory of skein's it writes to.
fn without_progress(said: &str) -> String {
    const TITLES: [&str; 10] = [
        "Cloning into ",
        "Enumerating objects: ",
        "Counting objects: ",
        "Compressing objects: ",
        "Writing objects: ",
        "Receiving objects: ",
        "Unpacking objects: ",
        "Resolving deltas: ",
        "Checking connectivity: ",
        "Total ",
    ];
    let kept: Vec<&str> = said
        .split(['\n', '\r'])
        .map(str::trim_end)
        .filter(|line| {
            let line = line.strip_prefix("remote: ").unwrap_or(line);
            !line.is_empty() && !TITLES.iter().any(|title| line.starts_with(title))
        })
        .collect();
    kept.join("\n")
}

/// Does this git failure look like one a credential would have prevented?
///
/// Deliberately a list of what git and GitHub actually say, and deliberately not "anything that
/// failed": a fetch that could not resolve `github.com` is not a missing token, and telling somebody
/// to go and store one would send them to fix the wrong thing. `repository not found` is in the list
/// because that is what GitHub answers for a private repository the caller cannot see — the same
/// words it uses for one that does not exist, which is why [`git_refusal`] offers the credential as
/// an explanation rather than asserting it.
fn refused_for_want_of_a_credential(stderr: &str) -> bool {
    let said = stderr.to_ascii_lowercase();
    [
        "terminal prompts disabled",
        "could not read username",
        "could not read password",
        "authentication failed",
        "invalid username or token",
        "repository not found",
        "403 forbidden",
    ]
    .iter()
    .any(|marker| said.contains(marker))
}

/// A failed fleet-side git run, said in skein's terms rather than only in git's.
///
/// git's last word for a missing credential is `fatal: could not read Username for
/// 'https://github.com': terminal prompts disabled`. True, and useless: it names neither the
/// repository nor anywhere a person could put a token, and the warning a box's start prints
/// around it ("is cloning from a mirror that could not be refreshed") names the box rather than the
/// credential. So this says which repository was being reached, which files skein read looking for
/// something to reach it with, and what to do — and then quotes git, because git's words are what a
/// search engine and the next person both recognise.
///
/// Only for failures that look like a credential problem. Everything else passes through unchanged,
/// so a network outage is still reported as a network outage.
pub(super) fn git_refusal(doing: &str, stderr: &str, auth: &FleetGit) -> String {
    let stderr = stderr.trim();
    if !refused_for_want_of_a_credential(stderr) {
        return format!("{doing}: {stderr}");
    }
    // The add's own clone. There is no card to send anybody to yet, and the add dialog takes no
    // token, so the next step named is the identities page, where tokens are entered (SKEIN-1231,
    // SKEIN-1768).
    if let (true, Some(slug)) = (auth.adding, &auth.slug) {
        let account = match (auth.given, &auth.sent) {
            (true, Some(from)) => format!(
                "GitHub turned down {from} for {slug} — it has expired, or it was not granted \
                 this repository — so nothing was saved"
            ),
            (false, Some(from)) => format!(
                "skein sent {from}, and GitHub turned it down — it has expired, or it does not \
                 cover {slug}"
            ),
            (_, None) => format!(
                "skein has no token that reaches {slug}, which is how GitHub answers for a private \
                 repository"
            ),
        };
        return format!(
            "{doing}: {account}. Give one of your identities a fine-grained token that covers \
             {slug}, with Contents read and write, under Settings → GitHub identities, and add it \
             again. git said: {stderr}"
        );
    }
    let account = match (&auth.slug, &auth.sent) {
        (_, Some(from)) => format!(
            "skein sent {from}, and it was refused — so it has expired, or it does not cover this \
             repository"
        ),
        (Some(slug), None) => format!(
            "skein had no GitHub credential to send for {slug}, which is exactly how a private \
             repository answers. It looks in {} for a stored token ticked for {slug} (the token \
             itself is then at {}), at $GH_TOKEN and $GITHUB_TOKEN, for a read-only token at {}, \
             and at the fleet sandbox's `gh` login; none had one. Tick {slug} on a token of its identity, or add one, under \
             Settings → GitHub identities",
            stored_credentials_path().display(),
            stored_credential_path("<id>").display(),
            read_credential_path().display(),
        ),
        (None, None) => format!(
            "skein keys its GitHub credentials by `owner/name` and could not read one out of this \
             remote, so nothing in {} can be matched to it and no token was sent",
            stored_credentials_path().display(),
        ),
    };
    format!("{doing}: {account}. git said: {stderr}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repos::testkit::no_host_credential;
    use crate::testutil::{env_lock, env_pins, tempdir};

    /// A repo record pointing at a GitHub URL, with no mirror and nothing on disk but its store.
    ///
    /// Deliberately not [`registered`]: these three tests are about what skein hands the git it
    /// spawns, and `registered` makes a mirror, which means running the real git before the
    /// interesting one.
    fn at_github(home: &Path, slug: &str) -> Repo {
        let id = slug.replace('/', "-");
        serde_json::from_value(serde_json::json!({
            "id": id,
            "source": format!("https://github.com/{slug}.git"),
            "store": home.join("store/.claude").to_string_lossy(),
            "agent": "claude",
        }))
        .unwrap()
    }

    /// A `git` on `$PATH` that records the environment it was spawned with and then answers exactly
    /// what git answers when it has no credential and no terminal to ask at. Returns the log.
    fn recording_git(home: &Path, env: &mut crate::testutil::EnvPins) -> PathBuf {
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let log = home.join("git-spawns.log");
        crate::testutil::write_executable(
            bin.join("git"),
            format!(
                "#!/bin/sh\n{{ echo \"ARGV: $*\"; env; echo '--- end ---'; }} >> '{}'\n\
                 echo \"fatal: could not read Username for 'https://github.com': terminal prompts \
                 disabled\" >&2\nexit 128\n",
                log.display()
            ),
        );
        env.set(
            "PATH",
            format!("{}:{}", bin.display(), env::var("PATH").unwrap_or_default()),
        );
        log
    }

    /// The one record in a [`recording_git`]-style log whose argv contains `argv`, from its
    /// `ARGV:` line to the next one.
    ///
    /// Picked out rather than searched as a whole, because a fleet-side operation can be more than
    /// one spawn (a clone is followed by `remote set-url` and `gc`), and an assertion that any line
    /// of the whole log reads `GIT_TERMINAL_PROMPT=0` would be satisfied by a spawn that is not the
    /// one that talks to the remote.
    fn spawn_of(log: &str, argv: &str) -> String {
        log.split("ARGV: ")
            .find(|record| record.lines().next().is_some_and(|l| l.contains(argv)))
            .map(|record| format!("ARGV: {record}"))
            .unwrap_or_default()
    }

    /// **Fleet-side git never waits on a terminal, and says which credential was missing**
    /// (SKEIN-951).
    ///
    /// `clone_mirror` and `fetch_mirror` run git *outside* every box, so none of the credential
    /// wiring `src/box-session.sh` does reached them and nothing set `GIT_TERMINAL_PROMPT`. A
    /// private remote with no usable token therefore reached git's last resort — asking the tty —
    /// and on 2026-09-19 a `skein start` sat on `Username for 'https://github.com':` for twenty
    /// minutes with nobody watching the terminal it was asking.
    ///
    /// Two assertions, and they fail for two different reasons on purpose. The first reads the
    /// environment of the process that was actually spawned, not a string in the source: deleting
    /// `command.env("GIT_TERMINAL_PROMPT", "0")` from [`fleet_git`] is the change that makes it
    /// fail, and it is the change that brings the hang back. The second is the refusal's own text —
    /// having [`git_refusal`] pass git's stderr through unchanged is the change that makes it fail,
    /// and that is the state where a person is told "could not read Username" and nothing about
    /// where skein looked.
    #[test]
    fn fleet_side_git_refuses_rather_than_asking_a_terminal_for_a_username() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        let log = recording_git(&home, &mut env);

        let repo = at_github(&home, "acme/thing");
        let why = ensure_mirror(&repo).expect_err("this git cannot make a mirror");

        let spawned = spawn_of(
            &fs::read_to_string(&log).unwrap_or_default(),
            "clone --mirror",
        );
        assert!(
            spawned.contains("ARGV: clone --mirror"),
            "the clone is not what got recorded, so the environment below is some other git's:\n\
             {spawned}"
        );
        assert!(
            spawned.lines().any(|line| line == "GIT_TERMINAL_PROMPT=0"),
            "the git skein spawned may still ask a terminal, which is the hang itself. Its \
             environment was:\n{spawned}"
        );

        for wanted in [
            "acme/thing",
            &crate::state::home::identities(&home).display().to_string(),
            &crate::state::home::private(&home)
                .join("github-read-token")
                .display()
                .to_string(),
        ] {
            assert!(
                why.contains(wanted),
                "the refusal never names {wanted}, so it cannot be acted on: {why}"
            );
        }

        // And the other direction, which is the part a decoration that fires on every failure would
        // get wrong: a fetch that could not resolve the host is not a missing token, and sending
        // somebody to store one would send them to fix the wrong thing. Making
        // `refused_for_want_of_a_credential` answer `true` unconditionally is the change that makes
        // this fail.
        let offline = git_refusal(
            "fetching thing",
            "fatal: unable to access 'https://github.com/acme/thing.git/': \
             Could not resolve host: github.com",
            &FleetGit {
                slug: Some("acme/thing".into()),
                sent: None,
                adding: false,
                given: false,
            },
        );
        assert!(
            !offline.contains("identities.json"),
            "a host that could not be resolved was reported as a credential to go and store: \
             {offline}"
        );
    }

    /// **A refusal quotes what git said was wrong, and not how far it had got.**
    ///
    /// What fails it: [`transfer`] answering stderr as it came, which since it asks for progress
    /// (SKEIN-2075) holds a line for each second of the transfer.
    #[test]
    fn a_failed_transfer_is_quoted_without_its_progress() {
        let said = "Cloning into bare repository '/x'...\n\
                    remote: Enumerating objects: 9, done.        \n\
                    remote: Counting objects:  11% (1/9)        \rremote: Counting objects: 100% \
                    (9/9), done.        \n\
                    Receiving objects:  11% (1/9)\rReceiving objects:  44% (4/9), 1.20 MiB | 1.00 \
                    MiB/s\rfatal: early EOF\nremote: Repository not found.\n";
        assert_eq!(
            without_progress(said),
            "fatal: early EOF\nremote: Repository not found."
        );
    }

    /// **The token sent is the one filed under this repository, and real git reads it back.**
    ///
    /// Two halves that a single-credential fixture would conflate. The first is selection: the file
    /// holds a credential for another repo *first*, so picking by position rather than by the
    /// `repos` field — which is what `gitgate::any_user_pat` does, and is SKEIN-953 — sends a token
    /// that cannot reach this remote. The second is that the wiring works at all: `git credential
    /// fill` is the real git binary, asked the same question the real fetch asks it, so a helper
    /// that is misspelled or reads the wrong variable answers nothing and the assertion fails.
    ///
    /// It also pins the path drift that [`stored_credential_path`] warns about: the token is
    /// written through that function and read back through `gitgate::credential_for`, so changing
    /// one directory name without the other fails here rather than in a refusal that points a
    /// person at a directory skein never reads.
    #[test]
    fn the_token_sent_is_the_one_filed_under_that_repository() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);

        fs::create_dir_all(crate::state::home::private(&home).join("github-pats")).unwrap();
        fs::write(
            crate::state::home::identities(&home),
            serde_json::json!({"identities": [{"id": "me", "credentials": [
                {"id": "first", "label": "some other repo", "repos": ["acme/other"]},
                {"id": "second", "label": "this repo", "repos": ["acme/thing"]},
            ]}]})
            .to_string(),
        )
        .unwrap();
        let wrong = "token-filed-under-the-other-repo";
        let right = "token-filed-under-this-repo";
        crate::secret::write(
            &stored_credential_path("first"),
            &crate::secret::Secret::new(wrong),
        )
        .unwrap();
        crate::secret::write(
            &stored_credential_path("second"),
            &crate::secret::Secret::new(right),
        )
        .unwrap();

        let (read_back, _) = crate::gitgate::credential_for("acme/thing")
            .expect("gitgate reads tokens back from somewhere other than stored_credential_path");
        assert_eq!(
            read_back.id, "second",
            "the credential filed under acme/thing is not the one that came back"
        );

        let repo = at_github(&home, "acme/thing");
        let mut command = Command::new("git");
        command
            .args(["credential", "fill"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let auth = fleet_git(&mut command, &repo);
        assert_eq!(
            auth.sent,
            Some(format!(
                "the token stored at {}",
                stored_credential_path("second").display()
            )),
            "skein did not choose the credential filed under the repo it is fetching"
        );

        let mut child = command.spawn().unwrap();
        {
            use std::io::Write;
            child
                .stdin
                .take()
                .unwrap()
                .write_all(b"protocol=https\nhost=github.com\npath=acme/thing.git\n\n")
                .unwrap();
        }
        let out = child.wait_with_output().unwrap();
        let filled = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(
            filled.contains(&format!("password={right}")),
            "git was given no usable credential by skein's wiring; it filled:\n{filled}\nand said:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !filled.contains(wrong),
            "git was handed the token filed under a different repository:\n{filled}"
        );
    }

    /// **Fleet-side git asks the same resolver as every GitHub call about the repository**
    /// (SKEIN-953): with no token stored for it, `$GH_TOKEN` comes before the read-only token —
    /// exactly as it does for that repository's queue — so the mirror and the queue cannot reach
    /// one private repository with two different credentials, or one of them with none.
    ///
    /// **What would make it fail:** `fleet_git` choosing by its own list again (stored token, then
    /// read token, and nothing else) — the read-only token is then what is sent, and `fleet-side git
    /// sent $GH_TOKEN` fails.
    #[test]
    fn fleet_side_git_picks_by_the_same_order_as_every_github_call() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        env.set("GH_TOKEN", "skein-test-env");
        crate::secret::make_dir(read_credential_path().parent().unwrap()).unwrap();
        crate::secret::write(
            &read_credential_path(),
            &crate::secret::Secret::new("skein-test-fleet-wide-read-token"),
        )
        .unwrap();

        let repo = at_github(&home, "acme/thing");
        let mut command = Command::new("git");
        let auth = fleet_git(&mut command, &repo);
        let token = command
            .get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new(FLEET_TOKEN_VAR))
            .and_then(|(_, v)| v)
            .map(|v| v.to_string_lossy().into_owned());
        assert_eq!(
            (auth.sent.as_deref(), token.as_deref()),
            (Some("$GH_TOKEN"), Some("skein-test-env")),
            "fleet-side git sent $GH_TOKEN, as the queue for this repository would"
        );
    }

    /// **A remote skein cannot key a credential to is sent no credential at all.**
    ///
    /// `github-pats` tokens belong to a person and are filed by `owner/name`. Offering one to a host
    /// skein did not recognise would be skein deciding, on the strength of an unparsed URL, to hand
    /// somebody's PAT to whoever is on the other end. Making [`fleet_git`] fall back to
    /// `gitgate::read_pat` before it has a slug is the change that makes this fail.
    ///
    /// `GIT_TERMINAL_PROMPT` is asserted here as well, and for its own reason: the credential search
    /// returns early on this path, so a fix that set the variable *after* finding a token would
    /// leave exactly this case — a remote skein knows least about — still able to hang.
    #[test]
    fn a_remote_skein_cannot_name_is_sent_no_credential() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        crate::secret::make_dir(read_credential_path().parent().unwrap()).unwrap();
        crate::secret::write(
            &read_credential_path(),
            &crate::secret::Secret::new("skein-test-fleet-wide-read-token"),
        )
        .unwrap();

        let elsewhere: Repo = serde_json::from_value(serde_json::json!({
            "id": "elsewhere",
            "source": "https://git.example.invalid/acme/thing.git",
            "store": home.join("store/.claude").to_string_lossy(),
            "agent": "claude",
        }))
        .unwrap();
        let mut command = Command::new("git");
        let auth = fleet_git(&mut command, &elsewhere);
        assert_eq!(
            auth.slug, None,
            "a non-GitHub remote parsed as a repository"
        );
        assert_eq!(
            auth.sent, None,
            "skein offered a stored PAT to a host it could not name"
        );

        let sent: std::collections::HashMap<_, _> = command
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            sent.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0"),
            "a remote with no credential is the one that hangs, and this one may still prompt: \
             {sent:?}"
        );
        assert!(
            !sent.contains_key(FLEET_TOKEN_VAR),
            "a token reached a remote skein could not key it to: {sent:?}"
        );
    }

    /// **Fleet-side git never speaks SSH: a GitHub SSH address is fetched over HTTPS, and any
    /// other is refused without ssh ever running** (SKEIN-1671).
    ///
    /// Real git, a real bare mirror, and no network: an `ssh` first on `$PATH` records every time it
    /// is spawned, and `$HTTPS_PROXY` is a port nothing listens on, so an HTTPS attempt fails at
    /// once and says which URL it was for. Two origins:
    ///
    /// 1. `git@github.com:acme/thing.git` — git must try `https://github.com/acme/thing.git` and
    ///    never ssh. Dropping the `insteadOf` pair from [`only_https`] makes it fail (git then
    ///    refuses the ssh transport instead of reaching HTTPS).
    /// 2. `ssh://git@gitlab.example.com/acme/tools` — refused by git, and ssh never spawned.
    ///    Deleting the `GIT_ALLOW_PROTOCOL` line from `wire` makes ssh run.
    #[test]
    fn fleet_side_git_never_speaks_ssh() {
        let _g = env_lock();
        let home = tempdir();
        let mut env = env_pins();
        env.set("SKEIN_HOME", &home);
        env.set(
            "SKEIN_FLEET_ROOT",
            crate::testutil::fleet_root_beside(&home),
        );
        no_host_credential(&home, &mut env);
        env.unset("GIT_SSH_COMMAND").unset("GIT_SSH");
        // No config of the machine's, so the rewrite to HTTPS can only be skein's own. Handed to
        // the fetch, never set for the process, where every other test's `git` would read it too
        // (SKEIN-1865).
        let gitconfig = crate::state::home::gitconfig(&home);
        fs::write(&gitconfig, "").unwrap();
        let git_env: &[(&str, &Path)] = &[
            ("GIT_CONFIG_GLOBAL", &gitconfig),
            ("GIT_CONFIG_SYSTEM", Path::new("/dev/null")),
        ];
        env.set("HTTPS_PROXY", "http://127.0.0.1:1")
            .set("https_proxy", "http://127.0.0.1:1")
            .unset("NO_PROXY")
            .unset("no_proxy");

        let log = home.join("ssh-spawns.log");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).unwrap();
        crate::testutil::write_executable(
            bin.join("ssh"),
            format!(
                "#!/bin/sh\necho \"ssh: $*\" >> '{}'\nexit 255\n",
                log.display()
            ),
        );
        env.set(
            "PATH",
            format!("{}:{}", bin.display(), env::var("PATH").unwrap_or_default()),
        );

        let fetch = |id: &str, remote: &str| {
            let repo: Repo = serde_json::from_value(serde_json::json!({
                "id": id,
                "source": remote,
                "store": home.join("store/.claude").to_string_lossy(),
                "agent": "claude",
            }))
            .unwrap();
            let mirror = mirror_path(&repo.id);
            fs::create_dir_all(&mirror).unwrap();
            crate::repos::testkit::git(&mirror, &["init", "--bare", "-q"]);
            crate::repos::testkit::git(&mirror, &["remote", "add", "origin", remote]);
            fetch_mirror_with(&repo, git_env).expect_err("nothing here can be fetched")
        };

        let why = fetch("thing", "git@github.com:acme/thing.git");
        assert!(
            why.contains("https://github.com/acme/thing.git"),
            "a GitHub SSH address was not fetched over HTTPS: {why}"
        );
        let why = fetch("tools", "ssh://git@gitlab.example.com/acme/tools");
        assert!(
            why.contains("transport 'ssh' not allowed"),
            "git did not refuse the ssh transport: {why}"
        );
        let ran = fs::read_to_string(&log).unwrap_or_default();
        assert!(ran.is_empty(), "fleet-side git ran ssh:\n{ran}");
    }
}
