//! **How a box reaches GitHub, set up as it starts** (SKEIN-1518, slice 9 step 4): the route its
//! requests take ([`route`]), and git's own configuration in the box's home ([`gitconfig`]). Run by
//! `skein box-start --bwrap`, at fleet scope, before bwrap. The `gh` and `git` commands a box is
//! given in place of the sandbox's are `fleet::boxstart::command_binds`'s.
//!
//! Every box once held the same `GH_TOKEN`, a user token reaching every repository the account
//! reaches, read and write, and a forwarded ssh-agent signing for the same. Now write is a
//! per-repository token skein places in the box's host state, `git-credential-skein` picks between
//! the placed tokens by the repository git asks about (`src/gitgate/`), and none of what the
//! sandbox holds for the whole account is handed on: `GH_TOKEN` and `SSH_AUTH_SOCK` are removed
//! from the box's environment (`place::BOX_START_REMOVES`), nothing is exported in their place, and
//! the agent's socket has a file over it.
//!
//! **Why nothing replaces `GH_TOKEN`** (SKEIN-1332, the owner's decision). An export is a snapshot:
//! every shell and agent in the box descends from one tmux server, and a crossing copies that
//! server's environment, so a key forgotten or replaced in Settings would go on working from
//! `$GH_TOKEN` until the box restarted. git and `gh` read the placed files on every call.
//!
//! **Why the credential is not enough on its own** (SKEIN-548). The sandbox routes HTTP through a
//! proxy at `$HTTPS_PROXY` that may terminate TLS for GitHub's hosts and put the account's
//! credential on every request, whatever the box presented. Whether it does is the substrate's
//! choice and has gone both ways, so nothing here records today's answer: `docs/threat-model.md`
//! ("GitHub through the sandbox proxy") and the hourly `proxy_injection` check
//! (`src/health/reach.rs`) do. So a box goes to GitHub direct, past that proxy, and presents its
//! own token, which GitHub bounds. **It is not a hard boundary**: a process that sets
//! `$HTTPS_PROXY` and clears `$NO_PROXY` again goes back through the proxy. It narrows the normal
//! path; the substrate's egress policy (SKEIN-926) is what turns intent away.
//!
//! **Every box, with no opt-out** (SKEIN-1643, the owner's decision of 2026-12-10). A box whose
//! repository has no GitHub identity is given no token at all, and nothing here hands it the
//! account's instead.

use std::path::{Path, PathBuf};

use super::binds;
use super::boxstart::{
    default_mode, hold, is, lstat_at, read_regular_stat, uid, unlink_at, write_new, Held,
};

/// GitHub's hosts, named in `NO_PROXY` for a box that goes to them direct: the ones the sandbox's
/// proxy has terminated TLS for before. git honours the list through libcurl, `gh` through Go.
const DIRECT: &str =
    "api.github.com,github.com,raw.githubusercontent.com,gist.github.com,copilot.github.com";

/// What skein sets on a start whose box goes through the GitHub broker (`BoxSpec::gh_broker`): its
/// port, and its directory, outside every box. Read here and removed; no box holds either.
pub const BROKER_AT: &str = "SKEIN_GH_BROKER_AT";
pub const BROKER_DIR: &str = "SKEIN_GH_BROKER_DIR";

/// The bundle a box behind the broker trusts, in its host state: the roots it was given and the
/// broker's CA.
const BUNDLE: &str = "ghbroker-bundle.pem";
/// The extra CAs node is given beside its own roots: the one it inherited and the broker's.
const NODE_CA: &str = "ghbroker-ca.pem";

/// What [`route`] decides from.
pub struct RouteOf<'a> {
    pub box_name: &'a str,
    /// The box's host state directory, as the box names it, and held.
    pub state: &'a str,
    pub state_at: &'a Held,
    /// The broker's port and directory, when skein named one.
    pub broker: Option<(&'a str, &'a str)>,
    /// A name in the environment the box starts from.
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

/// The names [`route`] sets for the box, with their values.
pub type Env = Vec<(&'static str, String)>;

/// **Which way this box goes to GitHub: through skein's broker, or direct**, answered as the names
/// the box's environment is given, and recorded in `ghbroker.route` in its host state.
///
/// Through the broker (SKEIN-2002, `src/ghbroker/`) when skein named one, and the box's key and the
/// broker's CA could be given to it. The box's token files then hold placeholders, every HTTPS
/// connection goes to the broker, and it swaps a placeholder back for its token on GitHub's hosts.
/// So GitHub must not be direct, and every GitHub host whatever started the box left in `NO_PROXY`
/// is taken out: a placeholder sent straight to GitHub is refused. The broker knows the box by the
/// key in `HTTPS_PROXY`'s user part, which git, curl, `gh`, python and node each send as
/// `Proxy-Authorization: Basic` (measured 2026-12-21), node only with `NODE_USE_ENV_PROXY=1`.
///
/// The box trusts the broker's CA through two files in its state, and nothing outside the box
/// trusts it. [`BUNDLE`] is the roots the box was given (the `SSL_CERT_FILE` it inherited, else the
/// system's) and that CA, for git, curl, OpenSSL, Go and python; [`NODE_CA`] is the extra CA it
/// inherited and that one, for node. The inherited ones are kept because every other host is a
/// tunnel the broker chains through the sandbox's proxy, and what that signs must still verify.
///
/// Direct otherwise, with [`DIRECT`] in `NO_PROXY` and `no_proxy`. A broker that was named and could
/// not be given is said through `tell`.
///
/// **The word in `ghbroker.route` is what skein goes by before it places a placeholder**
/// (SKEIN-2024, `ghbroker::routed`): one is worth something only behind the broker, and a box
/// started direct, its switch turned on afterwards, must go on being given its tokens. Every start
/// says, and the word of the one before, or skein's `expect-…` from before this one, is removed
/// first, so it never stands for a start that could not write its own.
pub fn route(of: &RouteOf, tell: &mut dyn FnMut(&str)) -> Env {
    let mut env: Env = Vec::new();
    // The box's tokens, in its host state, which a covered box reads and cannot write. Made here
    // when skein has not placed one yet, so the box's git finds a directory and not an error.
    let tokens = crate::state::access::tokens_dir(Path::new(of.state));
    if let Some(name) = tokens.file_name().and_then(|n| n.to_str()) {
        if let Ok(held) = hold(of.state_at, name, Some(0o700), of.box_name) {
            held.set_mode(0o700);
        }
    }
    env.push(("SKEIN_GIT_TOKENS", tokens.to_string_lossy().into_owned()));

    let given = |name: &str| (of.env)(name).unwrap_or_default();
    let brokered =
        of.broker.and_then(
            |(port, dir)| match through_broker(of, port, Path::new(dir)) {
                Some(set) => Some(set),
                None => {
                    tell(&format!(
                    "skein: {} goes to GitHub directly, with its own token: the fleet started a \
                     GitHub broker, but its key or CA could not be given to this box",
                    of.box_name
                ));
                    None
                }
            },
        );
    let said = if brokered.is_some() {
        "broker\n"
    } else {
        "direct\n"
    };
    unlink_at(of.state_at, crate::state::boxes::GH_BROKER_ROUTE);
    // One that cannot be written reads as direct (`ghbroker::routed`), and the box is then placed
    // its tokens, which work on either route.
    let _ = write_new(
        of.state_at,
        crate::state::boxes::GH_BROKER_ROUTE,
        said.as_bytes(),
        default_mode(),
        None,
    );
    let hosts: fn(&str) -> String = match brokered {
        Some(_) => without_github,
        None => with_github,
    };
    for name in ["no_proxy", "NO_PROXY"] {
        env.push((name, hosts(&given(name))));
    }
    env.extend(brokered.unwrap_or_default());
    env
}

/// The names a box behind the broker at `port` is given, with its two CA files written, or `None`
/// when its key, the broker's CA or either file could not be had.
fn through_broker(of: &RouteOf, port: &str, dir: &Path) -> Option<Env> {
    let name = crate::util::Name::new(of.box_name)?;
    let key = crate::ghbroker::book::key_of(dir, &name)?;
    let ca = std::fs::read(crate::ghbroker::ca::cert_path(dir)).ok()?;
    if ca.is_empty() {
        return None;
    }
    let non_empty = |at: &String| std::fs::metadata(at).is_ok_and(|m| m.is_file() && m.len() > 0);
    let roots = (of.env)("SSL_CERT_FILE")
        .into_iter()
        .chain(
            [
                "/etc/ssl/certs/ca-certificates.crt",
                "/etc/pki/tls/certs/ca-bundle.crt",
                "/etc/ssl/cert.pem",
            ]
            .map(String::from),
        )
        .find(non_empty);
    let extra = (of.env)("NODE_EXTRA_CA_CERTS").filter(non_empty);
    for (file, from) in [(NODE_CA, extra), (BUNDLE, roots)] {
        let mut body = match from {
            Some(at) => std::fs::read(at).ok()?,
            None => Vec::new(),
        };
        body.extend_from_slice(&ca);
        write_new(of.state_at, file, &body, 0o644, None).ok()?;
    }
    let proxy = format!("http://{}:{}@127.0.0.1:{port}", of.box_name, key.expose());
    let bundle = format!("{}/{BUNDLE}", of.state);
    let mut env: Env = vec![("HTTPS_PROXY", proxy.clone()), ("https_proxy", proxy)];
    env.extend(
        [
            "GIT_SSL_CAINFO",
            "SSL_CERT_FILE",
            "CURL_CA_BUNDLE",
            "REQUESTS_CA_BUNDLE",
        ]
        .map(|n| (n, bundle.clone())),
    );
    env.push(("NODE_EXTRA_CA_CERTS", format!("{}/{NODE_CA}", of.state)));
    env.push(("NODE_USE_ENV_PROXY", "1".into()));
    Some(env)
}

/// A `NO_PROXY` list with no GitHub host in it.
fn without_github(list: &str) -> String {
    list.split(',')
        .filter(|h| {
            !(h.is_empty()
                || *h == "github.com"
                || h.ends_with(".github.com")
                || h.ends_with("githubusercontent.com"))
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// A `NO_PROXY` list with [`DIRECT`] in it, once.
fn with_github(list: &str) -> String {
    if list.split(',').any(|h| h == "github.com") {
        list.to_string()
    } else if list.is_empty() {
        DIRECT.to_string()
    } else {
        format!("{list},{DIRECT}")
    }
}

/// What [`gitconfig`] edits, and with what.
pub struct GitconfigOf<'a> {
    pub box_name: &'a str,
    /// The box's home, held.
    pub home_at: &'a Held,
    /// The sandbox's home, whose `~/.gitconfig` a box's copy starts from.
    pub sandbox_home: &'a Path,
    /// The credential helper every box's git asks (`fleet::git_credential_helper_path`).
    pub helper: &'a str,
    /// The `PATH` git is looked for on.
    pub path: &'a str,
}

/// **The credential helper, wired into the box's own `~/.gitconfig`.** `useHttpPath` is what makes
/// an answer per repository possible at all: without it git sends only the host. The two
/// `insteadOf`s rewrite a GitHub SSH address onto HTTPS, because a checkout cloned before skein
/// spoke only HTTPS has `git@github.com:…` as its origin and skein does not re-point box origins
/// (docs/decisions/https-only.md). Fleet-side git sets the same pair (`repos::fleetgit`).
///
/// A link at the name that stays inside the box's own home is a dotfiles setup and is honoured: the
/// file it leads to is the one edited, through its own directory, held. A link that leads anywhere
/// else is replaced by a file of the box's own, started from the sandbox's `~/.gitconfig`, and
/// `tell` says so.
///
/// Edited as a copy in a directory of skein's own, then renamed over the name (SKEIN-1255,
/// SKEIN-1287): `git config --file` reopens its path on every call and follows a link there, so a
/// file edited in place is one the box could swap for a link between two of them. Nothing here stops
/// a start: with no git or no helper there is nothing to wire, and a file that could not be read,
/// edited or written is the one the box keeps, which `tell` says.
pub fn gitconfig(of: &GitconfigOf, tell: &mut dyn FnMut(&str)) {
    if !is_executable(Path::new(of.helper)) || binds::on_path(of.path, "git").is_none() {
        return;
    }
    const NAME: &str = ".gitconfig";
    let leave = |tell: &mut dyn FnMut(&str), why: &str| {
        tell(&format!(
            "skein: {}'s {why} — it is left exactly as it is, so git in the box may ask for a \
             password, or fail, where it should use the box's own GitHub access",
            of.box_name
        ))
    };
    const UNREADABLE: &str = "~/.gitconfig is there but could not be read as a file";
    let linked = match lstat_at(of.home_at.raw(), NAME) {
        Ok(st) => is(&st, libc::S_IFLNK),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return leave(tell, UNREADABLE),
    };
    let inside = match linked.then(|| leads_to(of, NAME)) {
        None => None,
        Some(Leads::Inside(dir, name)) => Some((dir, name)),
        Some(Leads::Out) => None,
        Some(Leads::Unusable) => return leave(tell, UNREADABLE),
    };
    let replaced = linked && inside.is_none();
    let (dir, name) = match &inside {
        Some((dir, name)) => (dir.as_ref().unwrap_or(of.home_at), name.as_str()),
        None => (of.home_at, NAME),
    };
    // Only a file that is not there starts empty. One that is there and could not be read holds
    // something of the person's, and a file of skein's settings alone in its place would lose it.
    let (body, mode) =
        if replaced {
            match std::fs::read(of.sandbox_home.join(NAME)) {
                Ok(body) => (body, default_mode()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Vec::new(), default_mode()),
                Err(_) => return leave(
                    tell,
                    "~/.gitconfig is a link to something outside its own home, and the sandbox's \
                     ~/.gitconfig, which would replace it, could not be read",
                ),
            }
        } else {
            match read_regular_stat(dir, name) {
                Ok(Some((body, st))) => (body, st.st_mode & 0o7777),
                Ok(None) => (Vec::new(), default_mode()),
                Err(_) => return leave(tell, UNREADABLE),
            }
        };
    let Some(edited) = edited(&body, of.helper) else {
        return leave(
            tell,
            "~/.gitconfig could not be given skein's settings: git refused to edit it",
        );
    };
    match write_new(dir, name, &edited, mode, None) {
        Ok(()) if replaced => tell(&format!(
            "skein: {}'s ~/.gitconfig is a link to something outside its own home; it is replaced \
             by a file of its own, started from the sandbox's ~/.gitconfig",
            of.box_name
        )),
        Ok(()) => {}
        Err(_) => leave(
            tell,
            "~/.gitconfig could not be written with skein's settings",
        ),
    }
}

pub(super) fn is_executable(at: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(at).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Where a link in the box's home leads.
enum Leads {
    /// To a regular file of this uid's inside the same home: its directory, held from the home down
    /// with no link followed (`None` is the home itself), and its name there.
    Inside(Option<Held>, String),
    /// Out of the home, or nowhere.
    Out,
    /// To something in the home that is not a file skein can edit, or it could not be asked.
    Unusable,
}

fn leads_to(of: &GitconfigOf, name: &str) -> Leads {
    let home = PathBuf::from(format!("/proc/self/fd/{}", of.home_at.raw()));
    let target = match std::fs::canonicalize(home.join(name)) {
        Ok(target) => target,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Leads::Out,
        Err(_) => return Leads::Unusable,
    };
    let Ok(real) = std::fs::read_link(&home) else {
        return Leads::Unusable;
    };
    let Ok(inside) = target.strip_prefix(&real) else {
        return Leads::Out;
    };
    held_down(of, inside).map_or(Leads::Unusable, |(dir, file)| Leads::Inside(dir, file))
}

/// The regular file of this uid's at `inside`, under the box's home: its directory and its name.
fn held_down(of: &GitconfigOf, inside: &Path) -> Option<(Option<Held>, String)> {
    let mut parts: Vec<&str> = inside.iter().map(|c| c.to_str()).collect::<Option<_>>()?;
    let file = parts.pop()?.to_string();
    let mut dir: Option<Held> = None;
    for part in parts {
        let next = hold(dir.as_ref().unwrap_or(of.home_at), part, None, of.box_name).ok()?;
        dir = Some(next);
    }
    let st = lstat_at(dir.as_ref().unwrap_or(of.home_at).raw(), &file).ok()?;
    (is(&st, libc::S_IFREG) && st.st_uid == uid()).then_some((dir, file))
}

/// `body` with the helper, `useHttpPath` and the two rewrites set by git itself, in a private
/// directory. `None` when there is nowhere to edit it, or git refuses: a file it cannot parse.
fn edited(body: &[u8], helper: &str) -> Option<Vec<u8>> {
    use std::os::unix::fs::DirBuilderExt;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let work = std::env::temp_dir().join(format!("skein-gitconfig-{}-{now}", std::process::id()));
    // Made, never adopted: something already at the name is a refusal.
    std::fs::DirBuilder::new().mode(0o700).create(&work).ok()?;
    // state-paths: a copy in a directory made for this edit, not one of the home's
    let file = work.join("gitconfig");
    let rewrite = "url.https://github.com/.insteadOf";
    let done = std::fs::write(&file, body).ok().and_then(|()| {
        for words in [
            ["credential.useHttpPath", "true"].as_slice(),
            &["credential.helper", helper],
            // Cleared, then added, because `insteadOf` is multi-valued: set twice, the second would
            // replace the first, and added on every start it would grow a duplicate a start.
            &["--unset-all", rewrite],
            &["--add", rewrite, "git@github.com:"],
            &["--add", rewrite, "ssh://git@github.com/"],
        ] {
            let did = std::process::Command::new("git")
                .args(["config", "--file"])
                .arg(&file)
                .args(words)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .ok()?;
            // 5 is git's answer for a name there was nothing of to clear.
            if !did.success() && !(words[0] == "--unset-all" && did.code() == Some(5)) {
                return None;
            }
        }
        std::fs::read(&file).ok()
    });
    let _ = std::fs::remove_dir_all(&work);
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::tempdir;
    use std::collections::BTreeMap;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn write(at: impl AsRef<Path>, body: &str) {
        std::fs::create_dir_all(at.as_ref().parent().unwrap()).unwrap();
        std::fs::write(at, body).unwrap();
    }

    fn mode(at: impl AsRef<Path>) -> u32 {
        std::fs::metadata(at).unwrap().permissions().mode() & 0o777
    }

    /// What a box behind the broker, one the broker could not be given to, and one that goes direct
    /// are each told, and what is left in their state.
    ///
    /// The environment each starts from holds a `NO_PROXY` with GitHub hosts in it, a proxy, and CA
    /// files of its own.
    ///
    /// What makes it fail: a GitHub host left in a brokered box's `NO_PROXY`, or one that is not
    /// GitHub's taken out of it; a direct box without them, or with them twice; a CA the box was
    /// given dropped from what it trusts; the word in `ghbroker.route` not the route taken, or a
    /// word from before this start left standing; a broker that could not be given passed over in
    /// silence; the token directory's mode set through a link.
    #[test]
    fn a_box_is_sent_to_github_one_way_and_its_state_says_which() {
        let dir = tempdir();
        let base: &Path = dir.as_ref();
        write(base.join("roots.pem"), "ROOTS\n");
        write(base.join("proxy.pem"), "PROXY\n");
        let at = |rel: &str| base.join(rel).to_string_lossy().into_owned();
        let broker = base.join("broker");
        write(broker.join("ca.pem"), "BROKER\n");
        let key = |dir: &Path, name: &str| {
            crate::ghbroker::book::key_in(dir, &crate::util::Name::new(name).unwrap())
        };
        write(key(&broker, "web-main"), "k3y\n");
        write(key(&broker, "web-nokey").with_file_name("other"), "");
        let bare = base.join("no-ca");
        write(key(&bare, "web-main"), "k3y\n");
        write(bare.join("ca.pem"), "");
        let started: BTreeMap<&str, String> = [
            (
                "NO_PROXY",
                "localhost,github.com,,api.github.com,x.githubusercontent.com,notgithub.com".into(),
            ),
            ("no_proxy", "localhost".into()),
            ("HTTPS_PROXY", "http://127.0.0.1:3128".into()),
            ("SSL_CERT_FILE", at("roots.pem")),
            ("NODE_EXTRA_CA_CERTS", at("proxy.pem")),
        ]
        .into();
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o755)).unwrap();

        for (what, name, broker, taken, complains) in [
            ("a broker", "web-main", Some(&broker), "broker", false),
            ("no broker", "web-main", None, "direct", false),
            ("no key", "web-nokey", Some(&broker), "direct", true),
            ("an empty CA", "web-main", Some(&bare), "direct", true),
        ] {
            let state = base.join("state").join(what);
            write(state.join("ghbroker.route"), "expect-broker\n");
            // One of them with its token directory a link out: nothing is changed at its far end.
            if what == "no broker" {
                symlink(&elsewhere, state.join("git-tokens")).unwrap();
            }
            let state_at = Held::open_path(&state).unwrap();
            let state = state.to_string_lossy().into_owned();
            let broker = broker.map(|b| b.to_string_lossy().into_owned());
            let mut told = Vec::new();
            let env: BTreeMap<&str, String> = route(
                &RouteOf {
                    box_name: name,
                    state: &state,
                    state_at: &state_at,
                    broker: broker.as_deref().map(|dir| ("4321", dir)),
                    env: &|n| started.get(n).cloned(),
                },
                &mut |s| told.push(s.to_string()),
            )
            .into_iter()
            .collect();
            let get = |n: &str| env.get(n).map(String::as_str);
            let left = |f: &str| std::fs::read_to_string(format!("{state}/{f}")).ok();

            assert_eq!(left("ghbroker.route"), Some(format!("{taken}\n")), "{what}");
            assert_eq!(
                get("SKEIN_GIT_TOKENS"),
                Some(format!("{state}/git-tokens")).as_deref()
            );
            assert_eq!(told.len(), usize::from(complains), "{what}: {told:?}");
            if taken == "broker" {
                let proxy = Some("http://web-main:k3y@127.0.0.1:4321");
                assert_eq!((get("HTTPS_PROXY"), get("https_proxy")), (proxy, proxy));
                assert_eq!(get("NO_PROXY"), Some("localhost,notgithub.com"));
                assert_eq!(get("no_proxy"), Some("localhost"));
                assert_eq!(get("NODE_USE_ENV_PROXY"), Some("1"));
                let bundle = format!("{state}/ghbroker-bundle.pem");
                for name in [
                    "GIT_SSL_CAINFO",
                    "SSL_CERT_FILE",
                    "CURL_CA_BUNDLE",
                    "REQUESTS_CA_BUNDLE",
                ] {
                    assert_eq!(get(name), Some(bundle.as_str()), "{name}");
                }
                let node = format!("{state}/ghbroker-ca.pem");
                assert_eq!(get("NODE_EXTRA_CA_CERTS"), Some(node.as_str()));
                assert_eq!(left("ghbroker-bundle.pem").unwrap(), "ROOTS\nBROKER\n");
                assert_eq!(left("ghbroker-ca.pem").unwrap(), "PROXY\nBROKER\n");
                assert_eq!((mode(&bundle), mode(&node)), (0o644, 0o644));
                assert_eq!(mode(format!("{state}/git-tokens")), 0o700);
            } else {
                assert_eq!(get("HTTPS_PROXY"), None, "{what}: sent to a broker");
                assert_eq!(get("SSL_CERT_FILE"), None, "{what}");
                assert_eq!(
                    get("no_proxy"),
                    Some(format!("localhost,{DIRECT}")).as_deref()
                );
                assert_eq!(get("NO_PROXY"), started.get("NO_PROXY").map(String::as_str));
            }
        }
        assert_eq!(
            mode(&elsewhere),
            0o755,
            "a mode was set through the box's link"
        );
        assert_eq!(with_github(""), DIRECT);
    }

    /// **A box holds a placeholder exactly when the route it was started on goes through the
    /// broker, whatever happens to the switch and the broker afterwards** (SKEIN-2024): every
    /// combination of the switch on or off and the broker running or not at a whole start, then
    /// every combination of the two at an agent-only restart, which runs no launcher and so changes
    /// neither the box's environment nor its route, then a whole start as things now stand.
    ///
    /// The start is skein's own order: the spec's broker, the route expected, the tokens placed, the
    /// route taken ([`route`], over what the spec named), and the route settled with the tokens
    /// placed again when it was not the one expected. The broker's CA is there throughout, as it is
    /// once a broker has ever run. What is asserted never prints what the box holds.
    ///
    /// What makes it fail: the route recorded as anything but the one the environment takes; the
    /// tokens placed by the switch alone (a box on the direct route given a placeholder GitHub
    /// refuses, which is SKEIN-2024); a broker that is not running given to a box
    /// (`fleet::spec::gh_broker`); a restarted agent's refresh changing the route.
    #[test]
    fn a_box_holds_a_placeholder_only_on_a_route_through_the_broker() {
        use crate::ghbroker;
        const TOKEN: &str = "skein-test-pat-ROUTE";
        let _lock = crate::testutil::env_lock();
        let home = tempdir();
        let mut env = crate::testutil::env_pins();
        env.set("SKEIN_HOME", home.as_ref() as &Path)
            .set("SKEIN_FLEET_ROOT", home.join("fleet"));
        let _warden = crate::testutil::no_warden();
        crate::repos::save_repos(&[crate::repos::Repo {
            id: "web".into(),
            source: "https://github.com/a/one.git".into(),
            ..Default::default()
        }])
        .unwrap();
        crate::gitgate::set_write_credential("mine", "one repo", &["a/one".into()]).unwrap();
        crate::gitgate::set_credential_token("mine", TOKEN).unwrap();
        let mine = crate::gitgate::identity_of_credential("mine").expect("an identity");
        crate::repos::update_repos(|repos| {
            repos[0].identity = Some(mine);
            Ok(())
        })
        .unwrap();
        ghbroker::ca::Ca::in_dir(&ghbroker::book::dir(&home)).unwrap();
        let listen = ghbroker::listen_path(&home);
        let set = |name: &crate::util::Name, switch: bool, running: bool| {
            ghbroker::set_for(&home, name, switch).unwrap();
            // A server that is gone leaves its listen file, naming a pid no process can have.
            let pid = if running {
                std::process::id()
            } else {
                2147483647
            };
            write(&listen, &format!("4321 {pid}\n"));
        };
        let refresh = |name: &crate::util::Name| {
            assert_eq!(crate::gitgate::refresh_tokens(name), Vec::<String>::new());
        };
        // The word on the route, and whether the box holds a placeholder rather than its token.
        let now = |name: &crate::util::Name, what: &str| {
            let word = std::fs::read_to_string(crate::state::boxes::gh_broker_route(&home, name))
                .unwrap_or_default();
            let held = std::fs::read_to_string(crate::gitgate::token_file(name, "a/one")).unwrap();
            let placeholder = ghbroker::book::is_placeholder(held.trim());
            assert!(placeholder || held.trim() == TOKEN, "{what}: neither one");
            (word.trim().to_string(), placeholder)
        };
        // A whole start: whether the box's environment sends GitHub to the broker.
        let start = |name: &crate::util::Name| -> bool {
            let spec = crate::fleet::gh_broker(name);
            ghbroker::expect_route(&home, name, &spec).unwrap();
            let expected = ghbroker::routed(&home, name);
            refresh(name);
            let state = crate::state::boxes::of_box(&home, name);
            let told = std::cell::Cell::new(0);
            let env: BTreeMap<&str, String> = route(
                &RouteOf {
                    box_name: name,
                    state: &state.to_string_lossy(),
                    state_at: &Held::open_path(&state).unwrap(),
                    broker: spec.split_once(' '),
                    env: &|_| None,
                },
                &mut |_| told.set(told.get() + 1),
            )
            .into_iter()
            .collect();
            assert_eq!(
                told.get(),
                0,
                "{name}: a broker that was named was not given"
            );
            if !ghbroker::settle_route(&home, name, expected) {
                refresh(name);
            }
            let proxied = env.contains_key("HTTPS_PROXY");
            let direct = env["NO_PROXY"].split(',').any(|h| h == "github.com");
            assert_ne!(proxied, direct, "{name}: both routes to GitHub, or neither");
            proxied
        };

        let both = [(false, false), (false, true), (true, false), (true, true)];
        for (n, (switch, running)) in both.into_iter().enumerate() {
            for (m, (switch_then, running_then)) in both.into_iter().enumerate() {
                let name = crate::util::Name::new(&format!("web-{n}-{m}")).unwrap();
                let first = format!("started with switch {switch}, broker running {running}");
                set(&name, switch, running);
                let behind = start(&name);
                assert_eq!(behind, switch && running, "{first}: the wrong route");
                let word = if behind { "broker" } else { "direct" };
                assert_eq!(now(&name, &first), (word.to_string(), behind), "{first}");

                let then = format!(
                    "{first}; then its agent alone, switch {switch_then}, running {running_then}"
                );
                set(&name, switch_then, running_then);
                refresh(&name);
                assert_eq!(
                    now(&name, &then),
                    (word.to_string(), behind && switch_then),
                    "{then}"
                );

                let whole = format!("{then}; then whole");
                let behind = start(&name);
                assert_eq!(behind, switch_then && running_then, "{whole}");
                let word = if behind { "broker" } else { "direct" };
                assert_eq!(now(&name, &whole), (word.to_string(), behind), "{whole}");
            }
        }
    }

    /// **The helper is wired into the gitconfig a box has, and nothing is written outside its
    /// home.** A file, a file in a dotfiles directory of its own, a link that leads out, a
    /// directory, and nothing there at all; each started twice.
    ///
    /// What makes it fail: a link out of the home edited at its far end, or replaced without a
    /// sentence; a dotfiles link replaced rather than followed; the file's mode or what it held
    /// lost; the two rewrites joined by a second pair on the second start; a start with no helper
    /// that edits anything.
    #[test]
    fn the_helper_is_wired_into_the_boxs_gitconfig_and_never_through_a_link_out() {
        let dir = tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let sandbox = base.join("sandbox");
        write(sandbox.join(".gitconfig"), "[user]\n\tname = sandbox\n");
        let decoy = base.join("decoy");
        let helper = base.join("fleet/git-credential-skein");
        write(&helper, "#!/bin/sh\n");
        let path = std::env::var("PATH").unwrap();
        let config = |file: &Path, words: &[&str]| -> Vec<String> {
            let out = std::process::Command::new("git")
                .args(["config", "--file"])
                .arg(file)
                .args(words)
                .output()
                .unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            said.lines().map(str::to_string).collect()
        };
        // Each: what is at the name, where the edited file is, whose name it still carries, and
        // whether the link is said to be replaced.
        for (what, edited, user, said) in [
            ("a file", ".gitconfig", Some("box"), 0),
            ("a dotfiles link", "dots/git/config", Some("box"), 0),
            ("a link beside it", "gitconfig.mine", Some("box"), 0),
            ("a link out", ".gitconfig", Some("sandbox"), 1),
            ("a dangling link", ".gitconfig", Some("sandbox"), 1),
            ("nothing", ".gitconfig", None, 0),
        ] {
            let home = base.join("homes").join(what);
            std::fs::create_dir_all(&home).unwrap();
            write(&decoy, "[user]\n\tname = decoy\n");
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
            if user == Some("box") {
                write(home.join(edited), "[user]\n\tname = box\n");
                let own = std::fs::Permissions::from_mode(0o640);
                std::fs::set_permissions(home.join(edited), own).unwrap();
            }
            let link = home.join(".gitconfig");
            match what {
                "a dotfiles link" | "a link beside it" => symlink(edited, &link).unwrap(),
                "a link out" => symlink(&decoy, &link).unwrap(),
                "a dangling link" => symlink("nowhere", &link).unwrap(),
                _ => {}
            }
            let is_link = || std::fs::symlink_metadata(&link).is_ok_and(|m| m.is_symlink());
            let run = |helper: &Path| {
                let mut told = 0;
                gitconfig(
                    &GitconfigOf {
                        box_name: "web-main",
                        home_at: &Held::open_path(&home).unwrap(),
                        sandbox_home: &sandbox,
                        helper: &helper.to_string_lossy(),
                        path: &path,
                    },
                    &mut |_| told += 1,
                );
                told
            };
            let before = is_link();
            assert_eq!(run(&base.join("no-helper")), 0, "{what}: with no helper");
            assert_eq!(is_link(), before, "{what}: with no helper");

            assert_eq!(run(&helper), said, "{what}");
            assert_eq!(run(&helper), 0, "{what}: again");
            assert_eq!(is_link(), before && said == 0, "{what}");
            let file = home.join(edited);
            assert_eq!(
                config(&file, &["user.name"]),
                user.map(str::to_string).into_iter().collect::<Vec<_>>(),
                "{what}"
            );
            assert_eq!(
                config(&file, &["--get-all", "url.https://github.com/.insteadOf"]),
                ["git@github.com:", "ssh://git@github.com/"],
                "{what}"
            );
            assert_eq!(
                config(&file, &["credential.useHttpPath"]),
                ["true"],
                "{what}"
            );
            assert_eq!(
                config(&file, &["credential.helper"]),
                [helper.to_string_lossy()],
                "{what}"
            );
            if user == Some("box") {
                assert_eq!(mode(&file), 0o640, "{what}: the file's mode was not kept");
            }
            assert_eq!(
                std::fs::read_to_string(&decoy).unwrap(),
                "[user]\n\tname = decoy\n",
                "{what}: written through the box's link"
            );
        }
    }

    /// **A gitconfig that is there and cannot be read is left as it is, and the start says so**: the
    /// box's own `~/.gitconfig`, the file its dotfiles link leads to, and something that is not a
    /// file at either; the sandbox's, which a link out would be replaced by a copy of; and one git
    /// itself cannot parse.
    ///
    /// What makes it fail: a read that failed taken for no file, which put a file holding only
    /// skein's settings over the person's own (as the launcher did).
    #[test]
    fn a_gitconfig_that_cannot_be_read_is_left_as_it_is() {
        let dir = tempdir();
        let base = std::fs::canonicalize::<&Path>(dir.as_ref()).unwrap();
        let helper = base.join("git-credential-skein");
        write(&helper, "#!/bin/sh\n");
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap();
        const OWN: &str = "[user]\n\tname = box\n";
        let shut = |at: &Path| {
            write(at, OWN);
            std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o000)).unwrap();
        };
        for what in [
            "unreadable",
            "unreadable behind a link",
            "a directory",
            "a directory behind a link",
            "a sandbox copy it cannot read",
            "not a gitconfig",
        ] {
            let home = base.join("homes").join(what);
            let sandbox = base.join("sandboxes").join(what);
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(&sandbox).unwrap();
            let own = home.join(".gitconfig");
            let mine = home.join("mine");
            match what {
                "unreadable" => shut(&own),
                "unreadable behind a link" => {
                    shut(&mine);
                    symlink("mine", &own).unwrap();
                }
                "a directory" => std::fs::create_dir(&own).unwrap(),
                "a directory behind a link" => {
                    std::fs::create_dir(&mine).unwrap();
                    symlink("mine", &own).unwrap();
                }
                "a sandbox copy it cannot read" => {
                    shut(&sandbox.join(".gitconfig"));
                    symlink(&helper, &own).unwrap();
                }
                _ => write(&own, "[user\nname = box\n"),
            }
            // What is at a name: its kind, its inode, and for a link where it leads.
            let now = || {
                [&own, &mine].map(|at| {
                    use std::os::unix::fs::MetadataExt;
                    let st = std::fs::symlink_metadata(at).ok()?;
                    Some((st.mode(), st.ino(), st.len(), std::fs::read_link(at).ok()))
                })
            };
            let before = now();
            let mut told = Vec::new();
            gitconfig(
                &GitconfigOf {
                    box_name: "web-main",
                    home_at: &Held::open_path(&home).unwrap(),
                    sandbox_home: &sandbox,
                    helper: &helper.to_string_lossy(),
                    path: &path,
                },
                &mut |s| told.push(s.to_string()),
            );
            assert_eq!(now(), before, "{what}: replaced or rewritten");
            assert_eq!(told.len(), 1, "{what}: {told:?}");
            assert!(
                told[0].contains("left exactly as it is"),
                "{what}: {told:?}"
            );
        }
    }
}
