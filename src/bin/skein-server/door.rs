//! What stands between a request and the cockpit: the token gate every route sits behind and
//! the short list of paths open to all, the check that a browser's change or WebSocket comes from
//! the cockpit's own page, the security headers on every answer, and the pages and vendored assets
//! anyone may load.

use super::*;

/// Paths served without the fleet's token.
///
/// Deliberately short, and deliberately a list of *escapes* rather than a list of what is guarded:
/// a new route is protected the moment it is added, and opening one up has to be written down here
/// where it can be read and argued with.
///
/// Each of these is a static asset compiled into this binary — the same bytes for every fleet, no
/// state read, nothing mutated. `/` is here so an unauthenticated visitor gets a page that can
/// explain itself instead of a bare 401, and so `?t=` has somewhere to land.
fn open_to_all(path: &str) -> bool {
    path == "/" || path.starts_with("/vendor/")
}

/// The whole cockpit, when the auth-off switch is set where it is refused (SKEIN-962).
///
/// A fallback and nothing else: every path, every method, the same 503 and the same sentence —
/// including `/` and `/vendor/`, which [`open_to_all`] would otherwise serve. A page that loads and
/// then fails every call it makes is a worse answer than one that says what is wrong, and this is
/// read by a person in a browser at least as often as by `curl`. No [`gate`] layer, because there
/// is nothing here to authenticate: the refusal is the same for the owner and for a box, and it
/// names no secret. It names the variable that is set, which is a fact a box could as easily read
/// off its own environment. The security headers stay on: this is still an origin a browser renders.
pub(super) fn refusal_only() -> Router {
    Router::new()
        .fallback(|| async {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                skein::apiauth::off_switch_refusal(),
            )
        })
        .layer(axum::middleware::from_fn(security_headers))
}

/// What the cockpit sends on every answer. See the layer's own note for what the CSP does and does
/// not close today.
///
/// `img-src` admits `data:` because the page draws inline SVG icons that way, and `blob:` because
/// the terminal and the attachment previews create object URLs. `connect-src` admits `ws:`/`wss:`
/// for the terminal WebSocket, which is same-origin but a different scheme.
const CSP: &str = "default-src 'self'; \
                   script-src 'self' 'unsafe-inline'; \
                   style-src 'self' 'unsafe-inline'; \
                   img-src 'self' data: blob:; \
                   font-src 'self' data:; \
                   connect-src 'self' ws: wss:; \
                   object-src 'none'; \
                   base-uri 'self'; \
                   form-action 'self'; \
                   frame-ancestors 'none'";

pub(super) async fn security_headers(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        ("content-security-policy", CSP),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
    ] {
        // Set rather than appended, and only when the handler did not say otherwise — a route that
        // needs its own policy stays in charge of it.
        if !headers.contains_key(name) {
            if let (Ok(name), Ok(value)) = (
                axum::http::HeaderName::from_bytes(name.as_bytes()),
                axum::http::HeaderValue::from_str(value),
            ) {
                headers.insert(name, value);
            }
        }
    }
    response
}

/// Refuse anything that does not carry the fleet's token.
///
/// This is the answer to a box reaching `host.docker.internal:7878` — see [`skein::apiauth`] for
/// what that allowed and why a secret rather than a peer-address rule.
///
/// The credential also says which surface the call is from (`apiauth::surface`, SKEIN-1565), and
/// the gate puts that on the request for a route that holds answers to a floor (`reply.rs`). A
/// chat credential is stopped here on every route outside the few chat may reach, before any
/// handler runs, so a route added later is closed to chat the day it is added.
///
/// Holding the credential is not enough for a browser: its cookie goes with a request whichever
/// page made it. So a change or a WebSocket is also held to [`from_the_cockpit`] here, before any
/// handler runs and for every route there is.
pub(super) async fn gate(
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if let Some(surface) =
        skein::apiauth::surface(request.method(), request.uri(), request.headers())
    {
        if surface == skein::apiauth::Surface::Chat
            && !skein::apiauth::chat_may_reach(request.method(), request.uri().path())
        {
            return skein::apiauth::chat_refusal().into_response();
        }
        request.extensions_mut().insert(surface);
        // The one place a connection stops being a stranger. Deliberately keyed on the credential
        // and not on being served: `open_to_all` would otherwise promote anything that can spell
        // `GET /`, which is every flooder, and the doorstep would bound nothing.
        let _ = KNOCK.try_with(|knock| knock.prove());
        if (changes_something(request.method()) || asks_for_a_socket(request.headers()))
            && !from_the_cockpit(request.headers(), request.uri())
        {
            return refuse_page(request).await;
        }
        // A change the command line asked for is said in the server's log, with the verb that
        // asked (SKEIN-1519): the log is then where "who wrote this" is answered, now that the
        // terminal's verbs write through here. Only after the token, so a stranger cannot write
        // lines into it, and only a verb's characters, so nobody can write a line that is not one.
        if let Some(verb) = request
            .headers()
            .get(skein::fleet::VERB_HEADER)
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty() && v.len() <= 32)
            .filter(|v| v.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
        {
            eprintln!(
                "skein-server: `skein {verb}` from the command line: {} {}",
                request.method(),
                request.uri().path()
            );
        }
        return next.run(request).await;
    }
    if open_to_all(request.uri().path()) {
        return next.run(request).await;
    }
    // A page loaded before this server started has the token in its cookie and no key. Its wall asks
    // this one read until the answer is not a 401 and then loads the page again (`askAgain`,
    // `src/web/next/noauth.js`), which is all that browser needs ([`index`]).
    if request.uri().path() == "/api/repos" && skein::apiauth::cookie_from_before(request.headers())
    {
        return (StatusCode::CONFLICT, "load the cockpit again\n").into_response();
    }
    skein::apiauth::refusal().into_response()
}

/// The cockpit page, and the one place the fleet's API token becomes a browser session.
///
/// `?t=<token>` is exchanged for the browser's two values (`skein::apiauth`) and then **redirected
/// away**, so the token does not stay in the address bar, in history, or in the `Referer` of
/// anything the page later links to. The cookie is `HttpOnly`. The page's key goes in the redirect's
/// fragment, which a browser sends to no server; the page keeps it and clears it from the address.
///
/// A cookie that holds the token itself is exchanged the same way, so a browser that opened its link
/// before there was a key goes on without opening it again.
///
/// The document itself is served to anyone who asks. It holds no secrets — it is the same HTML
/// compiled into this binary — and gating it would only mean an unauthenticated visitor got a blank
/// page instead of one that can say what is wrong.
///
/// The page is the one built from `src/web/next/` (SKEIN-1587). The old page, the `/v2` board and
/// `/next`, where this page was served beside the old one, went at the swap (SKEIN-1734); a
/// bookmark to either path is answered like any other unknown path.
pub(super) async fn index(
    Query(q): Query<HashMap<String, String>>,
    headers: axum::http::HeaderMap,
) -> Response {
    page(&q, &headers, "/", NEXT)
}

/// The page and nothing else: no token is looked for, and `?t=` stays in the address for when it is
/// loaded again.
pub(super) fn plain_page() -> Response {
    page_answer(NEXT)
}

fn page_answer(body: &'static str) -> Response {
    let headers = [
        (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8"),
        // The UI is embedded in and version-coupled to this binary. Reusing an older document after
        // a server restart mixes stale JS/CSS with new API behaviour, so the browser must revalidate.
        (axum::http::header::CACHE_CONTROL, "no-store"),
    ];
    (headers, body).into_response()
}

/// One page, one session exchange.
///
/// `?t=<token>` is exchanged for an `HttpOnly` cookie and redirected **back to the page that was
/// asked for**. There is one page now; the path stays an argument because the redirect is a
/// property of the exchange, not of `/`.
fn page(
    q: &HashMap<String, String>,
    sent: &axum::http::HeaderMap,
    self_path: &str,
    body: &'static str,
) -> Response {
    let offered = q.get("t").map(String::as_str).unwrap_or_default();
    if let Some((cookie, key)) = skein::apiauth::exchange(offered, sent) {
        // `SameSite=Strict` is what closes cross-site POSTs to this API. `Path=/` covers the
        // WebSocket as well as `/api`. No `Secure`, because the ordinary case is plain http on
        // loopback and a Secure cookie would simply never be stored there.
        return (
            StatusCode::SEE_OTHER,
            [
                (
                    axum::http::header::LOCATION,
                    format!("{self_path}#k={}", key.expose()),
                ),
                (
                    axum::http::header::SET_COOKIE,
                    format!(
                        "{}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000",
                        skein::apiauth::COOKIE,
                        cookie.expose()
                    ),
                ),
                (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
            ],
            "",
        )
            .into_response();
    }
    // A wrong token gets the page and no cookie, rather than a hint that it was wrong.
    page_answer(body)
}

/// One asset by name, or a 404 that says nothing about why.
///
/// "No such asset" and "that path may not name one" are the same answer on purpose: a caller probing
/// for the difference learns nothing, and there is nothing a person can do with the distinction that
/// a 404 does not already tell them.
pub(super) async fn asset(name: &str) -> Response {
    match skein::assets::get(name) {
        Some(a) => (
            [
                (axum::http::header::CONTENT_TYPE, a.content_type),
                (axum::http::header::CACHE_CONTROL, a.cache),
            ],
            a.bytes,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The files the page loads, all in this binary.
pub(super) fn vendored() -> Router {
    Router::new()
        .route("/vendor/xterm.js", get(|| asset("xterm.min.js")))
        .route("/vendor/xterm.css", get(|| asset("xterm.min.css")))
        .route("/vendor/addon-fit.js", get(|| asset("addon-fit.min.js")))
        .route("/vendor/marked.js", get(|| asset("marked.min.js")))
        // The cockpit's own pure functions, built from `cockpit/src`. Served the same way as the
        // vendored ones because it is the same kind of thing: bytes the page needs, in the binary.
        .route("/vendor/cockpit.js", get(|| asset("cockpit.js")))
        .route("/vendor/fence.js", get(|| asset("fence.js")))
        // One route, no code per file. This is what a built bundle is served by.
        .route("/assets/*path", get(any_asset))
}

/// The route a built bundle is served by. The path is a name relative to the asset root and never a
/// path this process joins onto anything a caller chose — see `skein::assets`.
pub(super) async fn any_asset(Path(path): Path<String>) -> Response {
    asset(&path).await
}

/// Is this a method that may change something? Every one but the two that only read. The `GET`
/// routes that do more than read are the WebSockets, which [`asks_for_a_socket`] finds.
fn changes_something(method: &axum::http::Method) -> bool {
    !matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD)
}

/// Is this a WebSocket handshake? Either header says so, and a handler's own extractor wants both.
fn asks_for_a_socket(headers: &axum::http::HeaderMap) -> bool {
    headers.contains_key(axum::http::header::UPGRADE)
        || headers.contains_key(axum::http::header::SEC_WEBSOCKET_KEY)
}

/// A host and a port, as `Host`, an `Origin` and `$SKEIN_ALLOWED_ORIGINS` write them: the host in
/// lower case, an IPv6 literal without its brackets.
#[derive(Debug, PartialEq)]
struct Address {
    host: String,
    port: Option<u16>,
}

impl Address {
    fn parse(authority: &str) -> Option<Address> {
        let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
            let (host, after) = rest.split_once(']')?;
            match after.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if after.is_empty() => (host, None),
                None => return None,
            }
        } else if authority.matches(':').count() > 1 {
            (authority, None) // an IPv6 literal written bare, as the setting may hold one
        } else {
            match authority.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (authority, None),
            }
        };
        if host.is_empty() {
            return None;
        }
        Some(Address {
            host: host.to_ascii_lowercase(),
            port: match port {
                Some(port) => Some(port.parse().ok()?),
                None => None,
            },
        })
    }
}

/// The port a scheme means when an address names none.
fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

/// Did the cockpit's own page make this request, or something that is not a browser?
///
/// A browser sends `Origin` on every change and every WebSocket handshake, and page script cannot
/// forge it or `Sec-Fetch-Site`. A client that sends neither is not a browser, and the token is all
/// it is asked for.
///
/// * `Sec-Fetch-Site`, where the browser sends it, says the page and this server are one origin.
/// * `Origin` names the host **and port** the request's own `Host` does. A browser keeps one cookie
///   for every port of a host, so the port is what tells the cockpit from another local server. The
///   scheme is not compared: `tailscale serve` is https in front of this plain http port, and
///   passes `Host` on as the browser sent it.
/// * That host is one skein expects to be served at ([`is_expected`]). A name somebody else points
///   at this address has an `Origin` equal to its `Host` too.
///
/// Or the origin is in `$SKEIN_ALLOWED_ORIGINS` ([`is_listed`]), whatever `Host` says: many proxies
/// write their own there.
fn from_the_cockpit(headers: &axum::http::HeaderMap, uri: &axum::http::Uri) -> bool {
    if let Some(site) = headers.get("sec-fetch-site") {
        if site != "same-origin" && site != "none" {
            return false;
        }
    }
    let Some(origin) = headers.get(axum::http::header::ORIGIN) else {
        return true;
    };
    let Some((scheme, page)) = origin
        .to_str()
        .ok()
        .and_then(|origin| origin.split_once("://"))
        .and_then(|(scheme, rest)| Some((scheme, Address::parse(rest)?)))
    else {
        return false; // `null`, or nothing a browser writes
    };
    let here = match headers.get(axum::http::header::HOST) {
        Some(host) => host.to_str().ok().and_then(Address::parse),
        None => uri.authority().and_then(|a| Address::parse(a.as_str())),
    };
    let port = page.port.or(default_port(scheme));
    let is_here = here
        .is_some_and(|here| here.host == page.host && here.port.or(default_port(scheme)) == port);
    (is_here && is_expected(&page.host)) || is_listed(scheme, &page.host, port, is_here)
}

/// A host skein expects its cockpit to be served at with no setting: loopback, any `*.ts.net` name
/// and any Tailscale address.
fn is_expected(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1")
        || host.ends_with(".ts.net")
        || is_tailnet_ip(host)
}

/// Is this origin in `$SKEIN_ALLOWED_ORIGINS`, a comma-separated list for proxies skein cannot know?
///
/// An entry is a host, `host:port`, or a whole origin with its scheme. One without a port means the
/// scheme's own port, or the port the request's `Host` names too (`is_here`), so another server on
/// the proxy's host is not let in by it.
fn is_listed(scheme: &str, host: &str, port: Option<u16>, is_here: bool) -> bool {
    let Ok(list) = std::env::var("SKEIN_ALLOWED_ORIGINS") else {
        return false;
    };
    list.split(',').map(str::trim).any(|entry| {
        let (only, authority) = match entry.split_once("://") {
            Some((scheme, rest)) => (Some(scheme), rest.trim_end_matches('/')),
            None => (None, entry),
        };
        Address::parse(authority).is_some_and(|entry| {
            entry.host == host
                && only.is_none_or(|only| only.eq_ignore_ascii_case(scheme))
                && match entry.port {
                    Some(named) => Some(named) == port,
                    None => is_here || port == default_port(scheme),
                }
        })
    })
}

/// Refuse a request [`from_the_cockpit`] did not vouch for: a socket in words its page can read
/// ([`refuse_origin`]), anything else with a 403 and the same sentence. The header is what the page
/// knows this 403 from any other by (`src/web/next/noauth.js`).
async fn refuse_page(request: axum::extract::Request) -> Response {
    use axum::extract::FromRequestParts;
    let (mut parts, _) = request.into_parts();
    if let Ok(ws) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        return refuse_origin(ws, &parts.headers);
    }
    (
        StatusCode::FORBIDDEN,
        [("x-skein-refused", "origin")],
        origin_refusal(&parts.headers),
    )
        .into_response()
}

/// The close code on a socket refused by [`refuse_page`] (SKEIN-1822). In the 4000-4999 range an
/// application may define, for the reason `CLOSE_NOTHING_TO_RECONNECT` gives in `terminal.rs`, and a
/// code of its own rather than that one's because it is not about one terminal: every socket this
/// page opens is refused the same way until the server is restarted with another setting. Spelled
/// here and as `TERM_ORIGIN_REFUSED` in `cockpit/src/reconnect.mjs`; `tests/ui/origin.mjs` checks
/// it arrives.
const CLOSE_ORIGIN_REFUSED: u16 = 4003;

/// Refuse a WebSocket whose `Origin` skein does not serve, in words the page can read.
///
/// **It accepts the upgrade in order to refuse it.** A handshake answered 403 shows page script
/// nothing but a close with no code, which `/next` reads as a dropped connection: it reconnected
/// five times and then asked for skein to be reachable, which it was (SKEIN-1822). Upgraded, the
/// socket carries one sentence and [`CLOSE_ORIGIN_REFUSED`], and then nothing: no box is looked up,
/// no name is checked and no act is found, so what a page on a foreign origin learns is that skein
/// is here and refuses it, which the 403 told it too. A client that sends no `Origin` never gets
/// here (see [`from_the_cockpit`]).
///
/// The sentence names the origin as the browser sent it. `HeaderValue::to_str` admits only visible
/// ASCII, so nothing in it can drive the terminal it is written to.
fn refuse_origin(ws: WebSocketUpgrade, headers: &axum::http::HeaderMap) -> Response {
    let sentence = format!("{}\r\n", origin_refusal(headers));
    ws.on_upgrade(move |mut socket| async move {
        let _ = socket.send(Message::Text(sentence)).await;
        let _ = socket
            .send(Message::Close(Some(CloseFrame {
                code: CLOSE_ORIGIN_REFUSED,
                reason: "origin".into(),
            })))
            .await;
        hang_up(&mut socket).await;
    })
}

/// What a refused page is told, in one sentence: the address to use instead and, for a proxy the
/// person runs, the setting, what to put in it, and that it takes a restart. The entry carries the
/// page's port when it has one, which is right whether or not the proxy passes `Host` on.
fn origin_refusal(headers: &axum::http::HeaderMap) -> String {
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("another address");
    let entry = origin
        .split_once("://")
        .map_or("its host", |(_, authority)| authority);
    format!(
        "skein: this page is open at {origin}, and skein takes changes and terminals only from its \
         own page, so open the cockpit at the address the install's last words give, or, if a \
         proxy of yours serves skein here, add {entry} to SKEIN_ALLOWED_ORIGINS in skein-server's \
         environment and restart skein-server."
    )
}

/// Is `host` an IP literal inside Tailscale's assigned ranges — CGNAT `100.64.0.0/10` (IPv4) or the
/// `fd7a:115c:a1e0::/48` ULA prefix (IPv6)? Lets a raw tailnet address be a valid address for the cockpit
/// when the operator binds off-loopback, without listing each box's IP in `$SKEIN_ALLOWED_ORIGINS`.
/// A non-IP host (e.g. `evil.com`) never parses, so this only ever widens access to the tailnet.
fn is_tailnet_ip(host: &str) -> bool {
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1]) // 100.64.0.0/10
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0 // fd7a:115c:a1e0::/48
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    /// Would a change or a socket carrying these headers be taken?
    fn taken(headers: &[(&'static str, &str)]) -> bool {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.insert(*name, value.parse().unwrap());
        }
        from_the_cockpit(&map, &"/api/boxes".parse().unwrap())
    }

    /// A page at `origin` asking the server the browser knows as `host`.
    fn page(origin: &str, host: &str) -> bool {
        taken(&[("origin", origin), ("host", host)])
    }

    /// **What would make this fail:** requiring an `Origin`, which only browsers send; or losing
    /// one of the addresses the cockpit is opened at.
    #[test]
    fn the_cockpits_own_page_is_taken_at_every_address_it_is_served_at() {
        let _env = super::env_lock();
        assert!(taken(&[("host", "127.0.0.1:7878")])); // the command line, the chat bridge, a hook
        assert!(page("http://127.0.0.1:7878", "127.0.0.1:7878"));
        assert!(page("http://localhost:7878", "localhost:7878"));
        assert!(page("http://[::1]:7878", "[::1]:7878"));
        // A forwarded port: the browser's port is in both headers, whatever port is bound here.
        assert!(page("http://127.0.0.1:9000", "127.0.0.1:9000"));
        // `tailscale serve`: https outside, and `Host` as the browser sent it.
        assert!(page("https://box.my-tnet.ts.net", "box.my-tnet.ts.net"));
        assert!(page("https://box.my-tnet.ts.net", "box.my-tnet.ts.net:443"));
        assert!(page(
            "https://box.my-tnet.ts.net:8443",
            "box.my-tnet.ts.net:8443"
        ));
        assert!(page(
            "http://box.my-tnet.ts.net:7878",
            "box.my-tnet.ts.net:7878"
        ));
        assert!(page("http://100.64.0.30:7878", "100.64.0.30:7878"));
        assert!(page(
            "http://[fd7a:115c:a1e0::1]:7878",
            "[fd7a:115c:a1e0::1]:7878"
        ));
    }

    /// **What would make this fail:** comparing hosts without their ports.
    #[test]
    fn a_page_on_another_port_or_name_of_this_machine_is_refused() {
        let _env = super::env_lock();
        assert!(!page("http://127.0.0.1:3000", "127.0.0.1:7878"));
        assert!(!page("http://localhost:3000", "localhost:7878"));
        assert!(!page("http://localhost", "localhost:7878"));
        assert!(!page("http://localhost:7878", "127.0.0.1:7878"));
        assert!(!page("https://other.my-tnet.ts.net", "box.my-tnet.ts.net"));
        assert!(!page(
            "https://box.my-tnet.ts.net:8443",
            "box.my-tnet.ts.net"
        ));
        assert!(!page("http://100.64.0.1:7878", "100.64.0.30:7878"));
        assert!(!page("null", "127.0.0.1:7878"));
        assert!(!page("http://127.0.0.1:7878", "127.0.0.1:junk"));
        assert!(!taken(&[("origin", "http://127.0.0.1:7878")])); // no Host to be equal to
    }

    /// **What would make this fail:** taking `Origin` equal to `Host` as enough, which a name
    /// pointed at this address satisfies.
    #[test]
    fn a_host_skein_does_not_expect_is_refused_though_origin_and_host_agree() {
        let _env = super::env_lock();
        for origin in [
            "https://evil.com",
            "https://box.ts.net.evil.com", // only contains ts.net
            "http://100.128.0.1:7878",     // outside 100.64.0.0/10
            "http://192.168.1.10:7878",
            "http://8.8.8.8",
            "http://[2001:db8::1]:7878",
        ] {
            let host = origin.split_once("://").unwrap().1;
            assert!(!page(origin, host), "{origin}");
        }
    }

    /// **What would make this fail:** not reading `Sec-Fetch-Site`, or refusing `none`, which is a
    /// request no page made.
    #[test]
    fn a_browser_that_says_another_site_made_the_request_is_refused() {
        let _env = super::env_lock();
        for (site, want) in [
            ("same-origin", true),
            ("none", true),
            ("same-site", false),
            ("cross-site", false),
        ] {
            let host = ("host", "127.0.0.1:7878");
            assert_eq!(taken(&[("sec-fetch-site", site), host]), want, "{site}");
            assert_eq!(
                taken(&[
                    ("sec-fetch-site", site),
                    host,
                    ("origin", "http://127.0.0.1:7878")
                ]),
                want,
                "{site}, with an origin"
            );
        }
    }

    /// **What would make this fail:** an entry with no port needing one, or letting every port in.
    #[test]
    fn origin_guard_honours_allowlist() {
        let _env = super::env_lock();
        std::env::set_var(
            "SKEIN_ALLOWED_ORIGINS",
            "proxy.local, other.host:8443,https://whole.host/, fd00::5",
        );
        let own = "127.0.0.1:7878"; // what a proxy that writes its own `Host` sends
        let got = [
            page("https://proxy.local", own),
            page("https://proxy.local", "proxy.local"),
            page("https://proxy.local:8443", "proxy.local:8443"),
            page("https://other.host:8443", own),
            page("https://whole.host", own),
            page("http://[fd00::5]", own),
            page("https://proxy.local:3000", own),
            page("https://proxy.local:3000", "proxy.local"),
            page("https://other.host", own),
            page("http://whole.host", own),
            page("https://nope.local", own),
        ];
        std::env::remove_var("SKEIN_ALLOWED_ORIGINS");
        assert_eq!(
            got,
            [true, true, true, true, true, true, false, false, false, false, false]
        );
    }

    /// **What would make this fail:** the sentence losing the setting's name, the restart, or the
    /// address the page is at, or naming an entry the setting would not match.
    #[test]
    fn an_origin_refusal_names_the_setting_and_the_entry_to_put_in_it() {
        let mut headers = HeaderMap::new();
        headers.insert("origin", "https://proxy.local:8443".parse().unwrap());
        let said = origin_refusal(&headers);
        assert!(said.contains("open at https://proxy.local:8443,"), "{said}");
        assert!(
            said.contains("add proxy.local:8443 to SKEIN_ALLOWED_ORIGINS"),
            "{said}"
        );
        assert!(said.contains("restart skein-server"), "{said}");
        assert!(
            !said.contains("  "),
            "a continuation was joined by the shell: {said}"
        );
    }
}
