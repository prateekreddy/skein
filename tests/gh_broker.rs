//! The GitHub broker, end to end (SKEIN-2002): a walled process holding only placeholders pushes
//! with git and calls `gh api`, against a fake GitHub that accepts only the real, made-up tokens.
//!
//! What is real here: the broker (`skein::ghbroker`, started in this process as skein-server starts
//! it), the credential helper (`src/git-credential-skein.sh`) and the `gh` shim
//! (`src/gh-shim.sh`) a box is given, the real `git`, `gh` and `curl`, and bwrap, which covers
//! `private/` the way the launcher does, so the walled process cannot read a real token even by
//! looking for one. What is fake: GitHub, which is a TLS server with its own made-up CA that serves
//! git's smart HTTP through `git http-backend` and two REST answers, and the tokens, which are
//! made up.
//!
//! Every token in this file is invented. None is, or resembles, a real credential.

mod common;
#[path = "common/tls_github.rs"]
mod tls_github;
use tls_github::{reply, serve_tls, Body, FakeCa, Seen};

use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// The made-up token the fake GitHub accepts for `o/r`.
const REAL: &str = "skein-test-token-for-o-r-0000";

/// The fake GitHub: git's smart HTTP for `o/r` through `git http-backend`, `GET /repos/o/r` on the
/// API, and a 401 for anything that does not carry [`REAL`].
async fn github(req: Request<Incoming>, root: PathBuf, seen: Seen) -> Response<Body> {
    use base64::Engine as _;
    let host = req
        .headers()
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_string();
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_string();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    seen.lock().unwrap().push(format!("{host} {path} {auth}"));
    let basic = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{REAL}"))
    );
    if host.starts_with("api.github.com") {
        return match (path.as_str(), auth == format!("token {REAL}")) {
            ("/repos/o/r", true) => reply(200, r#"{"id":7,"full_name":"o/r","private":true}"#),
            // As GitHub pages: the first page by name, its `Link` to the next by the number.
            ("/repos/o/r/labels", true) => {
                let mut r = reply(200, r#"[{"name":"first"}]"#);
                r.headers_mut().insert(
                    "link",
                    hyper::header::HeaderValue::from_static(
                        "<https://api.github.com/repositories/7/labels?page=2>; rel=\"next\"",
                    ),
                );
                r
            }
            ("/repositories/7/labels", true) => reply(200, r#"[{"name":"second"}]"#),
            _ => reply(401, r#"{"message":"Bad credentials"}"#),
        };
    }
    if !path.starts_with("/o/r.git/") {
        return reply(404, "not found");
    }
    if auth != basic {
        let mut r = reply(401, "auth required");
        r.headers_mut().insert(
            "www-authenticate",
            hyper::header::HeaderValue::from_static("Basic realm=\"GitHub\""),
        );
        return r;
    }
    // `git http-backend` as a CGI, with the whole request body on its stdin.
    let method = req.method().to_string();
    let content_type = req
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_string();
    let encoding = req
        .headers()
        .get("content-encoding")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = req.into_body().collect().await.unwrap().to_bytes();
    let mut child = tokio::process::Command::new("git")
        .arg("http-backend")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_PROJECT_ROOT", &root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", &path)
        .env("QUERY_STRING", &query)
        .env("REQUEST_METHOD", &method)
        .env("CONTENT_TYPE", &content_type)
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("HTTP_CONTENT_ENCODING", &encoding)
        .env("REMOTE_USER", "x-access-token")
        .env("REMOTE_ADDR", "127.0.0.1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use tokio::io::AsyncWriteExt as _;
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(&body).await.unwrap();
    drop(stdin);
    let out = child.wait_with_output().await.unwrap();
    let split = out
        .stdout
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (i, 4))
        .or_else(|| {
            out.stdout
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|i| (i, 2))
        })
        .unwrap();
    let head = String::from_utf8_lossy(&out.stdout[..split.0]).to_string();
    let mut r = reply(200, out.stdout[split.0 + split.1..].to_vec());
    for line in head.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        if k.eq_ignore_ascii_case("status") {
            let code = v
                .split_whitespace()
                .next()
                .unwrap_or("200")
                .parse()
                .unwrap_or(200);
            *r.status_mut() = StatusCode::from_u16(code).unwrap();
        } else if let (Ok(k), Ok(v)) = (
            hyper::header::HeaderName::from_bytes(k.trim().as_bytes()),
            hyper::header::HeaderValue::from_str(v),
        ) {
            r.headers_mut().insert(k, v);
        }
    }
    r
}

/// Another host, not GitHub: it answers with the `Authorization` it was sent, exactly.
async fn elsewhere(req: Request<Incoming>, seen: Seen) -> Response<Body> {
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_string();
    seen.lock().unwrap().push(auth.clone());
    reply(200, auth)
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Everything a test needs: the fake GitHub, the other host, a broker, and box `alpha` holding a
/// placeholder for `o/r` and nothing else.
struct Rig {
    /// Holds the fake servers and the broker; they stop when it drops.
    _rt: tokio::runtime::Runtime,
    tmp: PathBuf,
    home: PathBuf,
    proxy: String,
    ca_for_box: PathBuf,
    upstream_ca: PathBuf,
    placeholder: String,
    other: std::net::SocketAddr,
    github_seen: Seen,
    other_seen: Seen,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

fn rig(name: &str) -> Rig {
    let tmp = std::env::temp_dir().join(format!("skein-ghbroker-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let home = tmp.join("home");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    // GitHub's side: a bare `o/r` that takes pushes.
    let root = tmp.join("github");
    std::fs::create_dir_all(root.join("o")).unwrap();
    git(
        &root.join("o"),
        &["init", "--bare", "-q", "-b", "main", "r.git"],
    );
    git(
        &root.join("o/r.git"),
        &["config", "http.receivepack", "true"],
    );

    let fake_ca = FakeCa::new();
    let upstream_ca = tmp.join("upstream-ca.pem");
    std::fs::write(
        &upstream_ca,
        skein::ghbroker::ca::pem("CERTIFICATE", &fake_ca.der()),
    )
    .unwrap();
    let github_seen: Seen = Arc::default();
    let (seen, at) = (github_seen.clone(), root.clone());
    let github_at = serve_tls(
        &rt,
        fake_ca.server(&["github.com", "api.github.com"]),
        move |req| github(req, at.clone(), seen.clone()),
    );
    let other_seen: Seen = Arc::default();
    let seen = other_seen.clone();
    let other = serve_tls(&rt, fake_ca.server(&["localhost"]), move |req| {
        elsewhere(req, seen.clone())
    });

    let config = skein::ghbroker::proxy::Config {
        home: home.clone(),
        github_at: Some(github_at),
        extra_roots: vec![fake_ca.der()],
        upstream_proxy: None,
        limits: Default::default(),
    };
    let addr = rt.block_on(skein::ghbroker::start(config, None)).unwrap();

    // Box `alpha`: its key, and a placeholder for `o/r` placed as `refresh_tokens` places one.
    let alpha = skein::util::Name::new("alpha").unwrap();
    let key = skein::ghbroker::book::box_key(&home, &alpha).unwrap();
    let tokens = home.join("boxes/alpha/git-tokens");
    std::fs::create_dir_all(&tokens).unwrap();
    let file = tokens.join("o%2Fr");
    skein::ghbroker::book::place(&home, &alpha, &file, &skein::secret::Secret::new(REAL)).unwrap();
    let placeholder = std::fs::read_to_string(&file).unwrap();
    // The CA a box trusts, beside its state, as the launcher puts it there: the broker's own
    // certificate, and the made-up upstream CA so the walled curl can reach the other host.
    let ca_for_box = home.join("boxes/alpha/ghbroker-ca.pem");
    let broker_ca = std::fs::read_to_string(skein::ghbroker::ca::cert_path(
        &skein::ghbroker::book::dir(&home),
    ))
    .unwrap();
    std::fs::write(&ca_for_box, broker_ca).unwrap();
    Rig {
        _rt: rt,
        proxy: format!("http://alpha:{}@127.0.0.1:{}", key.expose(), addr.port()),
        tmp,
        home,
        ca_for_box,
        upstream_ca,
        placeholder,
        other,
        github_seen,
        other_seen,
    }
}

impl Rig {
    /// `argv` run in a wall that covers `private/`, with a box's environment: the broker as its
    /// proxy, its CA trusted, its token directory and the credential helper wired as the launcher
    /// wires them, and no token anywhere in it.
    fn walled(&self, cwd: &Path, argv: &[&str], extra: &[(&str, &str)]) -> std::process::Output {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let shim_dir = self.tmp.join("bin");
        std::fs::create_dir_all(&shim_dir).unwrap();
        // The helper installed executable, as the fleet installs it beside the launcher.
        let helper = shim_dir.join("git-credential-skein");
        common::write_executable(
            &helper,
            std::fs::read(repo.join("src/git-credential-skein.sh")).unwrap(),
        );
        // The `gh` shim as the launcher writes it: the three values, then the static body.
        let real_gh = String::from_utf8(
            Command::new("sh")
                .args(["-c", "command -v gh"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_string();
        let shim = format!(
            "#!/bin/sh\nskein_gh={real_gh}\nskein_gh_helper={}\nskein_gh_own=o/r\n{}",
            helper.display(),
            std::fs::read_to_string(repo.join("src/gh-shim.sh")).unwrap()
        );
        let shim_path = shim_dir.join("gh");
        common::write_executable(&shim_path, shim);
        let gitconfig = self.tmp.join("gitconfig");
        std::fs::write(
            &gitconfig,
            format!(
                "[credential]\n\tuseHttpPath = true\n\thelper = {}\n[user]\n\tname = t\n\temail = t@example.invalid\n",
                helper.display()
            ),
        )
        .unwrap();
        let private = self.home.join("private");
        let mut cmd = Command::new("bwrap");
        cmd.args(["--dev-bind", "/", "/", "--tmpfs"])
            .arg(&private)
            .arg("--chdir")
            .arg(cwd)
            .arg("--")
            .args(argv)
            .env_clear()
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    shim_dir.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("HOME", &self.tmp)
            .env("GIT_CONFIG_GLOBAL", &gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("SKEIN_GIT_TOKENS", self.home.join("boxes/alpha/git-tokens"))
            .env("HTTPS_PROXY", &self.proxy)
            .env("https_proxy", &self.proxy)
            .env("GIT_SSL_CAINFO", &self.ca_for_box)
            .env("SSL_CERT_FILE", &self.ca_for_box)
            .env("GH_CONFIG_DIR", self.tmp.join("gh"))
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_PROMPT_DISABLED", "1");
        for (k, v) in extra {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    }

    fn egress(&self) -> Vec<skein::ghbroker::log::Entry> {
        // A connection is logged when it closes; give the last one a moment to.
        for _ in 0..50 {
            let got = skein::ghbroker::egress(&self.home, "alpha", 100).unwrap();
            if !got.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(100));
                return skein::ghbroker::egress(&self.home, "alpha", 100).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Vec::new()
    }
}

fn ready() -> bool {
    for tool in ["git", "gh", "curl"] {
        if !common::have(tool) {
            common::skip(&format!("{tool} is not installed"));
            return false;
        }
    }
    if !common::bwrap_works() {
        common::skip("bwrap cannot make a namespace here");
        return false;
    }
    true
}

fn text(out: &std::process::Output) -> String {
    format!(
        "status {:?}\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Fails if the broker stops swapping (`proxy::swap` answering `Untouched` for a placeholder): the
/// fake GitHub is then sent the placeholder, answers 401, and the push and the API call both fail.
#[test]
fn a_walled_git_push_and_gh_api_succeed_holding_only_a_placeholder() {
    if !ready() {
        return;
    }
    let rig = rig("push");
    let work = rig.tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "main"]);
    git(
        &work,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "first",
        ],
    );
    git(
        &work,
        &["remote", "add", "origin", "https://github.com/o/r.git"],
    );

    // The wall holds: the real token is not where the process can read it, and what it holds is
    // the placeholder.
    let looked = rig.walled(
        &work,
        &[
            "sh",
            "-c",
            "cat \"$1\"/*; ls \"$2\" 2>&1",
            "-",
            &rig.home.join("boxes/alpha/git-tokens").to_string_lossy(),
            &rig.home.join("private/ghbroker").to_string_lossy(),
        ],
        &[],
    );
    let seen = String::from_utf8_lossy(&looked.stdout);
    assert!(
        seen.contains(&rig.placeholder),
        "the box does not hold its placeholder: {}",
        text(&looked)
    );
    assert!(
        !seen.contains(REAL),
        "the walled process read the real token"
    );

    let pushed = rig.walled(&work, &["git", "push", "-q", "origin", "main"], &[]);
    assert!(
        pushed.status.success(),
        "the push failed: {}",
        text(&pushed)
    );
    let landed = Command::new("git")
        .args([
            "--git-dir",
            &rig.tmp.join("github/o/r.git").to_string_lossy(),
            "log",
            "--format=%s",
            "main",
        ])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&landed.stdout).trim(),
        "first",
        "the commit did not reach GitHub"
    );

    let api = rig.walled(&work, &["gh", "api", "repos/o/r"], &[]);
    assert!(api.status.success(), "gh api failed: {}", text(&api));
    assert!(
        String::from_utf8_lossy(&api.stdout).contains("\"full_name\":\"o/r\""),
        "{}",
        text(&api)
    );

    let seen = rig.github_seen.lock().unwrap().join("\n");
    assert!(
        !seen.contains(&rig.placeholder),
        "a placeholder reached GitHub:\n{seen}"
    );
}

/// Fails if the broker opens a host that is not GitHub's (the `brokered` decision in
/// `proxy::front` answering yes for every connection): the other host is then presented the
/// broker's certificate, which curl does not trust for it (and which the CA's name constraint does
/// not allow), and the request never arrives. The other host listens on a loopback port, not 443,
/// so `hosts::brokered` alone is not what this exercises; its own unit test is.
#[test]
fn a_placeholder_sent_to_another_host_arrives_unchanged() {
    if !ready() {
        return;
    }
    let rig = rig("elsewhere");
    let url = format!("https://localhost:{}/", rig.other.port());
    let auth = format!("Authorization: token {}", rig.placeholder);
    let out = rig.walled(
        &rig.tmp,
        &[
            "curl",
            "-sS",
            "--fail",
            "--cacert",
            &rig.upstream_ca.to_string_lossy(),
            "-H",
            &auth,
            &url,
        ],
        &[],
    );
    assert!(
        out.status.success(),
        "curl through the broker failed: {}",
        text(&out)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("token {}", rig.placeholder),
        "the other host was not sent the placeholder as the box sent it"
    );
    assert_eq!(rig.other_seen.lock().unwrap().len(), 1);
}

/// Fails if the scope check is dropped (`Scope::allows` answering yes): the request for `o/other`
/// then goes to GitHub with `o/r`'s token, which the fake records, and the broker's 403 never comes.
#[test]
fn a_repository_outside_the_placeholders_scope_is_refused_and_never_sent() {
    if !ready() {
        return;
    }
    let rig = rig("scope");
    use base64::Engine as _;
    // gh, handed the placeholder by hand, as a crossing or a person may set GH_TOKEN.
    let api = rig.walled(
        &rig.tmp,
        &["gh", "api", "repos/o/other"],
        &[("GH_TOKEN", &rig.placeholder)],
    );
    assert!(!api.status.success(), "gh reached o/other: {}", text(&api));
    assert!(
        text(&api).contains("HTTP 403"),
        "not refused with 403: {}",
        text(&api)
    );
    // git, sending the placeholder for another repository through an extra header.
    let header = format!(
        "http.extraHeader=Authorization: Basic {}",
        base64::engine::general_purpose::STANDARD
            .encode(format!("x-access-token:{}", rig.placeholder))
    );
    let ls = rig.walled(
        &rig.tmp,
        &[
            "git",
            "-c",
            "credential.helper=",
            "-c",
            &header,
            "ls-remote",
            "https://github.com/o/other.git",
        ],
        &[],
    );
    assert!(!ls.status.success(), "git reached o/other: {}", text(&ls));
    assert!(
        text(&ls).contains("403"),
        "not refused with 403: {}",
        text(&ls)
    );
    let seen = rig.github_seen.lock().unwrap().join("\n");
    assert!(
        !seen.contains("o/other"),
        "a refused request reached GitHub:\n{seen}"
    );
    assert!(
        !seen.contains(REAL),
        "a token was sent for a repository outside its scope:\n{seen}"
    );
}

/// **`gh` about a repository this box has no token for says so, and never to log in** (SKEIN-2058),
/// behind the broker and without it. gh's own answer is to run `gh auth login` or set `GH_TOKEN`.
///
/// Fails if gh's advice reaches the agent (the shim running gh and passing on all it says), if the
/// repository, the owner or the tool to ask with is not named, if gh's exit status is not passed
/// on, if a box whose repo has no identity is sent to ask for write access, or if any of it is said
/// where the box has a token or gh needed none.
#[test]
fn gh_for_a_repo_with_no_token_says_so_and_never_to_log_in() {
    if !ready() {
        return;
    }
    let rig = rig("notoken");
    let err = |out: &std::process::Output| String::from_utf8_lossy(&out.stderr).into_owned();
    let direct = [("HTTPS_PROXY", ""), ("https_proxy", "")];
    for (route, env) in [("broker", &[][..]), ("direct", &direct[..])] {
        for (args, status) in [
            (&["gh", "api", "repos/stranger/x/actions/secrets"][..], 4),
            (&["gh", "pr", "list", "-R", "stranger/x"][..], 4),
        ] {
            let out = rig.walled(&rig.tmp, args, env);
            let said = err(&out);
            assert!(
                !said.contains("gh auth login") && !said.contains("populate"),
                "{route} {args:?}: told to log in: {}",
                text(&out)
            );
            assert!(
                said.starts_with(
                    "skein: this box has no GitHub token for stranger/x, so git and gh"
                ) && said.contains("do not log gh in")
                    && said.contains("with skein_request_write and reading_only true")
                    && said.contains("use skein_request_write as said above"),
                "{route} {args:?}: {}",
                text(&out)
            );
            assert_eq!(out.status.code(), Some(status), "{route} {args:?}");
        }
        // Its own repository, and a command that needs no token.
        let own = rig.walled(&rig.tmp, &["gh", "auth", "token"], env);
        assert!(own.status.success() && err(&own).is_empty(), "{route}");
        let about = [("GH_REPO", "stranger/x")];
        let env: Vec<_> = env.iter().chain(&about).copied().collect();
        let version = rig.walled(&rig.tmp, &["gh", "--version"], &env);
        assert!(
            version.status.success() && err(&version).is_empty(),
            "{route}: {}",
            text(&version)
        );
        assert!(String::from_utf8_lossy(&version.stdout).starts_with("gh version"));
    }
    let own = rig.walled(&rig.tmp, &["gh", "api", "repos/o/r"], &[]);
    assert!(
        own.status.success() && err(&own).is_empty(),
        "{}",
        text(&own)
    );

    std::fs::write(
        rig.home.join("boxes/alpha/git-tokens/identity"),
        "the owner set this box's own repository, o/r, to No identity.\n",
    )
    .unwrap();
    let out = rig.walled(&rig.tmp, &["gh", "api", "repos/stranger/x"], &[]);
    let said = err(&out);
    assert!(
        said.contains("to No identity.")
            && said.contains("skein_ask_person")
            && !said.contains("skein_request_write")
            && !said.contains("gh auth login"),
        "{}",
        text(&out)
    );
}

/// **`gh api --paginate` reaches every page of the repository in scope, and a repository by its
/// number is only ever that one.** GitHub's own link to page two is `/repositories/<id>/…`.
///
/// Fails if a numbered path is refused outright (page two never comes), or let through without
/// asking whose number it is (the fake is sent the token for number 8).
#[test]
fn a_numbered_repository_is_reached_only_when_it_is_the_one_in_scope() {
    if !ready() {
        return;
    }
    let rig = rig("numbered");
    let as_box = [("GH_TOKEN", rig.placeholder.as_str())];
    let pages = rig.walled(
        &rig.tmp,
        &[
            "gh",
            "api",
            "--paginate",
            "repos/o/r/labels",
            "-q",
            ".[].name",
        ],
        &as_box,
    );
    assert_eq!(
        String::from_utf8_lossy(&pages.stdout),
        "first\nsecond\n",
        "{}",
        text(&pages)
    );
    let other = rig.walled(&rig.tmp, &["gh", "api", "repositories/8/labels"], &as_box);
    assert!(
        !other.status.success() && text(&other).contains("HTTP 403"),
        "{}",
        text(&other)
    );
    let seen = rig.github_seen.lock().unwrap().join("\n");
    assert!(!seen.contains("/repositories/8"), "{seen}");
}

/// **A request inside a connection to one GitHub host is that host's**, whatever its `Host` says.
///
/// Fails if the box's `Host` is passed on: the fake then answers as the host it named.
#[test]
fn a_request_goes_to_the_host_its_connection_named() {
    if !ready() {
        return;
    }
    let rig = rig("host");
    let auth = format!("Authorization: token {}", rig.placeholder);
    rig.walled(
        &rig.tmp,
        &[
            "curl",
            "-sS",
            "--cacert",
            &rig.ca_for_box.to_string_lossy(),
            "-H",
            "Host: github.com",
            "-H",
            &auth,
            "https://api.github.com/repos/o/r",
        ],
        &[],
    );
    let seen = rig.github_seen.lock().unwrap().join("\n");
    assert_eq!(seen, format!("api.github.com /repos/o/r token {REAL}"));
}

/// Fails if a connection's end is not logged (`Conn`'s drop writing nothing): the log is then
/// empty. Each destination is checked by name, with bytes, so a log of the wrong host also fails.
#[test]
fn the_egress_log_has_each_destination_and_its_bytes() {
    if !ready() {
        return;
    }
    let rig = rig("log");
    // Whether each call succeeds is the other tests' question; this one asks only what the log
    // says about where they went.
    rig.walled(&rig.tmp, &["gh", "api", "repos/o/r"], &[]);
    let url = format!("https://localhost:{}/", rig.other.port());
    rig.walled(
        &rig.tmp,
        &[
            "curl",
            "-sS",
            "--cacert",
            &rig.upstream_ca.to_string_lossy(),
            &url,
        ],
        &[],
    );
    rig.walled(
        &rig.tmp,
        &["gh", "api", "repos/o/other"],
        &[("GH_TOKEN", &rig.placeholder)],
    );

    let log = rig.egress();
    let api_entries: Vec<_> = log.iter().filter(|e| e.host == "api.github.com").collect();
    assert!(
        api_entries
            .iter()
            .any(|e| e.brokered && e.port == 443 && e.sent > 0 && e.received > 0),
        "no brokered api.github.com entry with bytes: {log:?}"
    );
    assert!(
        api_entries.iter().any(|e| e.refused.contains("403")),
        "the refusal is not in the log: {log:?}"
    );
    assert!(
        log.iter()
            .any(|e| e.host == "localhost" && e.port == rig.other.port() && e.received > 0),
        "the other host is not in the log: {log:?}"
    );
    // Nothing but destinations: no placeholder, no token, no path.
    let raw = std::fs::read_to_string(rig.home.join("private/ghbroker/boxes/alpha/egress.jsonl"))
        .unwrap();
    for never in [rig.placeholder.as_str(), REAL, "repos/o"] {
        assert!(!raw.contains(never), "the log holds {never:?}: {raw}");
    }
}

/// Whether this node reads `HTTPS_PROXY` under `NODE_USE_ENV_PROXY=1`: 22.21 and later, and 24 on.
/// One that does not would go straight to the real api.github.com, so the test skips on it.
fn node_reads_env_proxy() -> bool {
    let Ok(out) = Command::new("node").arg("--version").output() else {
        return false;
    };
    let version = String::from_utf8_lossy(&out.stdout);
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    major >= 24 || (major == 22 && minor >= 21) || major == 23
}

/// What the walled node runs: its own `fetch`, then `https.get`, each to the fake GitHub's API with
/// the placeholder, printing the two statuses.
const NODE_BOTH: &str = r#"
const https = require("https");
const url = "https://api.github.com/repos/o/r";
const headers = { authorization: "token " + process.env.PLACEHOLDER, "user-agent": "skein-test" };
(async () => {
  let a;
  try { a = (await fetch(url, { headers })).status; } catch (e) { a = "fetch: " + (e.cause ? e.cause.message : e.message); }
  const b = await new Promise((done) => {
    https.get(url, { headers }, (r) => { r.resume(); done(r.statusCode); })
      .on("error", (e) => done("https: " + e.message));
  });
  console.log(a + " " + b);
})();
"#;

/// **node's own `fetch` and `https`, from a walled process holding only the placeholder, reach
/// GitHub through the broker with the key in `HTTPS_PROXY`'s user part, and are answered with the
/// token swapped in.** The question was whether node sends `user:key` from the proxy URL as
/// `Proxy-Authorization` at all; it does, so the one `HTTPS_PROXY` the launcher writes serves node
/// as it serves git, gh, curl and python. Fails if node is not sent through the broker or does not
/// present the key (the broker answers 407 and node reports the tunnel failing), if the broker's CA
/// is not what node trusts (`NODE_EXTRA_CA_CERTS`), or if the swap stops (the fake answers 401).
#[test]
fn node_fetch_and_https_go_through_the_broker_with_the_key_in_the_proxy_url() {
    if !ready() {
        return;
    }
    if !common::have("node") || !node_reads_env_proxy() {
        return common::skip(
            "node is missing or older than 22.21, so it does not read HTTPS_PROXY, and node \
             through the broker was NOT checked",
        );
    }
    let rig = rig("node");
    let script = rig.tmp.join("both.js");
    std::fs::write(&script, NODE_BOTH).unwrap();
    let ca = rig.ca_for_box.to_string_lossy().into_owned();
    let out = rig.walled(
        &rig.tmp,
        &["node", &script.to_string_lossy()],
        &[
            ("NODE_USE_ENV_PROXY", "1"),
            ("NODE_EXTRA_CA_CERTS", &ca),
            ("PLACEHOLDER", rig.placeholder.trim()),
        ],
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "200 200",
        "node's fetch and https did not both succeed through the broker: {}",
        text(&out)
    );
    let seen = rig.github_seen.lock().unwrap().join("\n");
    assert_eq!(
        seen.matches(&format!("token {REAL}")).count(),
        2,
        "the fake GitHub did not see both node requests with the token: {seen}"
    );
    assert!(!seen.contains(rig.placeholder.trim()), "{seen}");
}

/// A broker with `limits` in a home of its own, going through `upstream_proxy` and to `github_at`,
/// and the `Proxy-Authorization` of the boxes `alpha` and `beta`.
async fn small_broker(
    home: &Path,
    limits: skein::ghbroker::proxy::Limits,
    github_at: std::net::SocketAddr,
    upstream_proxy: Option<String>,
) -> (std::net::SocketAddr, [String; 2]) {
    use base64::Engine as _;
    let config = skein::ghbroker::proxy::Config {
        home: home.to_path_buf(),
        github_at: Some(github_at),
        extra_roots: Vec::new(),
        upstream_proxy,
        limits,
    };
    let at = skein::ghbroker::start(config, None).await.unwrap();
    let auth = ["alpha", "beta"].map(|name| {
        let box_name = skein::util::Name::new(name).unwrap();
        let key = skein::ghbroker::book::box_key(home, &box_name).unwrap();
        base64::engine::general_purpose::STANDARD.encode(format!("{name}:{}", key.expose()))
    });
    (at, auth)
}

/// A connection to the broker that asks for `host` as the box `auth` names, and the status it is
/// answered with.
async fn asked(
    at: std::net::SocketAddr,
    auth: &str,
    host: &str,
) -> (tokio::net::TcpStream, String) {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut s = tokio::net::TcpStream::connect(at).await.unwrap();
    let ask = format!(
        "CONNECT {host} HTTP/1.1\r\nHost: {host}\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
    );
    s.write_all(ask.as_bytes()).await.unwrap();
    let mut said = vec![0; 4096];
    let n = s.read(&mut said).await.unwrap();
    let said = String::from_utf8_lossy(&said[..n]).into_owned();
    (s, said.split(' ').nth(1).unwrap_or("nothing").to_string())
}

/// Whether the other end closes `s` within ten seconds.
async fn closed(s: &mut tokio::net::TcpStream) -> bool {
    use tokio::io::AsyncReadExt as _;
    let end = async {
        let mut rest = [0; 512];
        while matches!(s.read(&mut rest).await, Ok(n) if n > 0) {}
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), end)
        .await
        .is_ok()
}

/// A listener that takes connections and never says a word on them.
async fn silent() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap();
    let held = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((s, _)) = listener.accept().await {
            open.push(s);
        }
    });
    (at, held)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("skein-ghbroker-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// **A box has its number of connections and no more, another box has its own, and one that closes
/// makes room** (SKEIN-2166).
///
/// Fails without `Broker::room_for` in `proxy::front` (the third is answered 200), with one room for
/// every box (`beta` is refused), or with a place not given back when its connection ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_boxs_connections_are_capped_and_no_other_boxs() {
    let home = scratch("cap");
    let (there, held) = silent().await;
    let limits = skein::ghbroker::proxy::Limits {
        per_box: 2,
        ..Default::default()
    };
    let (at, [alpha, beta]) = small_broker(&home, limits, there, None).await;
    let host = there.to_string();
    let (one, first) = asked(at, &alpha, &host).await;
    let (_two, second) = asked(at, &alpha, &host).await;
    assert_eq!([first, second], ["200", "200"]);
    let (mut over, third) = asked(at, &alpha, &host).await;
    assert_eq!(
        third, "503",
        "a third connection of a box that may have two"
    );
    assert!(closed(&mut over).await, "the refused connection stays open");
    assert_eq!(asked(at, &beta, &host).await.1, "200", "another box's");
    drop(one);
    // Both ends of a tunnel have to close; the silent end does when its task ends.
    held.abort();
    let mut again = String::new();
    for _ in 0..100 {
        // A brokered host, which is answered before anything is reached.
        again = asked(at, &alpha, "github.com:443").await.1;
        if again == "200" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(again, "200", "a closed connection gave no place back");
    let _ = std::fs::remove_dir_all(&home);
}

/// **Connections that do not say whose they are take no other's place, and are closed in time; one
/// that has said it stays** (SKEIN-2166).
///
/// Fails without `Broker::unnamed` closing the oldest past the number (`oldest` stays open), without
/// the wait on the rest (`newest` does), or with the wait on a connection that is in use.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_does_not_say_whose_it_is_does_not_stay() {
    let home = scratch("unnamed");
    let (there, _held) = silent().await;
    let limits = |wait| skein::ghbroker::proxy::Limits {
        unnamed: 2,
        wait: std::time::Duration::from_secs(wait),
        ..Default::default()
    };
    // A wait this test does not reach, so what closes the oldest is the number.
    let (at, _) = small_broker(&home, limits(600), there, None).await;
    let mut oldest = tokio::net::TcpStream::connect(at).await.unwrap();
    let mut rest = Vec::new();
    for _ in 0..2 {
        rest.push(tokio::net::TcpStream::connect(at).await.unwrap());
    }
    assert!(closed(&mut oldest).await, "the oldest stays open");

    let (at, [alpha, _]) = small_broker(&home, limits(1), there, None).await;
    let (mut used, said) = asked(at, &alpha, &there.to_string()).await;
    assert_eq!(said, "200");
    let mut newest = tokio::net::TcpStream::connect(at).await.unwrap();
    assert!(closed(&mut newest).await, "it stays open past the wait");
    let mut byte = [0];
    let still = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        tokio::io::AsyncReadExt::read(&mut used, &mut byte),
    );
    assert!(still.await.is_err(), "a connection in use was closed");
    let _ = std::fs::remove_dir_all(&home);
}

/// **A host that takes the connection and then says nothing is given up in time**: GitHub at its TLS
/// handshake, and the upstream proxy at its `CONNECT` (SKEIN-2166).
///
/// Fails with either `in_time` in `src/ghbroker/proxy.rs` taken out: that ask is never answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_never_finishes_connecting_is_given_up() {
    if !common::have("curl") {
        common::skip("curl is not installed");
        return;
    }
    let home = scratch("silent");
    let (there, _held) = silent().await;
    let limits = skein::ghbroker::proxy::Limits {
        wait: std::time::Duration::from_secs(1),
        ..Default::default()
    };
    let (at, [alpha, _]) = small_broker(&home, limits, there, Some(there.to_string())).await;
    let limit = std::time::Duration::from_secs(20);
    let through = tokio::time::timeout(limit, asked(at, &alpha, "example.test:443")).await;
    assert_eq!(through.expect("the upstream proxy is waited for").1, "502");

    let ca = home.join("ca.pem");
    std::fs::copy(
        skein::ghbroker::ca::cert_path(&skein::ghbroker::book::dir(&home)),
        &ca,
    )
    .unwrap();
    let answered = tokio::process::Command::new("curl")
        .args([
            "-q",
            "-sS",
            "-m",
            "20",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code}",
        ])
        .arg("--cacert")
        .arg(&ca)
        .args(["-x", &format!("http://{at}")])
        .args([
            "--proxy-header",
            &format!("Proxy-Authorization: Basic {alpha}"),
        ])
        .arg("https://github.com/")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .await
        .unwrap();
    let said = String::from_utf8_lossy(&answered.stdout);
    assert_eq!(
        said,
        "502",
        "GitHub's handshake is waited for: {}",
        text(&answered)
    );
    let _ = std::fs::remove_dir_all(&home);
}
