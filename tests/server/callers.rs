//! Who may call each route of the machine port, as a real server answers real certificates: a
//! stranger's, a paired machine's of another protocol, and a paired machine's of this one.

use super::pair::*;
use super::*;

/// The status the machine port at `port` answers the certificate in `identity` with.
fn status(port: &str, identity: &Path, method: &str, path: &str, says: Option<u32>) -> u16 {
    std::fs::create_dir_all(identity).unwrap();
    let id = skein::machine::tls::identity_in(identity).unwrap();
    let (conn, _) = skein::machine::tls::client(&id, skein::machine::tls::Pin::Learn).unwrap();
    let sock = TcpStream::connect(port).unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut tls = rustls::StreamOwned::new(conn, sock);
    let says = says
        .map(|n| format!("{}: {n}\r\n", skein::machine::pair::PROTOCOL_HEADER))
        .unwrap_or_default();
    write!(
        tls,
        "{method} {path} HTTP/1.1\r\nHost: {port}\r\nContent-Type: application/json\r\n\
         Content-Length: 2\r\n{says}Connection: close\r\n\r\n{{}}"
    )
    .unwrap();
    let mut raw = Vec::new();
    let _ = tls.read_to_end(&mut raw);
    String::from_utf8_lossy(&raw)
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0)
}

/// **Each route of the machine port serves whom it says and nobody else.** 403 is a certificate
/// nobody paired with, 426 another protocol, and any other status is the route's own answer to `{}`.
///
/// What would make it fail: a route that asks less of its caller than its line here says, or one
/// that answers anything but a POST.
#[test]
fn each_route_of_the_machine_port_serves_only_whom_it_is_for() {
    use skein::machine::pair::PROTOCOL;
    let (mini_home, max_home) = (token_home("who-mini"), token_home("who-max"));
    let (_mini, mini) = machine(&mini_home, "mini-01", Some("127.0.0.1:0"));
    let (_max, max) = machine(&max_home, "m3-max", None);
    let port = machine_port(&mini_home);
    pair_through_the_pages(&mini, &max, &port);
    let strange = Scratch::temp("skein-it-who-stranger");
    let stranger = strange.path().join("private/machine");
    let paired = max_home.join("private/machine");
    let own = |s: u16| !matches!(s, 0 | 403 | 404 | 405 | 426);

    // Whether a stranger is served, and whether a paired machine of another protocol is. The forget
    // is last: it ends the pairing.
    for (path, anyone, any_protocol) in [
        ("/machine/pair", true, true),
        ("/machine/hello", false, true),
        ("/machine/jobs/offer", false, false),
        ("/machine/jobs/send", false, false),
        ("/machine/jobs/output", false, false),
        ("/machine/jobs/stop", false, false),
        ("/machine/repos/room", false, false),
        ("/machine/repos/send", false, false),
        ("/machine/repos/importing", false, false),
        ("/machine/repos/start", false, false),
        ("/machine/forget", false, true),
    ] {
        for says in [None, Some(PROTOCOL + 1), Some(PROTOCOL)] {
            let got = status(&port, &stranger, "POST", path, says);
            // A pairing asked with no proof is refused by the route itself, as unreadable.
            assert!(
                if anyone { own(got) } else { got == 403 },
                "{path} answered a stranger saying {says:?} with {got}"
            );
        }
        for method in ["GET", "PUT", "DELETE"] {
            let got = status(&port, &paired, method, path, Some(PROTOCOL));
            assert_eq!(got, 405, "{method} {path}");
        }
        for says in [None, Some(PROTOCOL + 1)] {
            if path == "/machine/forget" {
                break;
            }
            let got = status(&port, &paired, "POST", path, says);
            assert!(
                if any_protocol { own(got) } else { got == 426 },
                "{path} answered a paired machine saying {says:?} with {got}"
            );
        }
        let says = (path != "/machine/forget").then_some(PROTOCOL);
        let got = status(&port, &paired, "POST", path, says);
        assert!(own(got), "{path} answered its own caller with {got}");
    }
    let after = status(&port, &paired, "POST", "/machine/hello", Some(PROTOCOL));
    assert_eq!(after, 403, "a machine that was forgotten is served");
    for path in ["/", "/api/boxes", "/machine", "/machine/jobs"] {
        let got = status(&port, &paired, "POST", path, Some(PROTOCOL));
        assert_eq!(got, 404, "{path}");
    }
}
