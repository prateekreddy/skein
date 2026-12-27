//! The broker itself: an HTTP CONNECT proxy that opens GitHub's hosts and tunnels everything else.
//!
//! A box reaches it through `HTTPS_PROXY=http://<box>:<key>@127.0.0.1:<port>`, which git (libcurl),
//! gh (Go), curl, python and node all honour. Each connection is one of three things:
//!
//! * **Refused** (407) when its `Proxy-Authorization` does not name a box by that box's key, so a
//!   connection is always attributed to the box it came from, and the log can say whose it was.
//! * **A tunnel**, for every host but GitHub's: bytes copied both ways, nothing decrypted, nothing
//!   read. A placeholder sent there arrives as the box sent it, and is worthless there. When the
//!   server that runs the broker has an `HTTPS_PROXY` of its own (the sandbox's proxy, under sbx),
//!   the tunnel goes through it, so a box's other traffic leaves the way it did before the broker.
//! * **Brokered**, for [`super::hosts::BROKERED`] on port 443: TLS is terminated with a certificate
//!   the fleet's CA signs, each HTTP/1.1 request inside is read with hyper, a placeholder in its
//!   `Authorization` is swapped for the token it stands for when the request is within that token's
//!   scope ([`super::book::Scope::allows`]): its path names a repository in it, by name or by
//!   GitHub's number for it, or is an endpoint listed as naming none. The request goes on to GitHub over a TLS connection
//!   the broker verifies against the system's roots. A request with no placeholder goes on
//!   unchanged, but for its `Host`, which is always the connection's. A placeholder this box does
//!   not hold is refused (401), and a repository outside its scope, or a path that says neither, is
//!   refused (403); none is sent on.
//!
//! Every connection, of any kind, ends as one line of the box's egress log ([`super::log`]).

use super::book;
use super::hosts::About;
use super::log::Entry;
use base64::Engine as _;
use bytes::Bytes;
use http_body_util::{combinators::BoxBody, BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, ServerName};
use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

type Body = BoxBody<Bytes, hyper::Error>;

/// What a broker is started with.
#[derive(Clone, Debug)]
pub struct Config {
    /// The skein home: the book and the log are under its `private/ghbroker/`.
    pub home: PathBuf,
    /// Where brokered hosts are reached instead of resolving their names: a test's fake GitHub.
    /// `None` in a fleet.
    pub github_at: Option<SocketAddr>,
    /// Roots trusted for GitHub beside the system's: a test's fake GitHub CA. Empty in a fleet.
    pub extra_roots: Vec<CertificateDer<'static>>,
    /// `host:port` of the proxy tunnels go through, from the server's own `HTTPS_PROXY`.
    pub upstream_proxy: Option<String>,
    pub limits: Limits,
}

/// What one box can take of the broker, which every box shares.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// How many connections a box holds at once; one more is refused (503).
    pub per_box: usize,
    /// How many connections are open that have not said which box they are from and where to; one
    /// more closes the oldest of them. A client says both with its first bytes, so none is in use.
    pub unnamed: usize,
    /// How long a connection has to say that, and how long reaching a host may take,
    /// from the first packet to the end of its TLS handshake or of the upstream proxy's `CONNECT`.
    pub wait: Duration,
}

/// The broker runs in the cockpit's server, which may be allowed no more than 1,024 open files, and
/// a connection takes two or, for a moment, three. So a box at its cap leaves room for the rest, and
/// the cap is still well over what a package manager opens at once.
impl Default for Limits {
    fn default() -> Limits {
        Limits {
            per_box: 200,
            unnamed: 100,
            wait: Duration::from_secs(30),
        }
    }
}

impl Config {
    /// A fleet's configuration: the home given, and the upstream proxy this process was started
    /// with, if any.
    pub fn for_fleet(home: PathBuf) -> Config {
        let upstream_proxy = ["HTTPS_PROXY", "https_proxy"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .and_then(|v| proxy_authority(&v));
        Config {
            home,
            github_at: None,
            extra_roots: Vec::new(),
            upstream_proxy,
            limits: Limits::default(),
        }
    }
}

/// `host:port` from a proxy URL such as `http://proxy.example:3128` or `http://user:pw@proxy.example:3128/`. A
/// proxy with credentials of its own is not one the broker can chain through, so it is `None`.
pub fn proxy_authority(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://").unwrap_or(url);
    let authority = rest.split('/').next()?;
    if authority.contains('@') || authority.is_empty() {
        return None;
    }
    match authority.rsplit_once(':') {
        Some((_, port)) if port.parse::<u16>().is_ok() => Some(authority.to_string()),
        _ => Some(format!("{authority}:80")),
    }
}

/// A host's certificate as it is served, and when it was made.
type MadeConfig = (Arc<rustls::ServerConfig>, chrono::DateTime<chrono::Utc>);

/// A running broker's shared state.
pub struct Broker {
    config: Config,
    ca: super::ca::Ca,
    upstream_tls: Arc<rustls::ClientConfig>,
    /// The certificate each host is served with, and when it was made ([`CERT_KEPT`]).
    certs: Mutex<HashMap<String, MadeConfig>>,
    /// Whether the repository GitHub numbers so is within a scope, as GitHub last said, and when.
    numbered: Mutex<HashMap<(book::Scope, u64), (bool, Instant)>>,
    /// The connections each box may still open ([`Limits::per_box`]).
    room: Mutex<HashMap<crate::util::Name, Arc<Semaphore>>>,
    /// The open connections that have not said whose they are and where to, oldest first ([`Limits::unnamed`]),
    /// each with what tells it to close.
    unnamed: Mutex<Unnamed>,
}

#[derive(Default)]
struct Unnamed {
    next: u64,
    open: BTreeMap<u64, Arc<Notify>>,
}

/// How long a host's certificate is served before another is made: well inside the thirty days one
/// is good for ([`super::ca::Ca::server_config`]). By the wall clock, which is what a client judges
/// the certificate by.
const CERT_KEPT: chrono::Duration = chrono::Duration::days(1);

/// How long GitHub's answer about a numbered repository stands: long for one in scope, whose number
/// never changes; short for one that is not, which a new grant or a rename can change.
const NUMBERED_IN: Duration = Duration::from_secs(600);
const NUMBERED_OUT: Duration = Duration::from_secs(60);
/// How long GitHub is given to say, and the largest answer read.
const ASK_WAIT: Duration = Duration::from_secs(20);
const ASK_CAP: usize = 1 << 20;

/// The system's CA bundle, at the first of the usual places that has one.
const SYSTEM_BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/cert.pem",
];

impl Broker {
    /// A broker for `config`, with the fleet's CA loaded from (or made in) `private/ghbroker/`.
    pub fn new(config: Config) -> Result<Broker, String> {
        use rustls::pki_types::pem::PemObject as _;
        let ca = super::ca::Ca::in_dir(&book::dir(&config.home))?;
        let mut roots = rustls::RootCertStore::empty();
        if let Some(bundle) = SYSTEM_BUNDLES
            .iter()
            .find(|p| std::path::Path::new(p).is_file())
        {
            let certs = CertificateDer::pem_file_iter(bundle)
                .map_err(|e| format!("{bundle}: {e}"))?
                .flatten();
            roots.add_parsable_certificates(certs);
        }
        for root in &config.extra_roots {
            roots
                .add(root.clone())
                .map_err(|e| format!("a root for GitHub: {e}"))?;
        }
        let mut upstream = rustls::ClientConfig::builder_with_provider(super::provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| format!("the broker's TLS to GitHub: {e}"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        upstream.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Broker {
            config,
            ca,
            upstream_tls: Arc::new(upstream),
            certs: Mutex::new(HashMap::new()),
            numbered: Mutex::new(HashMap::new()),
            room: Mutex::new(HashMap::new()),
            unnamed: Mutex::new(Unnamed::default()),
        })
    }

    /// Room for one more connection of `box_name`'s, held until it is dropped, or `None`.
    fn room_for(&self, box_name: &crate::util::Name) -> Option<OwnedSemaphorePermit> {
        self.room
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(box_name.clone())
            .or_insert_with(|| Arc::new(Semaphore::new(self.config.limits.per_box)))
            .clone()
            .try_acquire_owned()
            .ok()
    }

    /// Take in a connection that has not said whose it is, closing the oldest such when there are
    /// too many: its number, and what tells it to close.
    fn unnamed(&self) -> (u64, Arc<Notify>) {
        let mut unnamed = self.unnamed.lock().unwrap_or_else(|e| e.into_inner());
        if unnamed.open.len() >= self.config.limits.unnamed {
            if let Some((_, oldest)) = unnamed.open.pop_first() {
                oldest.notify_one();
            }
        }
        let (n, close) = (unnamed.next, Arc::new(Notify::new()));
        unnamed.next += 1;
        unnamed.open.insert(n, close.clone());
        (n, close)
    }

    /// Connection `n` has said whose it is, or has ended. Whether it was still unnamed.
    fn named(&self, n: u64) -> bool {
        let mut unnamed = self.unnamed.lock().unwrap_or_else(|e| e.into_inner());
        unnamed.open.remove(&n).is_some()
    }

    /// The certificate boxes must trust, PEM.
    pub fn ca_pem(&self) -> &str {
        self.ca.cert_pem()
    }

    /// What `host` is served with at `now`: the certificate made for it within [`CERT_KEPT`], or a
    /// new one. A connection already open holds the one it was made with, and is not touched.
    fn server_config(
        &self,
        host: &str,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Arc<rustls::ServerConfig>, String> {
        let mut certs = self.certs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((config, made)) = certs.get(host) {
            // One from later than now is from before the clock was put back, and may not be good yet.
            if *made <= now && now - *made < CERT_KEPT {
                return Ok(config.clone());
            }
        }
        let config = self.ca.server_config(host, now)?;
        certs.insert(host.to_string(), (config.clone(), now));
        Ok(config)
    }
}

/// Accept connections on `listener` for ever, each served on a task of its own.
pub async fn serve(listener: TcpListener, broker: Arc<Broker>) {
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(s) => s,
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let broker = broker.clone();
        // Here and not in the task: the tasks of two that came together start in any order.
        let (n, close) = broker.unnamed();
        tokio::spawn(async move {
            let _ = stream.set_nodelay(true);
            let conn = Arc::new(Conn::new(broker.config.home.clone(), n));
            let its_broker = broker.clone();
            let io = TokioIo::new(Counting {
                inner: stream,
                conn: conn.clone(),
            });
            let service = hyper::service::service_fn(move |req| {
                let broker = broker.clone();
                let conn = conn.clone();
                async move { Ok::<_, std::convert::Infallible>(front(req, broker, conn).await) }
            });
            let served = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .with_upgrades();
            // Until it is told to close, or has not said whose it is in time.
            let unnamed = async {
                let told = tokio::time::timeout(its_broker.config.limits.wait, close.notified());
                if told.await.is_err() && !its_broker.named(n) {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                _ = served => {}
                _ = unnamed => {}
            }
            its_broker.named(n);
        });
    }
}

/// One connection from a box: what it is, once the CONNECT says, and how much has crossed it. The
/// log line is written when the last holder lets go, which is when the connection has ended
/// whichever way it went.
struct Conn {
    home: PathBuf,
    /// Its number among the connections that had not said whose they were ([`Broker::unnamed`]).
    n: u64,
    /// Its place in its box's room ([`Broker::room_for`]), once it has said whose it is.
    room: OnceLock<OwnedSemaphorePermit>,
    sent: AtomicU64,
    received: AtomicU64,
    target: Mutex<Option<Target>>,
}

struct Target {
    box_name: crate::util::Name,
    host: String,
    port: u16,
    brokered: bool,
    refused: Vec<String>,
}

impl Conn {
    fn new(home: PathBuf, n: u64) -> Conn {
        Conn {
            home,
            n,
            room: OnceLock::new(),
            sent: AtomicU64::new(0),
            received: AtomicU64::new(0),
            target: Mutex::new(None),
        }
    }

    fn refuse(&self, why: String) {
        if let Some(t) = self
            .target
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            if !t.refused.contains(&why) {
                t.refused.push(why);
            }
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let Some(t) = self
            .target
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        else {
            return;
        };
        let entry = Entry {
            at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            host: t.host,
            port: t.port,
            sent: self.sent.load(Ordering::Relaxed),
            received: self.received.load(Ordering::Relaxed),
            brokered: t.brokered,
            refused: t.refused.join("; "),
        };
        if let Err(e) = super::log::record(&self.home, &t.box_name, &entry) {
            eprintln!("skein: the GitHub broker could not log a connection: {e}");
        }
    }
}

/// The box's side of a connection, counting what crosses it.
struct Counting {
    inner: TcpStream,
    conn: Arc<Conn>,
}

impl AsyncRead for Counting {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(cx, buf);
        let read = (buf.filled().len() - before) as u64;
        self.conn.sent.fetch_add(read, Ordering::Relaxed);
        polled
    }
}

impl AsyncWrite for Counting {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let polled = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = &polled {
            self.conn.received.fetch_add(*n as u64, Ordering::Relaxed);
        }
        polled
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn plain(status: StatusCode, text: &str) -> Response<Body> {
    let mut r = Response::new(
        Full::new(Bytes::from(format!("{text}\n")))
            .map_err(|never| match never {})
            .boxed(),
    );
    *r.status_mut() = status;
    r
}

fn empty(status: StatusCode) -> Response<Body> {
    plain(status, "")
}

/// The box a `Proxy-Authorization` names, when it names one by its key.
fn box_of(
    home: &std::path::Path,
    header: Option<&hyper::header::HeaderValue>,
) -> Option<crate::util::Name> {
    let value = header?.to_str().ok()?;
    let (scheme, b64) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .ok()?;
    let decoded = String::from_utf8(decoded).ok()?;
    let (user, key) = decoded.split_once(':')?;
    let name = crate::util::Name::new(user)?;
    book::key_matches(home, &name, key).then_some(name)
}

/// The front door: a CONNECT from a box, or a refusal.
async fn front(req: Request<Incoming>, broker: Arc<Broker>, conn: Arc<Conn>) -> Response<Body> {
    let Some(box_name) = box_of(
        &broker.config.home,
        req.headers().get(hyper::header::PROXY_AUTHORIZATION),
    ) else {
        let mut r = plain(
            StatusCode::PROXY_AUTHENTICATION_REQUIRED,
            "skein's GitHub broker serves boxes only, each by the key its HTTPS_PROXY carries",
        );
        r.headers_mut().insert(
            hyper::header::PROXY_AUTHENTICATE,
            hyper::header::HeaderValue::from_static("Basic realm=\"skein\""),
        );
        return r;
    };
    if req.method() != Method::CONNECT {
        return plain(
            StatusCode::METHOD_NOT_ALLOWED,
            "skein's GitHub broker carries HTTPS (CONNECT) only",
        );
    }
    let Some(authority) = req.uri().authority().cloned() else {
        return plain(StatusCode::BAD_REQUEST, "a CONNECT names host:port");
    };
    let host = authority.host().trim_end_matches('.').to_ascii_lowercase();
    let port = authority.port_u16().unwrap_or(443);
    let brokered = port == 443 && super::hosts::brokered(&host);
    {
        let mut target = conn.target.lock().unwrap_or_else(|e| e.into_inner());
        if target.is_some() {
            return plain(StatusCode::BAD_REQUEST, "one CONNECT per connection");
        }
        *target = Some(Target {
            box_name: box_name.clone(),
            host: host.clone(),
            port,
            brokered,
            refused: Vec::new(),
        });
    }
    broker.named(conn.n);
    match broker.room_for(&box_name) {
        Some(room) => drop(conn.room.set(room)),
        None => {
            let why = format!(
                "this box has {} connections open through skein's GitHub broker, the most one box \
                 may have; close some and try again",
                broker.config.limits.per_box
            );
            conn.refuse(why.clone());
            // Answered and closed, so it holds nothing.
            let mut r = plain(StatusCode::SERVICE_UNAVAILABLE, &why);
            r.headers_mut().insert(
                hyper::header::CONNECTION,
                hyper::header::HeaderValue::from_static("close"),
            );
            return r;
        }
    }
    // The upstream first, so a host that cannot be reached is the box's 502 rather than a tunnel
    // that opens and closes at once.
    if brokered {
        let config = match broker.server_config(&host, chrono::Utc::now()) {
            Ok(c) => c,
            Err(e) => {
                conn.refuse(e.clone());
                return plain(StatusCode::BAD_GATEWAY, &e);
            }
        };
        let upgrade = hyper::upgrade::on(req);
        tokio::spawn(async move {
            if let Ok(upgraded) = upgrade.await {
                broker_tunnel(TokioIo::new(upgraded), config, host, box_name, broker, conn).await;
            }
        });
        return empty(StatusCode::OK);
    }
    let opening = open_tunnel(&broker.config, &host, port);
    let upstream = match in_time(broker.config.limits.wait, opening).await {
        Ok(u) => u,
        Err(e) => {
            conn.refuse(format!("could not reach it: {e}"));
            return plain(StatusCode::BAD_GATEWAY, &format!("{host}:{port}: {e}"));
        }
    };
    let upgrade = hyper::upgrade::on(req);
    tokio::spawn(async move {
        if let Ok(upgraded) = upgrade.await {
            let mut client = TokioIo::new(upgraded);
            let _ = match upstream {
                Upstream::Direct(mut s) => tokio::io::copy_bidirectional(&mut client, &mut s).await,
                Upstream::Chained(u) => {
                    let mut s = TokioIo::new(u);
                    tokio::io::copy_bidirectional(&mut client, &mut s).await
                }
            };
        }
        drop(conn);
    });
    empty(StatusCode::OK)
}

/// What `reaching` a host comes to, or that it took longer than `wait`.
async fn in_time<T>(
    wait: Duration,
    reaching: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(wait, reaching)
        .await
        .unwrap_or_else(|_| Err(format!("no connection within {} s", wait.as_secs())))
}

enum Upstream {
    Direct(TcpStream),
    Chained(hyper::upgrade::Upgraded),
}

/// A connection to `host:port` for a tunnel: through the upstream proxy when there is one, else
/// direct.
async fn open_tunnel(config: &Config, host: &str, port: u16) -> Result<Upstream, String> {
    let Some(proxy) = &config.upstream_proxy else {
        return TcpStream::connect((host, port))
            .await
            .map(Upstream::Direct)
            .map_err(|e| e.to_string());
    };
    let stream = TcpStream::connect(proxy.as_str())
        .await
        .map_err(|e| format!("the upstream proxy {proxy}: {e}"))?;
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| format!("the upstream proxy {proxy}: {e}"))?;
    tokio::spawn(conn.with_upgrades());
    let authority = format!("{host}:{port}");
    let req = Request::builder()
        .method(Method::CONNECT)
        .uri(authority.as_str())
        .header(hyper::header::HOST, authority.as_str())
        .body(Full::new(Bytes::new()))
        .map_err(|e| e.to_string())?;
    let res = send
        .send_request(req)
        .await
        .map_err(|e| format!("the upstream proxy {proxy}: {e}"))?;
    if res.status() != StatusCode::OK {
        return Err(format!(
            "the upstream proxy {proxy} answered {}",
            res.status()
        ));
    }
    hyper::upgrade::on(res)
        .await
        .map(Upstream::Chained)
        .map_err(|e| format!("the upstream proxy {proxy}: {e}"))
}

/// One brokered connection: TLS in, requests read and passed on one at a time.
async fn broker_tunnel(
    client: TokioIo<hyper::upgrade::Upgraded>,
    config: Arc<rustls::ServerConfig>,
    host: String,
    box_name: crate::util::Name,
    broker: Arc<Broker>,
    conn: Arc<Conn>,
) {
    let Ok(tls) = tokio_rustls::TlsAcceptor::from(config).accept(client).await else {
        conn.refuse("the box did not trust skein's CA".into());
        return;
    };
    let state = Arc::new(Inside {
        host,
        box_name,
        broker,
        conn,
        upstream: tokio::sync::Mutex::new(None),
    });
    let service = hyper::service::service_fn(move |req| {
        let state = state.clone();
        async move { Ok::<_, std::convert::Infallible>(state.pass(req).await) }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(tls), service)
        .await;
}

/// A brokered connection's state: whose it is, and the one connection to GitHub its requests share.
struct Inside {
    host: String,
    box_name: crate::util::Name,
    broker: Arc<Broker>,
    conn: Arc<Conn>,
    upstream: tokio::sync::Mutex<Option<hyper::client::conn::http1::SendRequest<Incoming>>>,
}

/// What a request's `Authorization` comes to.
#[derive(Debug, PartialEq)]
pub enum Swap {
    /// No placeholder in it: the request goes on as it is.
    Untouched,
    /// The header to send instead.
    With(String),
    /// The header to send instead, if GitHub's repository number `id` is within `scope`.
    IfRepository {
        header: String,
        scope: book::Scope,
        id: u64,
    },
    /// Refused, with the status and the sentence the box is answered.
    Refused(u16, String),
}

/// What `header`, from `box_name`'s request to `host` for `path`, comes to. Public so its rules are
/// tested beside the proxy that applies them.
pub fn swap(
    home: &std::path::Path,
    box_name: &crate::util::Name,
    host: &str,
    path: &str,
    header: &str,
) -> Swap {
    let Some((scheme, value)) = header.trim().split_once(' ') else {
        return Swap::Untouched;
    };
    let value = value.trim();
    let (offered, basic) = if scheme.eq_ignore_ascii_case("basic") {
        let Some(decoded) = base64::engine::general_purpose::STANDARD
            .decode(value)
            .ok()
            .and_then(|d| String::from_utf8(d).ok())
        else {
            return Swap::Untouched;
        };
        let (user, pass) = decoded.split_once(':').unwrap_or((decoded.as_str(), ""));
        let found = [pass, user]
            .into_iter()
            .find(|v| book::is_placeholder(v))
            .map(str::to_string);
        match found {
            Some(p) => (p, true),
            None => return Swap::Untouched,
        }
    } else if scheme.eq_ignore_ascii_case("token") || scheme.eq_ignore_ascii_case("bearer") {
        if !book::is_placeholder(value) {
            return Swap::Untouched;
        }
        (value.to_string(), false)
    } else {
        return Swap::Untouched;
    };
    // A box that is to have no GitHub token is told so in the words its credential helper says, from
    // the line the refresher leaves both. Reached with a token still there when the owner's choice
    // is newer than the refresh that withdraws it, or when a token could not be removed.
    let no_identity = || {
        let tokens = crate::state::boxes::git_tokens(home, box_name.as_str());
        std::fs::read_to_string(crate::state::access::no_identity_path(&tokens))
            .ok()
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .map(|line| format!("skein: this box has no GitHub token to use here: {line} skein sent nothing to GitHub."))
    };
    let Some(resolved) = book::resolve(home, box_name, &offered) else {
        if let Some(why) = no_identity() {
            return Swap::Refused(401, why);
        }
        return Swap::Refused(
            401,
            "skein: this placeholder is not one this box holds now (it was withdrawn, or it \
             belongs to another box), so skein sent nothing to GitHub"
                .into(),
        );
    };
    let about = super::hosts::about(host, path);
    // A checkout that still has the address a repository had before is asked for a credential by
    // that name, and GitHub sends the request on to the present one: both are the one repository.
    let names = crate::state::github_names::read(home);
    let within = resolved.scope.now(&names).allows(&match &about {
        About::Repo(repo) => About::Repo(names.present(repo).to_ascii_lowercase()),
        other => other.clone(),
    });
    if within == book::Within::No {
        return match no_identity() {
            Some(why) => Swap::Refused(403, why),
            None => Swap::Refused(403, out_of_scope(&resolved.scope, &about)),
        };
    }
    let token = resolved.token.expose();
    let header = match basic {
        true => format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"))
        ),
        false => format!("{scheme} {token}"),
    };
    match within {
        book::Within::IfRepository(id) => Swap::IfRepository {
            header,
            scope: resolved.scope.now(&names),
            id,
        },
        _ => Swap::With(header),
    }
}

/// What a box is told of a request about `about`, which is not within `scope`.
fn out_of_scope(scope: &book::Scope, about: &About) -> String {
    let what = match about {
        About::Repo(repo) => repo.clone(),
        About::RepoId(id) => format!("GitHub's repository number {id}"),
        // Within every scope, so never asked of here.
        About::NoRepo => "that".into(),
        About::Unclear(shape) | About::Unlisted(shape) => {
            return format!(
                "skein: skein cannot tell which repository a path like {shape} is about, and this \
                 box's GitHub credential is for {}, so skein sent nothing to GitHub. A path that \
                 names the repository, /repos/<owner>/<name>/…, works.",
                scope.says()
            );
        }
    };
    format!(
        "skein: this box's GitHub credential is for {}, not {what}, so skein sent nothing to \
         GitHub. To reach it, ask the person to grant this box that repository.",
        scope.says()
    )
}

/// What GitHub said of one repository ([`Inside::ask`]).
enum Told {
    Repository(serde_json::Value),
    /// It answers at this path of the API now.
    MovedTo(String),
    /// There is none, or not one this token can see.
    None,
}

impl Inside {
    async fn pass(&self, mut req: Request<Incoming>) -> Response<Body> {
        let path = req
            .uri()
            .path_and_query()
            .map(|p| p.as_str().to_string())
            .unwrap_or_else(|| "/".into());
        req.headers_mut().remove(hyper::header::PROXY_AUTHORIZATION);
        // GitHub answers for the host and path the scope was checked against: a request may name
        // another host, in its `Host` or its request line, than the one this connection is to.
        let (Ok(host), Ok(uri)) = (
            hyper::header::HeaderValue::from_str(&self.host),
            path.parse::<hyper::Uri>(),
        ) else {
            return plain(StatusCode::BAD_REQUEST, "skein: the request names no path");
        };
        req.headers_mut().insert(hyper::header::HOST, host);
        *req.uri_mut() = uri;
        if let Some(header) = req
            .headers()
            .get(hyper::header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .map(str::to_string)
        {
            let home = self.broker.config.home.clone();
            let (box_name, host) = (self.box_name.clone(), self.host.clone());
            let swapped =
                tokio::task::spawn_blocking(move || swap(&home, &box_name, &host, &path, &header))
                    .await
                    .unwrap_or(Swap::Refused(
                        500,
                        "skein: the broker could not read its book".into(),
                    ));
            let swapped = match swapped {
                Swap::IfRepository { header, scope, id } => {
                    match self.holds(&scope, id, &header).await {
                        Ok(true) => Swap::With(header),
                        Ok(false) => Swap::Refused(403, out_of_scope(&scope, &About::RepoId(id))),
                        Err(e) => Swap::Refused(
                            502,
                            format!(
                                "skein: could not ask GitHub which repository number {id} is \
                                 ({e}), so skein did not send the request. Try it again."
                            ),
                        ),
                    }
                }
                other => other,
            };
            match swapped {
                Swap::Untouched | Swap::IfRepository { .. } => {}
                Swap::With(value) => {
                    let Ok(mut value) = hyper::header::HeaderValue::from_str(&value) else {
                        return plain(
                            StatusCode::BAD_GATEWAY,
                            "skein: the token does not fit a header",
                        );
                    };
                    value.set_sensitive(true);
                    req.headers_mut()
                        .insert(hyper::header::AUTHORIZATION, value);
                }
                Swap::Refused(status, why) => {
                    self.conn.refuse(format!("{status}"));
                    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
                    return plain(status, &why);
                }
            }
        }
        let mut upstream = self.upstream.lock().await;
        if upstream.as_ref().is_none_or(|s| s.is_closed()) {
            match in_time(self.broker.config.limits.wait, self.connect()).await {
                Ok(s) => *upstream = Some(s),
                Err(e) => {
                    self.conn.refuse(format!("could not reach it: {e}"));
                    return plain(
                        StatusCode::BAD_GATEWAY,
                        &format!("skein: {}: {e}", self.host),
                    );
                }
            }
        }
        let Some(send) = upstream.as_mut() else {
            return plain(StatusCode::BAD_GATEWAY, "skein: no connection to GitHub");
        };
        if send.ready().await.is_err() {
            *upstream = None;
            return plain(
                StatusCode::BAD_GATEWAY,
                "skein: the connection to GitHub closed",
            );
        }
        match send.send_request(req).await {
            Ok(res) => res.map(|b| b.boxed()),
            Err(e) => {
                *upstream = None;
                plain(
                    StatusCode::BAD_GATEWAY,
                    &format!("skein: {}: {e}", self.host),
                )
            }
        }
    }

    /// Whether GitHub's repository number `id` is within `scope`, asked with `header`, the token of
    /// that scope, and kept a while ([`NUMBERED_IN`]).
    ///
    /// For one repository the question is that repository's number, so the token is spent on nothing
    /// but the repository it is for; one renamed since answers with a redirect to its number. For an
    /// owner it is whose the numbered repository is, and only the owner's name is read.
    async fn holds(&self, scope: &book::Scope, id: u64, header: &str) -> Result<bool, String> {
        let key = (scope.clone(), id);
        {
            let mut known = self
                .broker
                .numbered
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            known.retain(|_, (yes, at)| {
                at.elapsed() < if *yes { NUMBERED_IN } else { NUMBERED_OUT }
            });
            if let Some((yes, _)) = known.get(&key) {
                return Ok(*yes);
            }
        }
        let ask = |path: String| async move {
            tokio::time::timeout(ASK_WAIT, self.ask(&path, header))
                .await
                .unwrap_or_else(|_| Err("it did not answer in time".into()))
        };
        let yes = match scope {
            book::Scope::Any => true,
            book::Scope::Repo(slug) => {
                if super::hosts::about("api.github.com", &format!("/repos/{slug}"))
                    != About::Repo(slug.clone())
                {
                    return Ok(false);
                }
                match ask(format!("/repos/{slug}")).await? {
                    Told::Repository(r) => r["id"].as_u64() == Some(id),
                    Told::MovedTo(at) => {
                        super::hosts::about("api.github.com", &at) == About::RepoId(id)
                    }
                    Told::None => false,
                }
            }
            book::Scope::Owner(owner) => match ask(format!("/repositories/{id}")).await? {
                Told::Repository(r) => r["owner"]["login"]
                    .as_str()
                    .is_some_and(|login| login.eq_ignore_ascii_case(owner)),
                Told::MovedTo(_) | Told::None => false,
            },
        };
        self.broker
            .numbered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (yes, Instant::now()));
        Ok(yes)
    }

    /// `GET path` on the API with `header` as its `Authorization`, on a connection of its own.
    async fn ask(&self, path: &str, header: &str) -> Result<Told, String> {
        let mut send = self.connect::<Full<Bytes>>().await?;
        let mut auth = hyper::header::HeaderValue::from_str(header).map_err(|e| e.to_string())?;
        auth.set_sensitive(true);
        let req = Request::builder()
            .uri(path)
            .header(hyper::header::HOST, self.host.as_str())
            .header(hyper::header::USER_AGENT, "skein")
            .header(hyper::header::ACCEPT, "application/vnd.github+json")
            .header(hyper::header::AUTHORIZATION, auth)
            .body(Full::new(Bytes::new()))
            .map_err(|e| e.to_string())?;
        let res = send.send_request(req).await.map_err(|e| e.to_string())?;
        match res.status() {
            StatusCode::OK => {
                let body = http_body_util::Limited::new(res.into_body(), ASK_CAP)
                    .collect()
                    .await
                    .map_err(|e| e.to_string())?
                    .to_bytes();
                serde_json::from_slice(&body)
                    .map(Told::Repository)
                    .map_err(|e| e.to_string())
            }
            StatusCode::NOT_FOUND => Ok(Told::None),
            s if s.is_redirection() => Ok(res
                .headers()
                .get(hyper::header::LOCATION)
                .and_then(|l| l.to_str().ok())
                .and_then(|l| l.strip_prefix("https://api.github.com"))
                .map_or(Told::None, |path| Told::MovedTo(path.to_string()))),
            s => Err(format!("it answered {s}")),
        }
    }

    async fn connect<B>(&self) -> Result<hyper::client::conn::http1::SendRequest<B>, String>
    where
        B: hyper::body::Body + Send + 'static,
        B::Data: Send,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let config = &self.broker.config;
        let tcp = match config.github_at {
            Some(at) => TcpStream::connect(at).await,
            None => TcpStream::connect((self.host.as_str(), 443)).await,
        }
        .map_err(|e| e.to_string())?;
        let name = ServerName::try_from(self.host.clone()).map_err(|e| e.to_string())?;
        let tls = tokio_rustls::TlsConnector::from(self.broker.upstream_tls.clone())
            .connect(name, tcp)
            .await
            .map_err(|e| e.to_string())?;
        let (send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(conn);
        Ok(send)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A client's clock, stopped at the time given.
    #[derive(Debug)]
    struct At(chrono::DateTime<chrono::Utc>);

    impl rustls::time_provider::TimeProvider for At {
        fn current_time(&self) -> Option<rustls::pki_types::UnixTime> {
            let secs = u64::try_from(self.0.timestamp()).ok()?;
            Some(rustls::pki_types::UnixTime::since_unix_epoch(
                Duration::from_secs(secs),
            ))
        }
    }

    /// A box's client, trusting the broker's CA and nothing else, reaching `github.com` at `now`:
    /// the connection, both ends, once the handshake is done, or why the client refused it.
    fn reached(
        broker: &Broker,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<(rustls::ClientConnection, rustls::ServerConnection), String> {
        use rustls::pki_types::pem::PemObject as _;
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(broker.ca_pem().as_bytes()).unwrap())
            .unwrap();
        let config =
            rustls::ClientConfig::builder_with_details(super::super::provider(), Arc::new(At(now)))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth();
        let name = ServerName::try_from("github.com").unwrap();
        let mut client = rustls::ClientConnection::new(Arc::new(config), name).unwrap();
        let served = broker.server_config("github.com", now)?;
        let mut server = rustls::ServerConnection::new(served).unwrap();
        while client.is_handshaking() || server.is_handshaking() {
            let mut wire = Vec::new();
            client.write_tls(&mut wire).unwrap();
            server.read_tls(&mut wire.as_slice()).unwrap();
            server.process_new_packets().map_err(|e| e.to_string())?;
            wire.clear();
            server.write_tls(&mut wire).unwrap();
            client.read_tls(&mut wire.as_slice()).unwrap();
            client.process_new_packets().map_err(|e| e.to_string())?;
        }
        Ok((client, server))
    }

    /// **A broker that has run for longer than a certificate is good for still serves one a box
    /// accepts, and a connection opened before the renewal goes on working** (SKEIN-2069).
    ///
    /// What fails it: [`Broker::server_config`] keeping what it made for as long as it runs (the
    /// client forty days on refuses the certificate as expired); making one for every connection
    /// (the second within the hour is not the first's).
    #[test]
    fn a_long_running_broker_serves_a_certificate_that_has_not_ended() {
        use std::io::{Read as _, Write as _};
        let home = crate::testutil::tempdir();
        let broker = Broker::new(Config {
            home: home.to_path_buf(),
            github_at: None,
            extra_roots: Vec::new(),
            upstream_proxy: None,
            limits: Limits::default(),
        })
        .unwrap();
        let start = chrono::Utc::now();
        let (mut client, mut server) = reached(&broker, start).expect("a new broker is refused");

        let kept = broker.server_config("github.com", start).unwrap();
        let hour = start + chrono::Duration::hours(1);
        assert!(Arc::ptr_eq(
            &kept,
            &broker.server_config("github.com", hour).unwrap()
        ));

        for days in [29, 31, 40, 400] {
            if let Err(why) = reached(&broker, start + chrono::Duration::days(days)) {
                panic!("a box is refused by a broker up {days} days: {why}");
            }
        }

        let mut wire = Vec::new();
        client.writer().write_all(b"still here").unwrap();
        client.write_tls(&mut wire).unwrap();
        server.read_tls(&mut wire.as_slice()).unwrap();
        server.process_new_packets().unwrap();
        let mut got = [0u8; 10];
        server.reader().read_exact(&mut got).unwrap();
        assert_eq!(&got, b"still here");
    }

    #[test]
    fn a_proxy_url_comes_down_to_where_it_is() {
        assert_eq!(
            proxy_authority("http://proxy.example:3128").as_deref(),
            Some("proxy.example:3128")
        );
        assert_eq!(
            proxy_authority("http://proxy.example:3128/").as_deref(),
            Some("proxy.example:3128")
        );
        assert_eq!(
            proxy_authority("http://proxy.example").as_deref(),
            Some("proxy.example:80")
        );
        assert_eq!(proxy_authority("http://u:p@proxy.example:1"), None);
    }

    #[test]
    fn the_swap_holds_each_rule() {
        let home = crate::testutil::tempdir();
        let b = crate::util::Name::new("alpha").unwrap();
        let file = crate::state::boxes::git_tokens(&home, "alpha").join("o%2Fr");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        book::place(
            &home,
            &b,
            &file,
            &crate::secret::Secret::new("skein-test-real"),
        )
        .unwrap();
        let ph = std::fs::read_to_string(&file).unwrap();
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);

        let basic = format!("Basic {}", b64(&format!("x-access-token:{ph}")));
        assert_eq!(
            swap(&home, &b, "github.com", "/o/r.git/info/refs", &basic),
            Swap::With(format!("Basic {}", b64("x-access-token:skein-test-real")))
        );
        assert_eq!(
            swap(
                &home,
                &b,
                "api.github.com",
                "/repos/o/r",
                &format!("token {ph}")
            ),
            Swap::With("token skein-test-real".into())
        );
        assert_eq!(
            swap(
                &home,
                &b,
                "api.github.com",
                "/graphql",
                &format!("bearer {ph}")
            ),
            Swap::With("bearer skein-test-real".into())
        );
        assert!(matches!(
            swap(
                &home,
                &b,
                "api.github.com",
                "/repos/o/other",
                &format!("token {ph}")
            ),
            Swap::Refused(403, _)
        ));
        // A path that names another repository some other way, or names nothing plainly.
        for path in [
            "/REPOS/o/other/pulls",
            "/repos/o/r/../../o/other/pulls",
            "/repos/o%2Fother/pulls",
            "//repos/o/other",
            "/user/starred/o/other",
        ] {
            match swap(&home, &b, "api.github.com", path, &format!("token {ph}")) {
                Swap::Refused(403, why) => {
                    assert!(
                        !why.contains("skein-test-real") && !why.contains(&ph),
                        "{why}"
                    )
                }
                other => panic!("{path}: {other:?}"),
            }
        }
        match swap(
            &home,
            &b,
            "api.github.com",
            "/enterprises/acme",
            &format!("token {ph}"),
        ) {
            Swap::Refused(403, why) => {
                assert!(
                    why.contains("a path like api.github.com/enterprises/* "),
                    "{why}"
                )
            }
            other => panic!("{other:?}"),
        }
        // One by its number is GitHub's to say.
        assert_eq!(
            swap(
                &home,
                &b,
                "api.github.com",
                "/repositories/7/issues?page=2",
                &format!("token {ph}")
            ),
            Swap::IfRepository {
                header: "token skein-test-real".into(),
                scope: book::Scope::Repo("o/r".into()),
                id: 7
            }
        );
        let stranger = format!("{}{}", book::PREFIX, "0".repeat(64));
        assert!(matches!(
            swap(
                &home,
                &b,
                "api.github.com",
                "/user",
                &format!("token {stranger}")
            ),
            Swap::Refused(401, _)
        ));
        assert_eq!(
            swap(
                &home,
                &b,
                "api.github.com",
                "/user",
                "token skein-test-own-token"
            ),
            Swap::Untouched
        );
    }

    /// **A box with no GitHub identity is told that, in its credential helper's words**, and not to
    /// ask for a grant the owner could only deny: both with a token not withdrawn yet, for another
    /// repository, and with one that was.
    ///
    /// What fails it: `swap` not reading the refresher's line (`no_identity_path`).
    #[test]
    fn a_box_with_no_identity_is_not_told_to_ask_for_a_grant() {
        let home = crate::testutil::tempdir();
        let b = crate::util::Name::new("alpha").unwrap();
        let tokens = crate::state::boxes::git_tokens(&home, "alpha");
        std::fs::create_dir_all(&tokens).unwrap();
        let file = tokens.join("o%2Fr");
        let real = crate::secret::Secret::new("skein-test-real");
        book::place(&home, &b, &file, &real).unwrap();
        let auth = format!("token {}", std::fs::read_to_string(&file).unwrap());
        let ask = || match swap(&home, &b, "api.github.com", "/repos/o/other", &auth) {
            Swap::Refused(status, why) => (status, why),
            other => panic!("{other:?}"),
        };
        assert!(ask().1.contains("ask the person to grant"), "{:?}", ask());

        let line = "the owner set this box's own repository, o/r, to No identity.";
        std::fs::write(
            crate::state::access::no_identity_path(&tokens),
            format!("{line}\n"),
        )
        .unwrap();
        let (status, why) = ask();
        assert_eq!(status, 403);
        assert!(
            why.contains(line) && !why.contains("ask the person"),
            "{why}"
        );
        std::fs::remove_file(&file).unwrap();
        let (status, why) = ask();
        assert_eq!(status, 401);
        assert!(why.contains(line), "{why}");
    }
}
