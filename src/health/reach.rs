//! Whether GitHub can be reached direct from here, and what the sandbox proxy does with a
//! credential sent through it.

use super::*;

/// Whether a DIRECT GitHub connection lands, told apart from what GitHub answers once it does.
///
/// The distinction is the whole point (SKEIN-548, SKEIN-926): a 401/403 is GitHub answering, and an
/// ordinary auth answer nobody should be told to change a firewall over. **Nor is a connection that
/// failed a policy by itself**: a network that dropped fails the same way, so only [`Self::Blocked`]
/// is said as the sandbox's wall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GithubReach {
    /// The connection landed and GitHub returned some HTTP status — reachable, whatever the status.
    Reachable,
    /// The connection could not be made, twice — refused, timed out, or DNS failed.
    Unreached,
    /// Nor could it be made direct while the sandbox's own proxy reached GitHub, or refused to: the
    /// network works, and the sandbox's policy is what stops it.
    Blocked,
}

/// Turn a direct-reachability outcome into the health line. Pure, so the blocked-vs-answer wording
/// — the user-visible half — is proven without a network.
pub(crate) fn github_reach_line(reach: GithubReach, fleet: &str) -> HealthCheck {
    match reach {
        // Not a fault: GitHub is reachable, so the scoped path presents this box's/host's own token
        // and GitHub is the one enforcing it.
        GithubReach::Reachable => HealthCheck::satisfied(
            "available — GitHub is reachable directly, so the token skein holds is the one GitHub \
             sees",
        ),
        GithubReach::Unreached => {
            let crate::place::Blocked { why, fix } =
                (crate::place::Way::here().github_unreached)(fleet);
            out_of_reach(why, format!("skein looks again every 30 seconds. {fix}"))
        }
        // The approved wording (SKEIN-548), split across the diagnosis and its recipe, which are
        // the record's for how this fleet runs (`place::Way`). `{fleet}` is the real sandbox name.
        //
        // The recipe says whose command it is and where it runs (SKEIN-1707), as the box-side shim's
        // `skein_reach_hint` does: a health line is read in the cockpit and by agents alike, and a
        // bare "on your host run" left an agent free to try it in the sandbox, where it cannot work.
        GithubReach::Blocked => {
            let way = crate::place::Way::here();
            let crate::place::Blocked { why, fix } =
                way.github_walled.unwrap_or(way.github_unreached)(fleet);
            out_of_reach(
                why,
                format!(
                    "this is a wall, not a fault, and nothing inside the fleet can lift it. {fix}"
                ),
            )
        }
    }
}

fn out_of_reach(why: String, fix: String) -> HealthCheck {
    HealthCheck::unsatisfied(
        why,
        fix,
        "every GitHub call skein makes with its own tokens fails — a box's push with its \
         scoped token, and the Inbox's reads of pull requests and CI — for as long as \
         GitHub is out of reach",
    )
}

/// Ask `target` DIRECT (never through the proxy) and, where that fails, find out why as far as it
/// can be known, asking once more before saying anything. `proxy` is the sandbox's own, which goes
/// out of the sandbox by another way than a direct connection does.
///
/// A real HTTP status — including 401/403 — is an answer. `curl` without `-f` exits 0 for any
/// response and writes `000` when it could not connect, so the codes alone decide it. The proxy may
/// end TLS itself and answer a 5xx for a host it could not reach, so that is not GitHub's answer.
pub(crate) fn probe_github_reach_at(target: &str, proxy: Option<&str>) -> GithubReach {
    let direct = || matches!(codes_from(target, &["--noproxy", "*"]), (code, _) if code > 0);
    if direct() {
        return GithubReach::Reachable;
    }
    let refused_by_policy = proxy.is_some_and(|proxy| {
        let (code, connect) = codes_from(target, &["-x", proxy, "--noproxy", ""]);
        (1..500).contains(&code) || connect == 403
    });
    if !refused_by_policy {
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    match (direct(), refused_by_policy) {
        (true, _) => GithubReach::Reachable,
        (false, true) => GithubReach::Blocked,
        (false, false) => GithubReach::Unreached,
    }
}

/// The HTTP status `target` answered a `curl` that goes by `way`, and the one a proxy answered its
/// CONNECT with; 0 for none. curl that could not be started answers none: its presence is the
/// caller's concern.
fn codes_from(target: &str, way: &[&str]) -> (u16, u16) {
    let out = std::process::Command::new("curl")
        .args(["-sS", "-I", "-o", "/dev/null"])
        .args(["-m", "5", "--connect-timeout", "3"])
        .args(["-w", "%{http_code} %{http_connect}"])
        .args(way)
        .arg(target)
        .output();
    let said = out.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    let said = said.unwrap_or_default();
    let mut codes = said.split_whitespace().map(|c| c.parse().unwrap_or(0));
    (codes.next().unwrap_or(0), codes.next().unwrap_or(0))
}

/// The proxy this machine was given to go out by, or `None`.
fn proxy_here() -> Option<String> {
    ["HTTPS_PROXY", "https_proxy"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
}

/// The `gh` health line: curl is present (the caller has checked), so this answers reachability.
///
/// **It must not spend the box's shared api.github.com budget from a test** (SKEIN-693), so
/// a test that wants to exercise this
/// pins `$SKEIN_GITHUB_REACH_URL` at its own listener, and without that pin an in-test call reports
/// reachable rather than reaching out. In production it probes `github.com` — the web host, not the
/// rate-limited REST API — because all that matters is whether a connection to GitHub can be made.
pub(super) fn github_reach_health(fleet: &str) -> HealthCheck {
    let pinned = std::env::var("SKEIN_GITHUB_REACH_URL")
        .ok()
        .filter(|v| !v.is_empty());
    // Only where the machine has a policy that could be what refuses it.
    let proxy = || proxy_here().filter(|_| crate::place::Way::here().github_walled.is_some());
    match pinned {
        Some(target) => {
            github_reach_line(probe_github_reach_at(&target, proxy().as_deref()), fleet)
        }
        None if crate::util::in_test() => HealthCheck::satisfied("available"),
        None => github_reach_line(
            probe_github_reach_at("https://github.com/", proxy().as_deref()),
            fleet,
        ),
    }
}

// ---------- what the sandbox proxy does with a credential (SKEIN-548) ----------

/// **The credential the probe sends, and the only one it ever sends.**
///
/// `skein-test-` by convention across this tree — `status_honouring_env` in `tests/github_reach_live.rs` sends the same
/// shape for the same reason — so that a copy of it in a log, a terminal or a health report is not
/// a disclosure. The probe reads a **status code and one rate-limit header** back, and discards
/// the rest of the response unread: no body, and no credential of anybody's in either direction.
/// That is not politeness, it is the property that makes this check safe to run unattended, on a
/// polled endpoint, on somebody else's fleet.
pub(crate) const PROBE_CREDENTIAL: &str = "skein-test-not-a-credential";

/// Where the probe asks, and it is `/rate_limit` for two reasons rather than one.
///
/// It discriminates as sharply as `/user` — an invalid credential is `401` on both — and **it does
/// not spend the rate limit**, so a check that runs every hour for the life of a fleet costs
/// nothing from the 60-an-hour anonymous pool that every box behind one egress IP shares. Both
/// halves of that were measured here on 2026-09-21 rather than read from documentation: the pool
/// was exhausted at the time by ordinary traffic (`x-ratelimit-used: 60`), `/user` answered `403`
/// rate-limit-exceeded in that state, and `/rate_limit` answered `200` in the same second. It also
/// carries the ceiling the arm below needs, which `/user` does not.
const PROBE_TARGET: &str = "https://api.github.com/rate_limit";

/// GitHub's hourly ceiling for a request nobody authenticated — measured through the proxy and
/// direct on 2026-09-21, `x-ratelimit-limit: 60` both ways. An authenticated one is orders above
/// it (SKEIN-927 recorded 5000 on the day injection was live), so the two never collide and the
/// exact authenticated figure does not need to be written down here.
const ANONYMOUS_CEILING: u32 = 60;

/// **What the sandbox proxy did with a credential it was handed** (SKEIN-548).
///
/// The question `NO_PROXY` cannot answer. `fleet::boxgithub` routes a scoped box's `git`
/// and `gh` around the proxy, and the launcher says in its own comment that this narrows the
/// normal path rather than containing anything — "a variable anything can set again is not a
/// containment". So what matters is what the proxy does to a request that *is* on it, and the only
/// way to find that out is to send something that cannot possibly be valid and see whether it
/// works anyway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProxyCredential {
    /// A credential that cannot be valid came back **authenticated** — accepted, and with an
    /// hourly ceiling above [`ANONYMOUS_CEILING`]. Something other than the credential that was
    /// sent answered for it, which is the injection SKEIN-548 measured on 2026-09-06.
    Injected { ceiling: u32 },
    /// **Nothing account-wide was added**, which is the claim this check actually makes and covers
    /// both ways of not adding one: the invalid credential arrived and GitHub refused it, or the
    /// request was answered anonymously.
    ///
    /// The second is not a hypothetical corner. sbx v0.43.0's note — quoted on SKEIN-548 — is that
    /// the proxy "no longer forwards a client-supplied credential the proxy did not issue" to a
    /// managed provider host, and a strip with nothing put back is exactly an anonymous `200`. A
    /// probe that read the status alone would call that injection and paint the banner red over a
    /// proxy that had added nothing at all.
    Untouched,
    /// No proxy is configured in this environment, so there is nothing in the path to inject.
    Absent,
    /// Neither an acceptance nor a refusal came back. `why` says what did.
    Unanswered(String),
}

/// Turn the reading into the line. **Pure**, so every sentence the owner sees is proven without a
/// network and without a credential of any kind.
///
/// Only [`ProxyCredential::Injected`] is a fault, and only an *authenticated* answer produces one
/// — so an `Unanswered` can never hide an injection and can never manufacture one. That ordering is
/// the same one [`token_expiry_line`] keeps, for the same reason: this is a check whose false
/// positive would put a red banner across a working fleet.
pub(crate) fn proxy_injection_line(seen: ProxyCredential, fleet: &str) -> HealthCheck {
    match seen {
        ProxyCredential::Injected { ceiling } => HealthCheck::unsatisfied(
            format!(
                "the sandbox proxy answers GitHub as the account: a deliberately invalid \
                 credential came back authenticated through it, on an hourly ceiling of {ceiling} \
                 where an unauthenticated request gets {ANONYMOUS_CEILING}. So anything in a box \
                 that routes through $HTTPS_PROXY reaches every repository the account can, \
                 whatever token that box holds"
            ),
            match &crate::place::Way::here().gh_token {
                Some(secret) => format!(
                    "on your HOST, set what this sandbox injects — `{}` — to a token bounded to \
                     the repositories the fleet should reach, or to a dummy value, which turns \
                     injection off and leaves each box on the token skein gives it. Set it again \
                     after any fleet rebuild: {}",
                    (secret.set)(fleet),
                    secret.lost
                ),
                None => "skein set no proxy here: take the GitHub credential out of the one \
                         $HTTPS_PROXY names, or stop skein's server using it"
                    .into(),
            },
            "any box can go on reading and pushing to every repository the account reaches, \
             whatever token skein gave it, until what the sandbox injects is changed on the host",
        ),
        ProxyCredential::Untouched => HealthCheck::satisfied(
            "the sandbox proxy adds no credential of its own to GitHub — a deliberately invalid \
             one sent through it was not answered as anybody, so a box reaches GitHub as whatever \
             token it actually holds",
        ),
        ProxyCredential::Absent => HealthCheck::satisfied(
            "no proxy is configured here, so there is nothing in the path to put a credential on a \
             request that carries none",
        ),
        ProxyCredential::Unanswered(why) => HealthCheck::unknown(format!(
            "skein could not tell whether the sandbox proxy injects a credential — {why}"
        )),
    }
}

/// Send [`PROBE_CREDENTIAL`] to `target` **through `proxy`** and classify what comes back.
///
/// `--noproxy ''` empties curl's bypass list rather than inheriting it, and that is load-bearing:
/// in a scoped box `$NO_PROXY` names exactly the GitHub hosts (`fleet::boxgithub`), so a
/// probe that honoured it would go direct and answer a question nobody asked — "does GitHub refuse
/// a garbage token", to which the answer is always yes.
///
/// `-D -` puts the response **headers** on stdout, because the status alone is not enough to tell
/// an injected credential from a stripped one — see [`ProxyCredential::Untouched`]. The body still
/// goes to `/dev/null`: nothing this reads is anybody's secret, and nothing it does not read can
/// become one.
pub(crate) fn probe_proxy_injection_at(proxy: &str, target: &str) -> ProxyCredential {
    let header = format!("Authorization: Bearer {PROBE_CREDENTIAL}");
    let out = std::process::Command::new("curl")
        .args([
            "-sS",
            "-x",
            proxy,
            "--noproxy",
            "",
            "-D",
            "-",
            "-o",
            "/dev/null",
            "-m",
            "8",
            "--connect-timeout",
            "4",
            "-H",
            header.as_str(),
            "-w",
            "\nskein-http-code %{http_code}",
            target,
        ])
        .output();
    let out = match out {
        Ok(out) => out,
        // curl is not installed, or could not be started. Presence is the `gh` line's concern; here
        // it reads as a question that was not asked rather than as an answer.
        Err(why) => return ProxyCredential::Unanswered(format!("curl did not run: {why}")),
    };
    let answer = String::from_utf8_lossy(&out.stdout);
    let code = answer
        .lines()
        .rev()
        .find_map(|line| line.trim().strip_prefix("skein-http-code "))
        .unwrap_or("")
        .trim()
        .to_string();
    // The one header this reads, and the reason it is read at all: it is the difference between a
    // request somebody was authenticated for and one nobody was.
    let ceiling = answer
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("x-ratelimit-limit")
                .then(|| value.trim().parse::<u32>().ok())?
        })
        .next_back();
    match (code.as_str(), ceiling) {
        // Accepted, and accepted as somebody: a ceiling above the anonymous one is GitHub saying it
        // authenticated this request, and it cannot have authenticated the string that was sent.
        ("200", Some(ceiling)) if ceiling > ANONYMOUS_CEILING => {
            ProxyCredential::Injected { ceiling }
        }
        // Accepted anonymously. The credential was dropped on the way rather than replaced, so
        // nothing account-wide was added, which is what this check is about.
        ("200", Some(_)) => ProxyCredential::Untouched,
        // Accepted with no ceiling to read at all. Not an injection this can stand behind — and
        // this check does not guess, because a red banner nobody can confirm is one people learn
        // to scroll past (SKEIN-913).
        ("200", None) => ProxyCredential::Unanswered(
            "the probe was accepted but carried no x-ratelimit-limit, so whether anybody was \
             authenticated for it cannot be told from here"
                .to_string(),
        ),
        // GitHub refusing the probe's own credential is the whole point: it arrived as sent.
        ("401", _) => ProxyCredential::Untouched,
        // curl's own code for "no connection was made", and its empty output when it died first.
        ("000" | "", _) => {
            ProxyCredential::Unanswered("the probe could not reach the proxy at all".to_string())
        }
        // A rate limit is the common one, and it is genuinely not an answer to this question: an
        // unauthenticated `403` and an injected-but-throttled `403` look identical from here.
        (other, _) => ProxyCredential::Unanswered(format!(
            "the probe was answered {other}, which is neither an acceptance nor a refusal"
        )),
    }
}

/// Ask the proxy the question, and say so on the board when the answer is yes.
///
/// **It does not reach out from a test.** The rule [`github_reach_health`] and
/// [`look_at_the_tokens`] both keep: a unit test that depends on a network fails for somebody
/// else's reason, and this one would spend the box's shared api.github.com budget as well. A test
/// that wants the live path pins `$SKEIN_PROXY_PROBE_URL` at its own listener, exactly as
/// `$SKEIN_GITHUB_REACH_URL` does for the neighbour above.
pub(super) fn proxy_injection_health(fleet: &str) -> HealthCheck {
    let proxy = proxy_here();
    // No proxy is a complete answer, not a gap — and it is the answer on every deployment that is
    // not inside an sbx sandbox, which is most of them.
    let Some(proxy) = proxy else {
        return proxy_injection_line(ProxyCredential::Absent, fleet);
    };
    let pinned = std::env::var("SKEIN_PROXY_PROBE_URL")
        .ok()
        .filter(|value| !value.is_empty());
    match pinned {
        Some(target) => proxy_injection_line(probe_proxy_injection_at(&proxy, &target), fleet),
        None if crate::util::in_test() => HealthCheck::unknown("not asked from a test"),
        None => proxy_injection_line(probe_proxy_injection_at(&proxy, PROBE_TARGET), fleet),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::testkit::*;

    /// **A fleet that is not an sbx sandbox is given no `sbx` command by any Health line**
    /// (SKEIN-2079): GitHub out of reach, a token to renew, a proxy that adds a credential, and no
    /// memory ceiling, whose fix destroys the fleet only in an sbx sandbox.
    ///
    /// What would make it fail: any of the four written for sbx alone.
    #[test]
    fn health_gives_an_incus_or_vm_fleet_no_sbx_command() {
        let _env = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        for way in ["incus", "vm", "sbx"] {
            let marks = crate::testutil::tempdir();
            crate::testutil::mark_way(&marks, way);
            env.set("SKEIN_LXC_PROBE_ROOT", &marks);
            let blocked = github_reach_line(GithubReach::Unreached, "a-fleet");
            let injected =
                proxy_injection_line(ProxyCredential::Injected { ceiling: 5000 }, "a-fleet");
            let memory = crate::health::report::no_memory_ceiling();
            let renew =
                crate::health::token::renew_recipe(crate::gitgate::GhToken::Environment, "a-fleet");
            assert!(blocked.is_fault() && injected.is_fault() && memory.is_fault());
            assert_eq!(memory.destructive, way == "sbx", "{way}");
            for said in [
                format!("{} {}", blocked.detail, blocked.fix),
                injected.fix,
                renew,
            ] {
                assert_eq!(said.contains("sbx"), way == "sbx", "{way}: {said}");
            }
            assert_eq!(memory.fix.contains("rebuild"), way == "sbx", "{way}");
        }
    }

    /// **The blocked-egress message, and the rule that a 401/403 is not a block (SKEIN-548).** The
    /// user-visible half: only a genuine failure to reach GitHub prints the `sbx policy allow
    /// network` hint, and it carries the real fleet name. An auth answer clears the line.
    ///
    /// Counterfactual: if [`github_reach_line`] emitted the hint for `Reachable`, or dropped the
    /// fleet name, or left the fix empty for a block, an assertion here fails. Proven by sabotage —
    /// swapping the two arms made `the fleet name` / `is not a fault` fire.
    #[test]
    fn the_policy_hint_is_only_for_a_real_block() {
        let blocked = github_reach_line(GithubReach::Blocked, "skein-fleet-xyz");
        assert!(blocked.is_fault(), "a blocked GitHub must read as a fault");
        assert!(
            blocked
                .detail
                .contains("blocked by the sandbox's network policy"),
            "the diagnosis lost its wording: {}",
            blocked.detail
        );
        assert!(
            blocked.fix.contains(
                "sbx policy allow network --sandbox skein-fleet-xyz github.com,api.github.com"
            ),
            "the fix must be the exact copyable command with the real fleet name: {}",
            blocked.fix
        );
        // Whose command it is, and where it runs (SKEIN-1707): the shim's wording, not a bare
        // "on your host run" that an agent reading health could try inside the sandbox.
        assert!(
            blocked
                .fix
                .contains("a command for the owner to run on their host:  sbx policy allow"),
            "the fix must say plainly that the command is the owner's, run on their host: {}",
            blocked.fix
        );

        let reachable = github_reach_line(GithubReach::Reachable, "skein-fleet-xyz");
        assert!(
            !reachable.is_fault(),
            "a reachable GitHub is not a fault, so nothing here should mention a firewall: {} / {}",
            reachable.detail,
            reachable.fix
        );
        assert!(
            !reachable.detail.contains("blocked") && !reachable.fix.contains("sbx policy"),
            "a 401/403 answer must NOT print the policy hint: {} / {}",
            reachable.detail,
            reachable.fix
        );
    }

    /// **GitHub that did not answer is not called a wall**: what is said is that it cannot be
    /// reached, the network first and the policy, with its command, second.
    ///
    /// What would make it fail: one line for both, or the policy's command gone from this one.
    #[test]
    fn a_github_that_did_not_answer_is_not_said_to_be_blocked() {
        let _env = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        let marks = crate::testutil::tempdir();
        crate::testutil::mark_way(&marks, "sbx");
        env.set("SKEIN_LXC_PROBE_ROOT", &marks);
        let said = github_reach_line(GithubReach::Unreached, "a-fleet");
        assert!(said.is_fault());
        let all = format!("{} {}", said.detail, said.fix);
        assert!(all.contains("cannot be reached"), "{all}");
        assert!(
            !all.contains("a wall") && !all.contains("is blocked"),
            "{all}"
        );
        let network = said.fix.find("whether the host itself reaches").unwrap();
        let policy = said.fix.find("sbx policy allow network --sandbox a-fleet");
        assert!(policy.is_some_and(|at| at > network), "{}", said.fix);
    }

    /// **A connection that fails is the sandbox's wall only when the sandbox's proxy gets through, or
    /// is what refuses**; a proxy that got nowhere either is a network that is down.
    ///
    /// What would make it fail: any failed connection read as a block; the proxy's own 5xx for a
    /// host it could not reach read as GitHub's answer; or the proxy not asked.
    #[test]
    fn a_failed_connection_is_a_wall_only_when_the_proxy_shows_it() {
        if !crate::github::have_curl() {
            return crate::testutil::skip(
                "no curl, and the reachability probe under test is a wrapper around it",
            );
        }
        for (answer, want) in [
            ("401 Unauthorized", GithubReach::Blocked),
            ("502 Bad Gateway", GithubReach::Unreached),
        ] {
            let (port, handle) =
                fake_proxy(format!("HTTP/1.1 {answer}\r\nContent-Length: 0\r\n\r\n"));
            let proxy = format!("http://127.0.0.1:{port}");
            let seen = probe_github_reach_at("http://127.0.0.1:1/", Some(&proxy));
            finish_responder(port, handle);
            assert_eq!(seen, want, "the proxy answered {answer}");
        }
        let (port, handle) =
            fake_proxy("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n".to_string());
        let proxy = format!("http://127.0.0.1:{port}");
        let seen = probe_github_reach_at("https://127.0.0.1:1/", Some(&proxy));
        finish_responder(port, handle);
        assert_eq!(seen, GithubReach::Blocked, "the proxy refused the tunnel");
    }

    /// **The probe tells a connect failure apart from an HTTP answer, by sabotage of the surface it
    /// runs against.** A listener that answers 401 is [`GithubReach::Reachable`]; a dead port is
    /// [`GithubReach::Unreached`]. The counterfactual is real: if `probe_github_reach_at` treated any
    /// non-200 as no answer, the 401 case would flip; if it treated a refused connection as reachable,
    /// the dead-port case would. Both were watched to fail before this was trusted.
    #[test]
    fn a_401_is_reachable_and_a_dead_port_is_not() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        // Skip rather than fail where the harness has no curl — the same rule the rest of the file
        // holds; the probe is a wrapper around it. Through `testutil::skip` and not a bare `return`
        // so a run that asked for no skips refuses instead of passing in silence (SKEIN-790).
        if !crate::github::have_curl() {
            return crate::testutil::skip(
                "no curl, and the reachability probe under test is a wrapper around it",
            );
        }
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a loopback listener");
        let port = listener.local_addr().unwrap().port();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = ready_tx.send(());
            if let Ok((mut sock, _)) = listener.accept() {
                let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf);
                let _ = sock.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
                let _ = sock.flush();
            }
        });
        // Confirmed accepting before the probe starts, for the same reason `fake_proxy` in this
        // module is (SKEIN-1024): `probe_github_reach_at` carries its own fixed wall-clock budget
        // (`-m 5`), and a brand-new thread racing that budget for its first scheduler slot is a
        // guess about the box's load, not a fact this test controls.
        wait_until_accepting(ready_rx);
        let reachable = probe_github_reach_at(&format!("http://127.0.0.1:{port}/"), None);
        // `finish_responder` rather than a bare `.join()`: the responder blocks in `accept()`, so a
        // probe that never reached it would hang the test forever (SKEIN-1027).
        finish_responder(port, handle);
        assert_eq!(
            reachable,
            GithubReach::Reachable,
            "an HTTP 401 is GitHub answering — reachable, not blocked"
        );

        // Port 1 on loopback refuses immediately: a connection that cannot be made at all.
        let dead = probe_github_reach_at("http://127.0.0.1:1/", None);
        assert_eq!(
            dead,
            GithubReach::Unreached,
            "a refused connection is no answer, and by itself no block"
        );
    }

    /// **A proxy that accepts what cannot be valid is the fault; everything else is not
    /// (SKEIN-548).** The user-visible half of the detection the owner asked for: a red line only
    /// when a credential was substituted, and the recipe that clears it names the real sandbox,
    /// because `sbx secret set` without `--sandbox <name>` writes the GLOBAL secret and would widen
    /// the very thing it was run to narrow.
    ///
    /// **The concrete change that makes this fail, named before it was written:** swapping the
    /// `Injected` and `Untouched` arms of [`proxy_injection_line`]. Planted, and
    /// `an accepted garbage credential is the fault` failed. Dropping `{fleet}` from the recipe
    /// fails `the recipe must name the sandbox`; making `Absent` unsatisfied fails
    /// `no proxy is not a fault`.
    #[test]
    fn only_an_accepted_garbage_credential_reads_as_injection() {
        // The way the fleet runs is read from the machine, and the recipe is that way's.
        let _env = crate::testutil::env_lock();
        let mut env = crate::testutil::env_pins();
        let marks = crate::testutil::tempdir();
        crate::testutil::mark_way(&marks, "sbx");
        env.set("SKEIN_LXC_PROBE_ROOT", &marks);
        let injected =
            proxy_injection_line(ProxyCredential::Injected { ceiling: 5000 }, "thing-fleet");
        assert!(
            injected.is_fault(),
            "an accepted garbage credential is the fault this check exists for: {}",
            injected.detail
        );
        assert!(
            injected.detail.contains("5000") && injected.detail.contains("60"),
            "the diagnosis shows both ceilings, because the gap between them IS the evidence: {}",
            injected.detail
        );
        assert!(
            injected.detail.contains("answers GitHub as the account"),
            "the diagnosis lost its wording: {}",
            injected.detail
        );
        assert!(
            injected
                .fix
                .contains("sbx secret set github --sandbox thing-fleet"),
            "the recipe must name the sandbox, or it writes the global secret: {}",
            injected.fix
        );

        let untouched = proxy_injection_line(ProxyCredential::Untouched, "thing-fleet");
        assert!(
            !untouched.is_fault(),
            "a refused garbage credential is the proxy behaving: {}",
            untouched.detail
        );
        assert!(
            untouched.fix.is_empty(),
            "nothing to fix means no recipe: {}",
            untouched.fix
        );

        let absent = proxy_injection_line(ProxyCredential::Absent, "thing-fleet");
        assert!(
            !absent.is_fault(),
            "no proxy is not a fault — it is most deployments: {}",
            absent.detail
        );

        let unsure = proxy_injection_line(
            ProxyCredential::Unanswered("the probe was answered 403".to_string()),
            "thing-fleet",
        );
        assert_eq!(
            unsure.level,
            Level::Unknown,
            "a reading that is neither an acceptance nor a refusal must not be a fault, and must \
             not be a pass: {}",
            unsure.detail
        );
        assert!(
            unsure.detail.contains("403"),
            "an unknown says what it saw, or nobody can act on it: {}",
            unsure.detail
        );
    }

    /// **An acceptance is an injection only when somebody was authenticated for it**, against a
    /// real proxy socket. A property of the mechanism rather than of a string: curl is given `-x`
    /// and the listener answers as the proxy would, headers and all.
    ///
    /// The third case is the one worth having. An anonymous `200` — the shape sbx v0.43.0's
    /// credential-stripping produces — must NOT read as an injection, and a status-only probe
    /// cannot tell it from one. That is the false positive SKEIN-913 is about: a check that goes
    /// red for a reason the reader can see is not theirs is a check they learn to read past.
    ///
    /// **The concrete changes that make this fail, named before it was written:** returning
    /// `Untouched` from the authenticated arm of [`probe_proxy_injection_at`] — planted, and
    /// `an authenticated 200 is a substituted credential` failed; and dropping the
    /// `ceiling > ANONYMOUS_CEILING` guard so any `200` is an injection — planted, and
    /// `an anonymous 200 added no credential` failed.
    #[test]
    fn only_an_authenticated_acceptance_through_the_proxy_is_injection() {
        if !crate::github::have_curl() {
            return crate::testutil::skip(
                "no curl, and the injection probe under test is a wrapper around it",
            );
        }
        // Authenticated: GitHub's ceiling for a credential it recognised, far above the anonymous
        // one. SKEIN-927 recorded exactly this on the day injection was live.
        let (port, served) =
            fake_proxy("HTTP/1.1 200 OK\r\nx-ratelimit-limit: 5000\r\nContent-Length: 0\r\n\r\n");
        let injected =
            probe_proxy_injection_at(&format!("http://127.0.0.1:{port}"), PROBE_TARGET_FOR_TESTS);
        let _ = finish_responder(port, served);
        assert_eq!(
            injected,
            ProxyCredential::Injected { ceiling: 5000 },
            "an authenticated 200 is a substituted credential: the one that was sent cannot be \
             valid, so somebody else's was"
        );

        // Anonymous: accepted, and nobody was authenticated for it. A credential was dropped on the
        // way, not added — the opposite of what this check reports.
        let (port, served) = fake_proxy(format!(
            "HTTP/1.1 200 OK\r\nx-ratelimit-limit: {ANONYMOUS_CEILING}\r\nContent-Length: 0\r\n\r\n"
        ));
        let stripped =
            probe_proxy_injection_at(&format!("http://127.0.0.1:{port}"), PROBE_TARGET_FOR_TESTS);
        let _ = finish_responder(port, served);
        assert_eq!(
            stripped,
            ProxyCredential::Untouched,
            "an anonymous 200 added no credential, and must not paint the banner red"
        );

        let (port, served) = fake_proxy("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
        let untouched =
            probe_proxy_injection_at(&format!("http://127.0.0.1:{port}"), PROBE_TARGET_FOR_TESTS);
        let _ = finish_responder(port, served);
        assert_eq!(
            untouched,
            ProxyCredential::Untouched,
            "a 401 is the probe's own credential arriving as sent"
        );

        // Port 1 on loopback refuses immediately: no proxy answered at all.
        let blind = probe_proxy_injection_at("http://127.0.0.1:1", PROBE_TARGET_FOR_TESTS);
        assert!(
            matches!(blind, ProxyCredential::Unanswered(_)),
            "a proxy that cannot be reached answers nothing, which is not a pass and not a fault: \
             {blind:?}"
        );
    }

    /// **The probe sends a credential that cannot be anybody's, and sends it to the proxy.**
    ///
    /// This is the security assertion of the pair, and it is about what leaves the machine rather
    /// than about what comes back. It reads the bytes the probe actually put on the socket and
    /// requires that the only `Authorization` on them is [`PROBE_CREDENTIAL`], which is prefixed
    /// `skein-test-` so that it cannot be mistaken for — or used as — a real one.
    ///
    /// **The concrete change that makes this fail, named before it was written:** dropping the
    /// `skein-test-` prefix from [`PROBE_CREDENTIAL`]. Planted, and
    /// `the probe's credential must be unmistakably not a credential` failed. Sending the request
    /// direct instead of through the proxy fails `the probe must go THROUGH the proxy`.
    #[test]
    fn the_probe_puts_nothing_but_a_marked_non_credential_on_the_wire() {
        if !crate::github::have_curl() {
            return crate::testutil::skip("no curl, and this reads what curl put on the socket");
        }
        assert!(
            PROBE_CREDENTIAL.starts_with("skein-test-"),
            "the probe's credential must be unmistakably not a credential: {PROBE_CREDENTIAL}"
        );
        let (port, served) = fake_proxy("HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
        let _ =
            probe_proxy_injection_at(&format!("http://127.0.0.1:{port}"), PROBE_TARGET_FOR_TESTS);
        let request = finish_responder(port, served);
        // First, because it is the one an empty request answers: a probe that reached the proxy at
        // all is the precondition for anything the bytes say about what it sent.
        assert!(
            request.starts_with(&format!("GET {PROBE_TARGET_FOR_TESTS} ")),
            "the probe must go THROUGH the proxy — an absolute-form request line is what a proxy \
             is asked, and a direct one would answer a different question: {request:?}"
        );
        let authorizations: Vec<&str> = request
            .lines()
            .filter(|line| line.to_ascii_lowercase().starts_with("authorization:"))
            .collect();
        assert_eq!(
            authorizations,
            vec![format!("Authorization: Bearer {PROBE_CREDENTIAL}").as_str()],
            "exactly one Authorization, and it is the marked non-credential: {request:?}"
        );
    }

    /// A target the tests can reach a loopback listener with. `http`, because a proxy is asked for
    /// an absolute-form `GET` rather than a `CONNECT` — which is exactly the request shape under
    /// test — and a host that can never resolve, so a test that lost its `-x` fails instead of
    /// reaching out.
    const PROBE_TARGET_FOR_TESTS: &str = "http://api.github.invalid/rate_limit";

    /// Ends a single-shot responder thread with **no wall clock at all**.
    ///
    /// **No timer, on purpose (SKEIN-1024).** A deadline counted from when the responder thread
    /// starts races the probe it protects, because the probe can be slow to even *begin* — a `curl`
    /// slow to fork under load, a wait on `env_lock` — for reasons unrelated to whether the
    /// responder is listening: the timer fires first, the responder accepts the timer's empty
    /// connection, and the real probe is refused. A timer on a detached thread is worse, since
    /// `drop` does not stop a thread: it fires after the test is over, when the ephemeral port can
    /// belong to a later test's fake server, and steals that server's one accept.
    ///
    /// There is nothing to guess at here: a production probe already bounds itself (`curl -m`), so
    /// by the time it returns to its caller it has either gotten an answer or given up for good.
    /// One connection from THIS thread, now — synchronously, the instant our own test code gets
    /// here, never on a timer and never from a detached thread — either unblocks a responder still
    /// waiting (the probe never reached it, or gave up before the responder was scheduled), or is
    /// refused against a socket nothing is listening on any more, because the real connection
    /// already arrived and the responder has already returned and dropped the listener. Either way
    /// at most one connection is EVER accepted — the real one or this one, never both — because the
    /// responder calls `accept()` exactly once, and never after this function returns, because
    /// nothing here runs on a delay.
    fn finish_responder<T>(port: u16, handle: std::thread::JoinHandle<T>) -> T {
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        handle.join().expect("the fake server's thread panicked")
    }

    /// A listener that answers one request as a proxy would, and hands the request back.
    ///
    /// A plain blocking `accept()`, with no deadline of its own: the sabotage this exists to catch
    /// — taking `-x` off the probe, so it never reaches the proxy at all — cannot make this HANG,
    /// because [`finish_responder`] unblocks it deterministically the instant the probe (which
    /// bounds itself) returns, whether or not a real connection ever arrived.
    fn fake_proxy(answer: impl Into<String>) -> (u16, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let answer = answer.into();
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind a loopback listener");
        let port = listener.local_addr().unwrap().port();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = ready_tx.send(());
            let mut seen = String::new();
            if let Ok((mut sock, _)) = listener.accept() {
                let _ = sock.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                if let Ok(read) = sock.read(&mut buf) {
                    seen = String::from_utf8_lossy(&buf[..read]).to_string();
                }
                let _ = sock.write_all(answer.as_bytes());
                let _ = sock.flush();
            }
            seen
        });
        wait_until_accepting(ready_rx);
        (port, handle)
    }
}

// ---------- the GitHub broker (SKEIN-2002) ----------

/// **The GitHub broker the server started, when it does not answer**, for the `github reach` line.
///
/// `None` when no broker was started, or the one started answers. A box whose switch is on holds
/// placeholders and goes to GitHub through it (`ghbroker::on_for`), so a broker that does not
/// answer is every such box's git and `gh` failing at once, and this is where that is said.
/// Asked of the broker's port the way a box asks it, so a doorway holding the port with no server
/// behind it reads as not answering ([`crate::ghbroker::answers`]).
pub(crate) fn gh_broker_line(home: &Path) -> Option<HealthCheck> {
    let at = crate::ghbroker::configured(home)?;
    if crate::ghbroker::answers(at, std::time::Duration::from_secs(2)) {
        return None;
    }
    Some(HealthCheck::unsatisfied(
        format!("the GitHub broker is not answering on port {}", at.port),
        "skein-server starts it, so its log (server.log in skein's home) says why it stopped or did \
         not start; restarting the fleet's server starts it again on the same port",
        "git and gh calls to GitHub fail in every box set to go through the broker, because such a \
         box holds only placeholders and the broker is what swaps in its token",
    ))
}

#[cfg(test)]
mod gh_broker_tests {
    use super::*;

    /// **A broker the fleet started and that does not answer is a fault on the `github reach`
    /// line; one that answers, or none started, is nothing.** The not-answering port is held open
    /// and never served, as the doorway holds it while no server is behind it, so a check that only
    /// connected would call it answering. Fails if [`gh_broker_line`] goes by the connection, or by
    /// the listen file alone.
    #[test]
    fn a_started_broker_that_does_not_answer_is_said_and_one_that_answers_is_not() {
        let home = crate::testutil::tempdir();
        assert!(gh_broker_line(&home).is_none(), "no broker was started");

        let listen = crate::ghbroker::listen_path(&home);
        std::fs::create_dir_all(listen.parent().unwrap()).unwrap();
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        std::fs::write(&listen, format!("{port} 1\n")).unwrap();
        let line =
            gh_broker_line(&home).expect("a held port with nobody serving it answers nothing");
        assert!(line.is_fault(), "{line:?}");
        assert!(line.detail.contains(&port.to_string()), "{}", line.detail);

        let serving = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = serving.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut c, _)) = serving.accept() {
                let mut buf = [0u8; 256];
                let _ = c.read(&mut buf);
                let _ = c.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n");
            }
        });
        std::fs::write(&listen, format!("{port} 1\n")).unwrap();
        assert!(
            gh_broker_line(&home).is_none(),
            "a broker that answers was said to be down"
        );
        drop(held);
    }
}
