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

use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

/// The made-up token the fake GitHub accepts for `o/r`.
const REAL: &str = "made-up-token-for-o-r-0000";

/// A made-up CA standing in for GitHub's real one, and a certificate for the names given.
struct FakeCa {
    key: rcgen::KeyPair,
    cert: rcgen::Certificate,
}

impl FakeCa {
    fn new() -> FakeCa {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "made-up upstream CA");
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
        let cert = params.self_signed(&key).unwrap();
        FakeCa { key, cert }
    }

    fn der(&self) -> CertificateDer<'static> {
        CertificateDer::from(self.cert.der().to_vec())
    }

    fn server(&self, names: &[&str]) -> Arc<rustls::ServerConfig> {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params =
            rcgen::CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
                .unwrap();
        params.subject_alt_names.push(rcgen::SanType::IpAddress(
            std::net::IpAddr::from([127, 0, 0, 1]),
        ));
        let leaf = params.signed_by(&key, &self.cert, &self.key).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(leaf.der().to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
            )
            .unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(config)
    }
}

/// What a fake server saw: one `host path authorization` line per request.
type Seen = Arc<Mutex<Vec<String>>>;

type Body = http_body_util::combinators::BoxBody<Bytes, hyper::Error>;

fn reply(status: u16, body: impl Into<Bytes>) -> Response<Body> {
    let mut r = Response::new(Full::new(body.into()).map_err(|n| match n {}).boxed());
    *r.status_mut() = StatusCode::from_u16(status).unwrap();
    r
}

/// Serve `config` on a loopback port, answering each request with `answer`.
fn serve_tls<F, Fut>(rt: &tokio::runtime::Runtime, config: Arc<rustls::ServerConfig>, answer: F) -> std::net::SocketAddr
where
    F: Fn(Request<Incoming>) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = Response<Body>> + Send + 'static,
{
    let listener = rt
        .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
        .unwrap();
    let addr = listener.local_addr().unwrap();
    rt.spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { continue };
            let config = config.clone();
            let answer = answer.clone();
            tokio::spawn(async move {
                let Ok(tls) = tokio_rustls::TlsAcceptor::from(config).accept(tcp).await else {
                    return;
                };
                let service = hyper::service::service_fn(move |req| {
                    let answer = answer.clone();
                    async move { Ok::<_, std::convert::Infallible>(answer(req).await) }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });
    addr
}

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
            ("/repos/o/r", true) => reply(200, r#"{"full_name":"o/r","private":true}"#),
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
        .or_else(|| out.stdout.windows(2).position(|w| w == b"\n\n").map(|i| (i, 2)))
        .unwrap();
    let head = String::from_utf8_lossy(&out.stdout[..split.0]).to_string();
    let mut r = reply(200, out.stdout[split.0 + split.1..].to_vec());
    for line in head.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        if k.eq_ignore_ascii_case("status") {
            let code = v.split_whitespace().next().unwrap_or("200").parse().unwrap_or(200);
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
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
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
    git(&root.join("o"), &["init", "--bare", "-q", "-b", "main", "r.git"]);
    git(&root.join("o/r.git"), &["config", "http.receivepack", "true"]);

    let fake_ca = FakeCa::new();
    let upstream_ca = tmp.join("upstream-ca.pem");
    std::fs::write(&upstream_ca, skein::ghbroker::ca::pem("CERTIFICATE", &fake_ca.der())).unwrap();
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
    };
    let addr = rt.block_on(skein::ghbroker::start(config)).unwrap();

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
        use std::os::unix::fs::PermissionsExt as _;
        let helper = shim_dir.join("git-credential-skein");
        std::fs::write(&helper, std::fs::read(repo.join("src/git-credential-skein.sh")).unwrap()).unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The `gh` shim as the launcher writes it: the three values, then the static body.
        let real_gh = String::from_utf8(Command::new("sh").args(["-c", "command -v gh"]).output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_string();
        let shim = format!(
            "#!/bin/sh\nskein_gh={real_gh}\nskein_gh_helper={}\nskein_gh_own=o/r\n{}",
            helper.display(),
            std::fs::read_to_string(repo.join("src/gh-shim.sh")).unwrap()
        );
        let shim_path = shim_dir.join("gh");
        std::fs::write(&shim_path, shim).unwrap();
        std::fs::set_permissions(&shim_path, std::fs::Permissions::from_mode(0o755)).unwrap();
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
                format!("{}:{}", shim_dir.display(), std::env::var("PATH").unwrap_or_default()),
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
    git(&work, &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "--allow-empty", "-m", "first"]);
    git(&work, &["remote", "add", "origin", "https://github.com/o/r.git"]);

    // The wall holds: the real token is not where the process can read it, and what it holds is
    // the placeholder.
    let looked = rig.walled(&work, &["sh", "-c", "cat \"$1\"/*; ls \"$2\" 2>&1", "-", &rig.home.join("boxes/alpha/git-tokens").to_string_lossy(), &rig.home.join("private/ghbroker").to_string_lossy()], &[]);
    let seen = String::from_utf8_lossy(&looked.stdout);
    assert!(seen.contains(&rig.placeholder), "the box does not hold its placeholder: {}", text(&looked));
    assert!(!seen.contains(REAL), "the walled process read the real token");

    let pushed = rig.walled(&work, &["git", "push", "-q", "origin", "main"], &[]);
    assert!(pushed.status.success(), "the push failed: {}", text(&pushed));
    let landed = Command::new("git")
        .args(["--git-dir", &rig.tmp.join("github/o/r.git").to_string_lossy(), "log", "--format=%s", "main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&landed.stdout).trim(), "first", "the commit did not reach GitHub");

    let api = rig.walled(&work, &["gh", "api", "repos/o/r"], &[]);
    assert!(api.status.success(), "gh api failed: {}", text(&api));
    assert!(String::from_utf8_lossy(&api.stdout).contains("\"full_name\":\"o/r\""), "{}", text(&api));

    let seen = rig.github_seen.lock().unwrap().join("\n");
    assert!(!seen.contains(&rig.placeholder), "a placeholder reached GitHub:\n{seen}");
}

/// Fails if the broker opens a host that is not GitHub's (`hosts::brokered` answering yes for
/// every host): the other host is then presented the broker's certificate, which its name
/// constraint does not allow, and curl refuses; or, past that, the placeholder would arrive swapped.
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
        &["curl", "-sS", "--fail", "--cacert", &rig.upstream_ca.to_string_lossy(), "-H", &auth, &url],
        &[],
    );
    assert!(out.status.success(), "curl through the broker failed: {}", text(&out));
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
    let api = rig.walled(&rig.tmp, &["gh", "api", "repos/o/other"], &[("GH_TOKEN", &rig.placeholder)]);
    assert!(!api.status.success(), "gh reached o/other: {}", text(&api));
    assert!(text(&api).contains("HTTP 403"), "not refused with 403: {}", text(&api));
    // git, sending the placeholder for another repository through an extra header.
    let header = format!(
        "http.extraHeader=Authorization: Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{}", rig.placeholder))
    );
    let ls = rig.walled(&rig.tmp, &["git", "-c", "credential.helper=", "-c", &header, "ls-remote", "https://github.com/o/other.git"], &[]);
    assert!(!ls.status.success(), "git reached o/other: {}", text(&ls));
    assert!(text(&ls).contains("403"), "not refused with 403: {}", text(&ls));
    let seen = rig.github_seen.lock().unwrap().join("\n");
    assert!(!seen.contains("o/other"), "a refused request reached GitHub:\n{seen}");
    assert!(!seen.contains(REAL), "a token was sent for a repository outside its scope:\n{seen}");
}

/// Fails if a connection's end is not logged (`Conn`'s drop writing nothing): the log is then
/// empty. Each destination is checked by name, with bytes, so a log of the wrong host also fails.
#[test]
fn the_egress_log_has_each_destination_and_its_bytes() {
    if !ready() {
        return;
    }
    let rig = rig("log");
    let api = rig.walled(&rig.tmp, &["gh", "api", "repos/o/r"], &[]);
    assert!(api.status.success(), "{}", text(&api));
    let url = format!("https://localhost:{}/", rig.other.port());
    let out = rig.walled(&rig.tmp, &["curl", "-sS", "--cacert", &rig.upstream_ca.to_string_lossy(), &url], &[]);
    assert!(out.status.success(), "{}", text(&out));
    let refused = rig.walled(&rig.tmp, &["gh", "api", "repos/o/other"], &[("GH_TOKEN", &rig.placeholder)]);
    assert!(!refused.status.success());

    let log = rig.egress();
    let api_entries: Vec<_> = log.iter().filter(|e| e.host == "api.github.com").collect();
    assert!(
        api_entries.iter().any(|e| e.brokered && e.port == 443 && e.sent > 0 && e.received > 0 && e.refused.is_empty()),
        "no brokered api.github.com entry with bytes: {log:?}"
    );
    assert!(
        api_entries.iter().any(|e| e.refused.contains("403")),
        "the refusal is not in the log: {log:?}"
    );
    assert!(
        log.iter().any(|e| e.host == "localhost" && e.port == rig.other.port() && !e.brokered && e.received > 0),
        "the other host is not in the log: {log:?}"
    );
    // Nothing but destinations: no placeholder, no token, no path.
    let raw = std::fs::read_to_string(rig.home.join("private/ghbroker/boxes/alpha/egress.jsonl")).unwrap();
    for never in [rig.placeholder.as_str(), REAL, "repos/o"] {
        assert!(!raw.contains(never), "the log holds {never:?}: {raw}");
    }
}
